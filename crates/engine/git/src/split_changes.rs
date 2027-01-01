use std::collections::BTreeSet;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use engine_shared::{JUJUTSU_DIRECTORY, jujutsu_manages};
use git2::{Delta, DiffFindOptions, DiffOptions, FileMode, Index, Oid, Patch, Repository};
use shared_errors::{Error, Result};
use shared_types::split_changes::{
    MAX_SPLIT_BLOCKS, MAX_SPLIT_BYTES, SplitBlock, SplitBlockKind, SplitBlocks, SplitCommitRequest,
    SplitOutcome, SplitPlan, SplitStop, UNKNOWN_SPLIT_BLOCK,
};
use shared_types::{CommitRequest, remote_protocol::RpcTypedFailure};

use crate::GitEnvironmentPolicy;
use crate::external_filter::{FilterUse, with_filters};
use crate::open_change::IndexLock;
use crate::repository::{git_err, open_repository};
use crate::undo::SplitLedger;

const OPERATION: &str = "split_changes";
const LIMIT: &str = "split changes supports at most 500 blocks and 32 MiB of changed content";
const ACTIVE: &str =
    "split changes requires no active merge, rebase, cherry-pick or bisect and no index conflicts";
const STALE: &str = "split changes fingerprint differs; list blocks again";
const INVARIANT: &str = "split changes tree verification failed; finished commits retained; recovery entry preserves original HEAD and index";
const UNSUPPORTED: &str = "split changes requires regular files or symlinks, with safe paths";
const HOOK_CHANGED_TREE: &str =
    "a commit hook changed the planned tree or HEAD; finished commits retained";
const HOOK_CHANGED_FILES: &str =
    "a commit hook changed working files; finished commits retained; hook file edits remain";
const MEMORY_OBJECT_PRIORITY: i32 = 10;
const MAX_CHANGED_PATHS: usize = MAX_SPLIT_BLOCKS * 2;
const SPLIT_CONTEXT_LINES: usize = 3;
const HEAD_REF: &str = "HEAD";
const BISECT_START: &str = "BISECT_START";
const INDEX_MOVED: &str = "the index changed while splitting";
const INDEX_LEFT: &str =
    "The staged changes were left as they are. To undo the split, unstage everything first.";
const FILE_DIRECTORY: &str =
    "a file replaces a directory or the reverse; commit the removal first or together";
const INVALID_SIGNATURE: &str = "split commit signature is malformed";
const UNBORN: &str = "split changes requires an existing HEAD commit";
const UNREPRESENTABLE: &str = "split changes cannot reproduce the original tree; no changes made";

struct Edit {
    number: u32,
    old: Range<usize>,
    new: Range<usize>,
}

struct Change {
    old_path: Option<PathBuf>,
    new_path: Option<PathBuf>,
    before: Vec<u8>,
    after: Vec<u8>,
    mode: u32,
    whole: Option<u32>,
    edits: Vec<Edit>,
}

struct Snapshot {
    head: Oid,
    head_reference: Option<String>,
    base: Oid,
    full: Oid,
    listing: SplitBlocks,
    changes: Vec<Change>,
    index: IndexBackup,
    original: Index,
}

pub fn list_split_blocks(repo_path: &str) -> Result<SplitBlocks> {
    let repo = open_repository(repo_path)?;
    crate::own_head::require_own(&repo)?;
    Ok(capture(&repo, &|| Ok(()))?.listing)
}

#[derive(Debug, Clone)]
pub struct SplitFileText {
    pub path: String,
    pub old_path: Option<String>,
    pub text: String,
}

#[must_use]
pub fn split_block_header(number: u32, mark: &str) -> String {
    format!("[block {number} {mark}]")
}

pub fn read_split_texts(repo_path: &str, mark: &str) -> Result<(SplitBlocks, Vec<SplitFileText>)> {
    let repo = open_repository(repo_path)?;
    crate::own_head::require_own(&repo)?;
    let snapshot = capture(&repo, &|| Ok(()))?;
    let mut files = Vec::new();
    for change in &snapshot.changes {
        let numbers = change.whole.into_iter().chain(change.edits.iter().map(|edit| edit.number));
        let blocks: Vec<&SplitBlock> =
            numbers.filter_map(|number| snapshot.listing.blocks.get(number as usize - 1)).collect();
        let Some(first) = blocks.first() else {
            continue;
        };
        let mut text = String::new();
        for block in &blocks {
            text.push_str(&split_block_header(block.number, mark));
            text.push_str(&format!(" {:?}\n", block.kind));
            match change.edits.iter().find(|edit| edit.number == block.number) {
                Some(edit) => {
                    let context = change
                        .before
                        .get(..edit.old.start)
                        .and_then(|before| last_lines(before, SPLIT_CONTEXT_LINES));
                    push_lines(&mut text, ' ', context);
                    push_lines(&mut text, '-', change.before.get(edit.old.clone()));
                    push_lines(&mut text, '+', change.after.get(edit.new.clone()));
                }
                None if block.kind == SplitBlockKind::Binary => {}
                None if change.before != change.after => {
                    push_lines(&mut text, '-', Some(&change.before));
                    push_lines(&mut text, '+', Some(&change.after));
                }
                None => {}
            }
        }
        files.push(SplitFileText {
            path: first.path.clone(),
            old_path: first.old_path.clone(),
            text,
        });
    }
    Ok((snapshot.listing, files))
}

fn last_lines(content: &[u8], count: usize) -> Option<&[u8]> {
    let offsets = line_offsets(content);
    let from = offsets.iter().rev().nth(count).or(offsets.first())?;
    content.get(*from..)
}

fn push_lines(text: &mut String, mark: char, content: Option<&[u8]>) {
    let Some(content) = content else {
        return;
    };
    for line in String::from_utf8_lossy(content).lines() {
        text.push(mark);
        text.push_str(line);
        text.push('\n');
    }
}

pub fn refuse_split_markers(repo_path: &str, plan: &SplitPlan) -> Result<()> {
    let repo = open_repository(repo_path)?;
    let odb = repo.odb().map_err(failed)?;
    let _memory = odb.add_new_mempack_backend(MEMORY_OBJECT_PRIORITY).map_err(failed)?;
    let snapshot = capture_in_memory(&repo, &|| Ok(()))?;
    let selected = plan.commits.iter().flat_map(|commit| &commit.blocks).copied().collect();
    let tree = selected_tree(&repo, &snapshot, &selected)?;
    crate::conflict_leftovers::refuse_tree_markers(&repo, tree)
}

#[derive(Debug, Clone)]
pub struct SplitTrees {
    pub base: String,
    pub full: String,
    pub planned: Vec<String>,
    pub rest: Vec<u32>,
}

pub fn split_trees(
    repo_path: &str,
    plan: &SplitPlan,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<SplitTrees> {
    plan.validate()?;
    let repo = open_repository(repo_path)?;
    let snapshot = capture(&repo, checkpoint)?;
    let planned = planned_trees(&repo, &snapshot, plan)?;
    let chosen: BTreeSet<u32> =
        plan.commits.iter().flat_map(|commit| &commit.blocks).copied().collect();
    let numbers = snapshot.listing.blocks.iter().map(|block| block.number);
    Ok(SplitTrees {
        base: snapshot.base.to_string(),
        full: snapshot.full.to_string(),
        planned: planned.iter().map(Oid::to_string).collect(),
        rest: numbers.filter(|number| !chosen.contains(number)).collect(),
    })
}

fn planned_trees(repo: &Repository, snapshot: &Snapshot, plan: &SplitPlan) -> Result<Vec<Oid>> {
    if plan.fingerprint != snapshot.listing.fingerprint {
        return Err(invalid(STALE));
    }
    let population = snapshot.listing.blocks.len();
    if plan.commits.iter().flat_map(|commit| &commit.blocks).any(|n| *n as usize > population) {
        return Err(invalid(UNKNOWN_SPLIT_BLOCK));
    }
    let all = snapshot.listing.blocks.iter().map(|block| block.number).collect();
    if selected_tree(repo, snapshot, &all)? != snapshot.full {
        return Err(invalid(UNREPRESENTABLE));
    }
    let mut selected = BTreeSet::new();
    let mut planned = Vec::new();
    for commit in &plan.commits {
        selected.extend(&commit.blocks);
        planned.push(selected_tree(repo, snapshot, &selected)?);
    }
    Ok(planned)
}

pub fn create_split_commits(
    repo_path: &str,
    request: &SplitCommitRequest,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<SplitOutcome> {
    request.plan.validate()?;
    if !crate::commit::signature_fields_are_valid(&request.author) {
        return Err(invalid(INVALID_SIGNATURE));
    }
    let repo = open_repository(repo_path)?;
    let snapshot = capture(&repo, checkpoint)?;
    let planned = planned_trees(&repo, &snapshot, &request.plan)?;
    checkpoint()?;
    if !changed_paths(&repo, &snapshot, checkpoint)?.is_empty()
        || IndexBackup::read(&repo)?.entries != snapshot.index.entries
        || !head_matches(&repo, &snapshot, snapshot.head)?
    {
        return Err(invalid(STALE));
    }
    let staged = crate::commit::staged_tree(&repo, failed)?.id();
    let mut trees = planned.clone();
    trees.extend([snapshot.base, snapshot.full, staged]);
    let mut ledger = SplitLedger::begin(repo_path, environment, &trees)?;
    let recovery = ledger.id().to_owned();
    let run = Run { path: repo_path, repo: &repo, snapshot: &snapshot, environment, checkpoint };
    let result = run_commits(run, request, &planned, staged, &mut ledger);
    let result = result.map_err(|error| {
        let context = match changed_paths(&repo, &snapshot, &|| Ok(())) {
            Ok(paths) => invalid(&format!(
                "finished commits retained; hook changed paths: {paths:?}; recovery entry: {recovery}"
            )),
            Err(inspection) => invalid(&format!(
                "working files could not be inspected: {inspection}; recovery entry: {recovery}"
            )),
        };
        error.with_cleanup(context)
    });
    let published = match &result {
        Ok((_, published)) => *published,
        Err(_) => None,
    };
    let finished = ledger.close(&repo, published);
    match (result.map(|(outcome, _)| outcome), finished) {
        (Ok(outcome), Ok(())) => Ok(outcome),
        (Err(error), Ok(())) => Err(error),
        (Ok(outcome), Err(error)) => Err(invalid(&format!(
            "{error}; hook changed paths: {:?}; recovery entry: {recovery}",
            outcome.hook_changed_paths
        ))),
        (Err(error), Err(cleanup)) => Err(error.with_cleanup(cleanup)),
    }
}

struct Progress {
    selected: BTreeSet<u32>,
    expected_head: Oid,
    expected_index: Oid,
    outcome: SplitOutcome,
}

struct Run<'a> {
    path: &'a str,
    repo: &'a Repository,
    snapshot: &'a Snapshot,
    environment: GitEnvironmentPolicy,
    checkpoint: &'a dyn Fn() -> Result<()>,
}

fn run_commits(
    run: Run<'_>,
    request: &SplitCommitRequest,
    planned: &[Oid],
    staged: Oid,
    ledger: &mut SplitLedger,
) -> Result<(SplitOutcome, Option<Oid>)> {
    let Run { path, repo, snapshot, environment, checkpoint } = run;
    let recovery = ledger.id().to_owned();
    let mut progress = Progress {
        selected: BTreeSet::new(),
        expected_head: snapshot.head,
        expected_index: staged,
        outcome: SplitOutcome {
            commits: Vec::new(),
            rest: Vec::new(),
            stopped: None,
            hook_changed_files: false,
            hook_changed_paths: Vec::new(),
            recovery_entry_id: recovery.clone(),
        },
    };
    for (position, (commit, &planned)) in request.plan.commits.iter().zip(planned).enumerate() {
        let attempted = (|| {
            checkpoint()?;
            if !head_matches(repo, snapshot, progress.expected_head)? {
                return Err(invalid(HOOK_CHANGED_TREE));
            }
            let mut selected = progress.selected.clone();
            selected.extend(&commit.blocks);
            let expected = &mut progress.expected_index;
            if !publish_index(repo, environment, planned, snapshot, expected)? {
                return Err(invalid(INDEX_MOVED));
            }
            let committed = crate::commit::create_recorded_commit(
                path,
                &CommitRequest {
                    message: commit.message.clone(),
                    author: request.author.clone(),
                    author_date: None,
                    committer_date: None,
                    no_verify: request.no_verify,
                },
                environment,
                &mut |commit| ledger.record(repo, commit),
            );
            let failure = match committed {
                Ok(commit) => {
                    let oid = Oid::from_str(&commit.commit_oid).map_err(failed)?;
                    progress.expected_index = repo.find_commit(oid).map_err(failed)?.tree_id();
                    progress.selected = selected;
                    progress.outcome.commits.push(commit);
                    None
                }
                Err(error) => Some(error),
            };
            match changed_paths(repo, snapshot, &|| Ok(())) {
                Ok(paths) => {
                    progress.outcome.hook_changed_files = !paths.is_empty();
                    progress.outcome.hook_changed_paths = paths;
                }
                Err(error) => {
                    return Err(match failure {
                        Some(primary) => primary.with_cleanup(error),
                        None => error,
                    });
                }
            }
            if let Some(error) = failure {
                return Err(error);
            }
            let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?;
            let matches = head_matches(repo, snapshot, head.id())?
                && head.tree_id() == planned
                && head.parent_count() == 1
                && head.parent_id(0).map_err(failed)? == progress.expected_head;
            progress.expected_head = head.id();
            if !matches {
                return Err(invalid(HOOK_CHANGED_TREE));
            }
            if progress.outcome.hook_changed_files {
                return Err(invalid(HOOK_CHANGED_FILES));
            }
            Ok(())
        })();
        if let Err(error) = attempted {
            progress.outcome.stopped = Some(Box::new(SplitStop {
                commit_number: position + 1,
                failure: RpcTypedFailure::from_error(&error)?,
                detail: error.to_string(),
            }));
            break;
        }
    }
    let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?.tree_id();
    let base = repo.find_tree(snapshot.base).map_err(failed)?;
    let staged_before = |change: &Change| was_staged(snapshot, &base, change);
    let target = remaining_tree(repo, snapshot, &progress.selected, head, &staged_before)?;
    let expected = &mut progress.expected_index;
    let published = publish_index(repo, environment, target, snapshot, expected)
        .map_err(|error| {
            invalid(&format!(
                "{error}; finished commits retained; hook changed paths: {:?}; recovery entry: {recovery}",
                progress.outcome.hook_changed_paths
            ))
        })?;
    if progress.outcome.stopped.is_none() {
        let all = remaining_tree(repo, snapshot, &progress.selected, head, &|_| Ok(true))?;
        let broken = match (published, all == snapshot.full) {
            (false, _) => Some(INDEX_MOVED),
            (true, false) => Some(INVARIANT),
            (true, true) => None,
        };
        if let Some(detail) = broken {
            progress.outcome.stopped = Some(Box::new(SplitStop {
                commit_number: request.plan.commits.len(),
                failure: RpcTypedFailure::from_error(&invalid(detail))?,
                detail: detail.to_owned(),
            }));
        }
    }
    if !published && let Some(stop) = &mut progress.outcome.stopped {
        stop.detail = format!("{}. {INDEX_LEFT}", stop.detail);
    }
    progress.outcome.rest = snapshot
        .listing
        .blocks
        .iter()
        .filter(|block| !progress.selected.contains(&block.number))
        .map(|block| block.number)
        .collect();
    Ok((progress.outcome, published.then_some(target)))
}

fn capture(source: &Repository, checkpoint: &dyn Fn() -> Result<()>) -> Result<Snapshot> {
    let repo = Repository::open(source.path()).map_err(failed)?;
    let odb = repo.odb().map_err(failed)?;
    let _memory = odb.add_new_mempack_backend(MEMORY_OBJECT_PRIORITY).map_err(failed)?;
    capture_in_memory(&repo, checkpoint)
}

fn capture_in_memory(repo: &Repository, checkpoint: &dyn Fn() -> Result<()>) -> Result<Snapshot> {
    if crate::sequence_state::repository_operation_in_progress(repo)?
        || repo.index().map_err(failed)?.has_conflicts()
        || repo.path().join(BISECT_START).try_exists().map_err(io_error)?
    {
        return Err(invalid(ACTIVE));
    }
    let head = match repo.head().and_then(|head| head.peel_to_commit()) {
        Ok(head) => head,
        Err(error)
            if matches!(
                error.code(),
                git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound
            ) =>
        {
            return Err(invalid(UNBORN));
        }
        Err(error) => return Err(failed(error)),
    };
    let base = head.tree().map_err(failed)?;
    let index_backup = IndexBackup::read(repo)?;
    let paths = listed_paths(repo, &base)?;
    let full = worktree_tree(repo, &base, &paths, checkpoint)?;
    let target = repo.find_tree(full).map_err(failed)?;
    let mut options = DiffOptions::new();
    options.context_lines(0).interhunk_lines(0).ignore_filemode(false).include_typechange(true);
    let mut diff =
        repo.diff_tree_to_tree(Some(&base), Some(&target), Some(&mut options)).map_err(failed)?;
    diff.find_similar(Some(DiffFindOptions::new().renames(true))).map_err(failed)?;
    let mut index = repo.index().map_err(failed)?;
    index.read(true).map_err(failed)?;
    refuse_partly_staged(repo, &base, &target, &index)?;
    let mut identity = Vec::new();
    identity.extend_from_slice(head.id().as_bytes());
    identity.extend_from_slice(full.as_bytes());
    for (path, mode, id, flags, extended) in &index_backup.entries {
        identity.extend_from_slice(path);
        identity.push(0);
        identity.extend_from_slice(&mode.to_be_bytes());
        identity.extend_from_slice(id.as_bytes());
        identity.extend_from_slice(&flags.to_be_bytes());
        identity.extend_from_slice(&extended.to_be_bytes());
    }
    let fingerprint = Oid::hash_object_ext(git2::ObjectType::Blob, &identity, repo.object_format())
        .map_err(failed)?;
    let mut listing = SplitBlocks { fingerprint: fingerprint.to_string(), blocks: Vec::new() };
    let mut changes = Vec::new();
    let mut bytes = 0usize;
    for (position, delta) in diff.deltas().enumerate() {
        if listing.blocks.len() >= MAX_SPLIT_BLOCKS {
            return Err(invalid(LIMIT));
        }
        let old_path = delta.old_file().path().map(Path::to_path_buf);
        let new_path = delta.new_file().path().map(Path::to_path_buf);
        let before = blob_bytes(repo, delta.old_file().id(), &mut bytes)?;
        let after = blob_bytes(repo, delta.new_file().id(), &mut bytes)?;
        let patch = Patch::from_diff(&diff, position).map_err(failed)?;
        let kind = block_kind(&delta, patch.as_ref(), &index)?;
        let mut change = Change {
            old_path,
            new_path,
            before,
            after,
            mode: delta.new_file().mode().into(),
            whole: None,
            edits: Vec::new(),
        };
        add_blocks(&mut listing, &mut change, kind, patch.as_ref())?;
        changes.push(change);
    }
    if worktree_tree(repo, &base, &paths, checkpoint)? != full
        || IndexBackup::read(repo)?.entries != index_backup.entries
        || repo.refname_to_id(HEAD_REF).map_err(failed)? != head.id()
    {
        return Err(invalid(STALE));
    }
    let head_reference = repo
        .find_reference(HEAD_REF)
        .map_err(failed)?
        .symbolic_target()
        .map_err(failed)?
        .map(str::to_owned);
    let mut original = Index::new_ext(repo.object_format()).map_err(failed)?;
    for entry in index.iter() {
        original.add(&entry).map_err(failed)?;
    }
    Ok(Snapshot {
        original,
        head: head.id(),
        head_reference,
        base: base.id(),
        full,
        listing,
        changes,
        index: index_backup,
    })
}

fn block_kind(
    delta: &git2::DiffDelta<'_>,
    patch: Option<&Patch<'_>>,
    index: &Index,
) -> Result<SplitBlockKind> {
    Ok(match delta.status() {
        Delta::Renamed => SplitBlockKind::Rename,
        Delta::Deleted => SplitBlockKind::Delete,
        Delta::Added => {
            let path = delta.new_file().path().ok_or_else(|| invalid(UNSUPPORTED))?;
            if index.get_path(path, 0).is_none() {
                SplitBlockKind::Untracked
            } else {
                SplitBlockKind::File
            }
        }
        _ if delta.old_file().mode() != delta.new_file().mode() => SplitBlockKind::Mode,
        _ if !matches!(delta.new_file().mode(), FileMode::Blob | FileMode::BlobExecutable) => {
            SplitBlockKind::File
        }
        _ if patch.is_none() || delta.flags().contains(git2::DiffFlags::BINARY) => {
            SplitBlockKind::Binary
        }
        _ => SplitBlockKind::Hunk,
    })
}

fn add_blocks(
    listing: &mut SplitBlocks,
    change: &mut Change,
    kind: SplitBlockKind,
    patch: Option<&Patch<'_>>,
) -> Result<()> {
    let path = change
        .new_path
        .as_ref()
        .or(change.old_path.as_ref())
        .ok_or_else(|| invalid(UNSUPPORTED))?;
    let path = crate::path_identity::encode(path.as_os_str().as_bytes());
    let old_path = change
        .old_path
        .as_ref()
        .filter(|old| Some(*old) != change.new_path.as_ref())
        .map(|old| crate::path_identity::encode(old.as_os_str().as_bytes()));
    let template = SplitBlock {
        number: 0,
        path,
        old_path,
        kind,
        additions: 0,
        deletions: 0,
        old_start: 0,
        new_start: 0,
    };
    if kind == SplitBlockKind::Hunk {
        let patch = patch.ok_or_else(|| invalid(UNSUPPORTED))?;
        let old_offsets = line_offsets(&change.before);
        let new_offsets = line_offsets(&change.after);
        for position in 0..patch.num_hunks() {
            let (hunk, _) = patch.hunk(position).map_err(failed)?;
            let number = next_number(listing)?;
            change.edits.push(Edit {
                number,
                old: byte_range(&old_offsets, hunk.old_start(), hunk.old_lines())?,
                new: byte_range(&new_offsets, hunk.new_start(), hunk.new_lines())?,
            });
            listing.blocks.push(SplitBlock {
                number,
                additions: hunk.new_lines(),
                deletions: hunk.old_lines(),
                old_start: hunk.old_start(),
                new_start: hunk.new_start(),
                ..template.clone()
            });
        }
        if change.edits.is_empty() {
            return Err(invalid(UNSUPPORTED));
        }
    } else {
        let (additions, deletions) = match patch {
            Some(patch) => {
                let (_, additions, deletions) = patch.line_stats().map_err(failed)?;
                (additions, deletions)
            }
            None => (0, 0),
        };
        let number = next_number(listing)?;
        change.whole = Some(number);
        listing.blocks.push(SplitBlock {
            number,
            additions: u32::try_from(additions).map_err(|_| invalid(LIMIT))?,
            deletions: u32::try_from(deletions).map_err(|_| invalid(LIMIT))?,
            ..template
        });
    }
    Ok(())
}

fn next_number(listing: &SplitBlocks) -> Result<u32> {
    if listing.blocks.len() >= MAX_SPLIT_BLOCKS {
        return Err(invalid(LIMIT));
    }
    u32::try_from(listing.blocks.len() + 1).map_err(|_| invalid(LIMIT))
}

fn line_offsets(content: &[u8]) -> Vec<usize> {
    let mut offsets = vec![0];
    for (position, byte) in content.iter().enumerate() {
        if *byte == b'\n' {
            offsets.push(position + 1);
        }
    }
    if offsets.last() != Some(&content.len()) {
        offsets.push(content.len());
    }
    offsets
}

fn byte_range(offsets: &[usize], start: u32, count: u32) -> Result<Range<usize>> {
    let first =
        if count == 0 { start } else { start.checked_sub(1).ok_or_else(|| invalid(UNSUPPORTED))? }
            as usize;
    let begin = *offsets.get(first).ok_or_else(|| invalid(UNSUPPORTED))?;
    let end = *offsets.get(first + count as usize).ok_or_else(|| invalid(UNSUPPORTED))?;
    Ok(begin..end)
}

fn selected_tree(repo: &Repository, snapshot: &Snapshot, selected: &BTreeSet<u32>) -> Result<Oid> {
    let mut index = Index::new_ext(repo.object_format()).map_err(failed)?;
    index.read_tree(&repo.find_tree(snapshot.base).map_err(failed)?).map_err(failed)?;
    for change in &snapshot.changes {
        if change.whole.is_some_and(|number| selected.contains(&number))
            && let Some(path) = &change.old_path
            && index.get_path(path, 0).is_some()
        {
            index.remove_path(path).map_err(failed)?;
        }
    }
    refuse_file_directory(snapshot, selected)?;
    for change in &snapshot.changes {
        let content = if let Some(number) = change.whole {
            if !selected.contains(&number) {
                continue;
            }
            change.after.clone()
        } else {
            if !change.edits.iter().any(|edit| selected.contains(&edit.number)) {
                continue;
            }
            let mut content = Vec::new();
            let mut offset = 0;
            for edit in &change.edits {
                if selected.contains(&edit.number) {
                    content.extend_from_slice(
                        change
                            .before
                            .get(offset..edit.old.start)
                            .ok_or_else(|| invalid(UNSUPPORTED))?,
                    );
                    content.extend_from_slice(
                        change.after.get(edit.new.clone()).ok_or_else(|| invalid(UNSUPPORTED))?,
                    );
                    offset = edit.old.end;
                }
            }
            content.extend_from_slice(
                change.before.get(offset..).ok_or_else(|| invalid(UNSUPPORTED))?,
            );
            content
        };
        if change.mode != 0 {
            let path = change.new_path.as_ref().ok_or_else(|| invalid(UNSUPPORTED))?;
            let oid = repo.blob(&content).map_err(failed)?;
            index
                .add(&crate::discard::index_entry(
                    path.as_os_str().as_bytes().to_vec(),
                    oid,
                    change.mode,
                ))
                .map_err(failed)?;
        }
    }
    index.write_tree_to(repo).map_err(failed)
}

fn holds(change: &Change, selected: &BTreeSet<u32>) -> bool {
    change.whole.is_some_and(|number| selected.contains(&number))
        || change.edits.iter().any(|edit| selected.contains(&edit.number))
}

fn refuse_file_directory(snapshot: &Snapshot, selected: &BTreeSet<u32>) -> Result<()> {
    let clashes = |path: &Path, other: &Path| {
        path != other && (path.starts_with(other) || other.starts_with(path))
    };
    for added in snapshot.changes.iter().filter(|change| holds(change, selected)) {
        let Some(path) = added.new_path.as_deref().filter(|_| added.mode != 0) else {
            continue;
        };
        if snapshot.changes.iter().any(|removed| {
            !holds(removed, selected)
                && removed.old_path.as_deref().is_some_and(|old| clashes(path, old))
        }) {
            return Err(invalid(FILE_DIRECTORY));
        }
    }
    Ok(())
}

fn tree_file(tree: &git2::Tree<'_>, path: &Path) -> Result<Option<(Oid, u32)>> {
    match tree.get_path(path) {
        Ok(entry) if entry.kind() == Some(git2::ObjectType::Tree) => Ok(None),
        Ok(entry) => Ok(Some((entry.id(), entry.filemode_raw() as u32))),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(failed(error)),
    }
}

fn index_file(index: &Index, path: &Path) -> Option<(Oid, u32)> {
    index
        .get_path(path, 0)
        .filter(|entry| !crate::commit::is_intent_to_add(entry))
        .map(|entry| (entry.id, entry.mode))
}

fn paths_match(index: &Index, base: &git2::Tree<'_>, change: &Change) -> Result<bool> {
    for path in [&change.old_path, &change.new_path].into_iter().flatten() {
        if index_file(index, path) != tree_file(base, path)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn was_staged(snapshot: &Snapshot, base: &git2::Tree<'_>, change: &Change) -> Result<bool> {
    Ok(!paths_match(&snapshot.original, base, change)?)
}

// The committed tree plus the open blocks; a path that no longer fits, as
// after a hook rewrote it, keeps its committed version.
fn remaining_tree(
    repo: &Repository,
    snapshot: &Snapshot,
    selected: &BTreeSet<u32>,
    committed: Oid,
    include: &dyn Fn(&Change) -> Result<bool>,
) -> Result<Oid> {
    let mut index = Index::new_ext(repo.object_format()).map_err(failed)?;
    index.read_tree(&repo.find_tree(committed).map_err(failed)?).map_err(failed)?;
    let base = repo.find_tree(snapshot.base).map_err(failed)?;
    let full = repo.find_tree(snapshot.full).map_err(failed)?;
    let mut bytes = 0usize;
    for change in &snapshot.changes {
        let has_rest = match change.whole {
            Some(number) => !selected.contains(&number),
            None => change.edits.iter().any(|edit| !selected.contains(&edit.number)),
        };
        if !has_rest || !include(change)? {
            continue;
        }
        if change.whole.is_none() {
            let path = change.new_path.as_ref().ok_or_else(|| invalid(INVARIANT))?;
            let Some(current) = index.get_path(path, 0) else {
                continue;
            };
            let content = blob_bytes(repo, current.id, &mut bytes)?;
            let Some(completed) = complete_hunks(change, selected, &content) else {
                continue;
            };
            let oid = repo.blob(&completed).map_err(failed)?;
            index
                .add(&crate::discard::index_entry(
                    path.as_os_str().as_bytes().to_vec(),
                    oid,
                    current.mode,
                ))
                .map_err(failed)?;
            continue;
        }
        if !paths_match(&index, &base, change)? {
            continue;
        }
        if let Some(path) = &change.old_path
            && index.get_path(path, 0).is_some()
        {
            index.remove_path(path).map_err(failed)?;
        }
        if let Some(path) = &change.new_path
            && let Some((oid, mode)) = tree_file(&full, path)?
        {
            index
                .add(&crate::discard::index_entry(path.as_os_str().as_bytes().to_vec(), oid, mode))
                .map_err(failed)?;
        }
    }
    index.write_tree_to(repo).map_err(failed)
}

fn complete_hunks(change: &Change, selected: &BTreeSet<u32>, current: &[u8]) -> Option<Vec<u8>> {
    let mut completed = Vec::new();
    let mut old_offset = 0usize;
    let mut offset = 0usize;
    for edit in &change.edits {
        let gap = edit.old.start.checked_sub(old_offset)?;
        let gap_end = offset.checked_add(gap)?;
        completed.extend_from_slice(current.get(offset..gap_end)?);
        let assigned = selected.contains(&edit.number);
        let length = if assigned { edit.new.len() } else { edit.old.len() };
        let end = gap_end.checked_add(length)?;
        let original = current.get(gap_end..end)?;
        if assigned {
            completed.extend_from_slice(original);
        } else {
            if Some(original) != change.before.get(edit.old.clone()) {
                return None;
            }
            completed.extend_from_slice(change.after.get(edit.new.clone())?);
        }
        offset = end;
        old_offset = edit.old.end;
    }
    completed.extend_from_slice(current.get(offset..)?);
    Some(completed)
}

fn listed_paths(repo: &Repository, base: &git2::Tree<'_>) -> Result<BTreeSet<PathBuf>> {
    let mut options = DiffOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_typechange(true)
        .update_index(false);
    let diff = with_filters(
        repo,
        GitEnvironmentPolicy::ScrubInherited,
        FilterUse::Capture,
        &|| Ok(()),
        || repo.diff_tree_to_workdir_with_index(Some(base), Some(&mut options)).map_err(failed),
    )?;
    let beside_jujutsu = match repo.workdir() {
        Some(folder) => jujutsu_manages(folder, repo.commondir(), crate::tracked_jujutsu_paths)?,
        None => false,
    };
    let mut paths = BTreeSet::new();
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if let Some(path) = file.path()
                && !(beside_jujutsu && path.starts_with(JUJUTSU_DIRECTORY))
            {
                paths.insert(path.to_path_buf());
            }
        }
    }
    Ok(paths)
}

fn changed_paths(
    source: &Repository,
    snapshot: &Snapshot,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Vec<String>> {
    let repo = Repository::open(source.path()).map_err(failed)?;
    let odb = repo.odb().map_err(failed)?;
    let _memory = odb.add_new_mempack_backend(MEMORY_OBJECT_PRIORITY).map_err(failed)?;
    let paths = snapshot
        .changes
        .iter()
        .flat_map(|change| [&change.old_path, &change.new_path])
        .flatten()
        .cloned()
        .collect();
    let base = repo.find_tree(snapshot.base).map_err(failed)?;
    let current = worktree_tree(&repo, &base, &paths, checkpoint)?;
    let current = repo.find_tree(current).map_err(failed)?;
    let mut changed = Vec::new();
    for path in paths {
        let expected =
            snapshot.changes.iter().find(|change| change.new_path.as_ref() == Some(&path));
        let expected = match expected {
            Some(change) if change.mode != 0 => Some((
                Oid::hash_object_ext(git2::ObjectType::Blob, &change.after, repo.object_format())
                    .map_err(failed)?,
                change.mode,
            )),
            _ => None,
        };
        let actual = tree_file(&current, &path)?;
        if actual != expected {
            changed.push(crate::path_identity::encode(path.as_os_str().as_bytes()));
        }
    }
    Ok(changed)
}

fn worktree_tree(
    repo: &Repository,
    base: &git2::Tree<'_>,
    paths: &BTreeSet<PathBuf>,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Oid> {
    let mut index = repo.index().map_err(failed)?;
    index.read_tree(base).map_err(failed)?;
    if paths.len() > MAX_CHANGED_PATHS {
        return Err(invalid(LIMIT));
    }
    let mut bytes = 0usize;
    with_filters(repo, GitEnvironmentPolicy::ScrubInherited, FilterUse::Capture, checkpoint, || {
        for raw in paths {
            checkpoint()?;
            let encoded = crate::path_identity::encode(raw.as_os_str().as_bytes());
            let relative = crate::validation::validated_diff_path(&encoded)?;
            let path = crate::validation::validated_diff_index_entry_path(repo, &encoded)?;
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    if index.get_path(&relative, 0).is_some() {
                        index.remove_path(&relative).map_err(failed)?;
                    }
                    continue;
                }
                Err(error) => return Err(io_error(error)),
            };
            if metadata.is_dir() {
                let kind = if crate::discard::holds_repository(&path)? {
                    "nested repository or submodule"
                } else {
                    "directory replacing a file"
                };
                return Err(invalid(&format!("split changes cannot include a {kind}: {encoded}")));
            }
            if !metadata.is_file() && !metadata.is_symlink() {
                return Err(invalid(&format!("{UNSUPPORTED}: {encoded}")));
            }
            bytes = bytes
                .checked_add(usize::try_from(metadata.len()).map_err(|_| invalid(LIMIT))?)
                .ok_or_else(|| invalid(LIMIT))?;
            if bytes > MAX_SPLIT_BYTES {
                return Err(invalid(LIMIT));
            }
            index.add_path(&relative).map_err(|error| invalid(&format!("{encoded}: {error}")))?;
            let entry = index.get_path(&relative, 0).ok_or_else(|| invalid(UNSUPPORTED))?;
            if entry.mode == u32::from(FileMode::Commit) {
                return Err(invalid(&format!(
                    "split changes cannot include a submodule: {encoded}"
                )));
            }
            let (size, _) = repo.odb().and_then(|odb| odb.read_header(entry.id)).map_err(failed)?;
            if size > MAX_SPLIT_BYTES {
                return Err(invalid(LIMIT));
            }
        }
        index.write_tree_to(repo).map_err(failed)
    })
}

fn refuse_partly_staged(
    repo: &Repository,
    base: &git2::Tree<'_>,
    full: &git2::Tree<'_>,
    index: &Index,
) -> Result<()> {
    let mut staged = Index::new_ext(repo.object_format()).map_err(failed)?;
    for entry in index.iter().filter(|entry| !crate::commit::is_intent_to_add(entry)) {
        staged.add(&entry).map_err(failed)?;
    }
    let staged = repo.find_tree(staged.write_tree_to(repo).map_err(failed)?).map_err(failed)?;
    let mut options = DiffOptions::new();
    options.include_typechange(true);
    for delta in repo
        .diff_tree_to_tree(Some(base), Some(&staged), Some(&mut options))
        .map_err(failed)?
        .deltas()
    {
        let file = delta.new_file();
        let path = file.path().ok_or_else(|| invalid(UNSUPPORTED))?;
        let working = tree_file(full, path)?;
        let selected = if file.exists() { Some((file.id(), file.mode().into())) } else { None };
        if working != selected {
            return Err(invalid(&format!(
                "partly staged: {}",
                crate::path_identity::encode(path.as_os_str().as_bytes())
            )));
        }
    }
    Ok(())
}

fn blob_bytes(repo: &Repository, oid: Oid, total: &mut usize) -> Result<Vec<u8>> {
    if oid.is_zero() {
        return Ok(Vec::new());
    }
    let (size, kind) = repo.odb().and_then(|odb| odb.read_header(oid)).map_err(failed)?;
    *total = total.checked_add(size).ok_or_else(|| invalid(LIMIT))?;
    if *total > MAX_SPLIT_BYTES {
        return Err(invalid(LIMIT));
    }
    if kind != git2::ObjectType::Blob {
        return Err(invalid(UNSUPPORTED));
    }
    Ok(repo.find_blob(oid).map_err(failed)?.content().to_vec())
}

fn head_matches(repo: &Repository, snapshot: &Snapshot, expected: Oid) -> Result<bool> {
    let reference = repo.find_reference(HEAD_REF).map_err(failed)?;
    Ok(reference.symbolic_target().map_err(failed)? == snapshot.head_reference.as_deref()
        && repo.refname_to_id(HEAD_REF).map_err(failed)? == expected)
}

// Written only over the state last read, under index.lock.
fn publish_index(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    tree: Oid,
    snapshot: &Snapshot,
    expected: &mut Oid,
) -> Result<bool> {
    let mut target = Index::new_ext(repo.object_format()).map_err(failed)?;
    target.read_tree(&repo.find_tree(tree).map_err(failed)?).map_err(failed)?;
    let (mut index, lock) = IndexLock::take(repo, OPERATION)?;
    if index.has_conflicts() || crate::commit::staged_tree(repo, failed)?.id() != *expected {
        return Ok(false);
    }
    index.clear().map_err(failed)?;
    for entry in target.iter() {
        let path = Path::new(std::ffi::OsStr::from_bytes(&entry.path));
        match snapshot.original.get_path(path, 0) {
            Some(original)
                if original.id == entry.id
                    && original.mode == entry.mode
                    && !crate::commit::is_intent_to_add(&original) =>
            {
                index.add(&original).map_err(failed)?
            }
            _ => index.add(&entry).map_err(failed)?,
        }
    }
    for entry in snapshot.original.iter().filter(crate::commit::is_intent_to_add) {
        let path = Path::new(std::ffi::OsStr::from_bytes(&entry.path));
        if target.get_path(path, 0).is_none() {
            index.add(&entry).map_err(failed)?;
        }
    }
    crate::external_filter::commit_index(repo, environment, lock)?;
    *expected = tree;
    Ok(true)
}

type IndexEntries = Vec<(Vec<u8>, u32, Oid, u16, u16)>;

fn index_entries(index: &Index) -> IndexEntries {
    index
        .iter()
        .map(|entry| (entry.path, entry.mode, entry.id, entry.flags, entry.flags_extended))
        .collect()
}

struct IndexBackup {
    entries: IndexEntries,
}

impl IndexBackup {
    fn read(repo: &Repository) -> Result<Self> {
        let mut index = repo.index().map_err(failed)?;
        index.read(true).map_err(failed)?;
        Ok(Self { entries: index_entries(&index) })
    }
}

pub(super) fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}
pub(super) fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}
pub(super) fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
