use std::collections::BTreeSet;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use git2::{Delta, DiffFindOptions, DiffOptions, FileMode, Index, Oid, Patch, Repository};
use shared_errors::{Error, Result};
use shared_types::split_changes::{
    MAX_SPLIT_BLOCKS, MAX_SPLIT_BYTES, SplitBlock, SplitBlockKind, SplitBlocks, SplitCommitRequest,
    SplitOutcome, SplitStop,
};
use shared_types::{CommitRequest, remote_protocol::RpcTypedFailure};

use crate::GitEnvironmentPolicy;
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "split_changes";
const LIMIT: &str = "split changes supports at most 500 blocks and 32 MiB of changed content";
const ACTIVE: &str =
    "split changes requires no active merge, rebase, cherry-pick or bisect and no index conflicts";
const STALE: &str = "split changes fingerprint differs; list blocks again";
const INVARIANT: &str = "split changes tree verification failed; HEAD and index restored; working files were not written";
const UNSUPPORTED: &str = "split changes requires regular files or symlinks, with safe paths";
const HOOK_CHANGED_TREE: &str =
    "a commit hook changed the planned tree or HEAD; original HEAD and index restored";
const HOOK_CHANGED_FILES: &str =
    "a commit hook changed working files; HEAD and index restored; hook file edits remain";
const RESTORED: &str = "split changes rollback";
const REGULAR_MODE: u32 = 0o100644;
const EXECUTABLE_MODE: u32 = 0o100755;
const SYMLINK_MODE: u32 = 0o120000;
const EXECUTABLE_BITS: u32 = 0o111;
const MAX_CHANGED_PATHS: usize = MAX_SPLIT_BLOCKS * 2;
const HEAD_REF: &str = "HEAD";
const BISECT_START: &str = "BISECT_START";
const INVALID_SIGNATURE: &str = "split commit signature is malformed";
const UNKNOWN_BLOCK: &str = "unknown split block number";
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
    worktree: Oid,
    tracked: crate::staging::SnapshotPaths,
}

pub fn list_split_blocks(repo_path: &str) -> Result<SplitBlocks> {
    let repo = open_repository(repo_path)?;
    Ok(capture(&repo)?.listing)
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
    let snapshot = capture(&repo)?;
    if request.plan.fingerprint != snapshot.listing.fingerprint {
        return Err(invalid(STALE));
    }
    let population = snapshot.listing.blocks.len();
    if request
        .plan
        .commits
        .iter()
        .flat_map(|commit| &commit.blocks)
        .any(|n| *n as usize > population)
    {
        return Err(invalid(UNKNOWN_BLOCK));
    }
    let all = snapshot.listing.blocks.iter().map(|block| block.number).collect();
    if selected_tree(&repo, &snapshot, &all)? != snapshot.full {
        return Err(invalid(UNREPRESENTABLE));
    }
    let backup = IndexBackup::read(&repo)?;
    checkpoint()?;
    if crate::staging::snapshot(&repo)?.to_string() != snapshot.listing.fingerprint {
        return Err(invalid(STALE));
    }
    let result = run_commits(repo_path, &repo, &snapshot, request, environment, checkpoint);
    match result {
        Ok(outcome) => Ok(outcome),
        Err(error) => {
            let restored = restore(&repo, &snapshot, &backup);
            match restored {
                Ok(()) => Err(error),
                Err(cleanup) => Err(error.with_cleanup(cleanup)),
            }
        }
    }
}

fn run_commits(
    path: &str,
    repo: &Repository,
    snapshot: &Snapshot,
    request: &SplitCommitRequest,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<SplitOutcome> {
    let mut selected = BTreeSet::new();
    let mut outcome = SplitOutcome {
        commits: Vec::new(),
        rest: Vec::new(),
        stopped: None,
        hook_changed_files: false,
    };
    let mut expected_head = snapshot.head;
    for (position, commit) in request.plan.commits.iter().enumerate() {
        checkpoint()?;
        if !head_matches(repo, snapshot, expected_head)? {
            return Err(invalid(HOOK_CHANGED_TREE));
        }
        selected.extend(&commit.blocks);
        let planned = selected_tree(repo, snapshot, &selected)?;
        publish_index(repo, planned)?;
        let committed = crate::create_commit(
            path,
            &CommitRequest {
                message: commit.message.clone(),
                author: request.author.clone(),
                author_date: None,
                committer_date: None,
                no_verify: false,
            },
            environment,
        );
        outcome.hook_changed_files |=
            crate::staging::snapshot_worktree(repo, &snapshot.tracked)? != snapshot.worktree;
        match committed {
            Ok(commit) => {
                let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?;
                if !head_matches(repo, snapshot, head.id())?
                    || head.tree_id() != planned
                    || head.parent_count() != 1
                    || head.parent_id(0).map_err(failed)? != expected_head
                {
                    return Err(invalid(HOOK_CHANGED_TREE));
                }
                expected_head = head.id();
                outcome.commits.push(commit);
                if outcome.hook_changed_files {
                    return Err(invalid(HOOK_CHANGED_FILES));
                }
            }
            Err(error) => {
                if !head_matches(repo, snapshot, expected_head)? {
                    return Err(invalid(HOOK_CHANGED_TREE));
                }
                for number in &commit.blocks {
                    selected.remove(number);
                }
                outcome.stopped = Some(Box::new(SplitStop {
                    commit_number: position + 1,
                    failure: RpcTypedFailure::from_error(&error)?,
                    detail: error.to_string(),
                }));
                break;
            }
        }
    }
    publish_index(repo, snapshot.full)?;
    let staged = crate::commit::staged_tree(repo, failed)?;
    let all = snapshot.listing.blocks.iter().map(|block| block.number).collect();
    if staged.id() != snapshot.full || selected_tree(repo, snapshot, &all)? != snapshot.full {
        return Err(invalid(INVARIANT));
    }
    if !outcome.hook_changed_files
        && crate::staging::snapshot_worktree(repo, &snapshot.tracked)? != snapshot.worktree
    {
        return Err(invalid(INVARIANT));
    }
    outcome.rest = snapshot
        .listing
        .blocks
        .iter()
        .filter(|block| !selected.contains(&block.number))
        .map(|block| block.number)
        .collect();
    Ok(outcome)
}

fn capture(repo: &Repository) -> Result<Snapshot> {
    if crate::sequence_state::repository_operation_in_progress(repo)?
        || repo.index().map_err(failed)?.has_conflicts()
        || repo.path().join(BISECT_START).try_exists().map_err(io_error)?
    {
        return Err(invalid(ACTIVE));
    }
    let fingerprint = crate::staging::snapshot(repo)?;
    let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?;
    let base = head.tree().map_err(failed)?;
    let full = worktree_tree(repo)?;
    let target = repo.find_tree(full).map_err(failed)?;
    let mut options = DiffOptions::new();
    options.context_lines(0).interhunk_lines(0).ignore_filemode(false).include_typechange(true);
    let mut diff =
        repo.diff_tree_to_tree(Some(&base), Some(&target), Some(&mut options)).map_err(failed)?;
    diff.find_similar(Some(DiffFindOptions::new().renames(true))).map_err(failed)?;
    let index = repo.index().map_err(failed)?;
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
    let mut tracked = crate::staging::SnapshotPaths::default();
    tracked.add_index(&index)?;
    let mut original = Index::new_ext(repo.object_format()).map_err(failed)?;
    original.read_tree(&base).map_err(failed)?;
    tracked.add_index(&original)?;
    let worktree = crate::staging::snapshot_worktree(repo, &tracked)?;
    if crate::staging::snapshot(repo)? != fingerprint {
        return Err(invalid(STALE));
    }
    let head_reference = repo
        .find_reference(HEAD_REF)
        .map_err(failed)?
        .symbolic_target()
        .map_err(failed)?
        .map(str::to_owned);
    Ok(Snapshot {
        head: head.id(),
        head_reference,
        base: base.id(),
        full,
        listing,
        changes,
        worktree,
        tracked,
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
        for position in 0..patch.num_hunks() {
            let (hunk, _) = patch.hunk(position).map_err(failed)?;
            let number = next_number(listing)?;
            change.edits.push(Edit {
                number,
                old: byte_range(&change.before, hunk.old_start(), hunk.old_lines())?,
                new: byte_range(&change.after, hunk.new_start(), hunk.new_lines())?,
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

fn byte_range(content: &[u8], start: u32, count: u32) -> Result<Range<usize>> {
    let first =
        if count == 0 { start } else { start.checked_sub(1).ok_or_else(|| invalid(UNSUPPORTED))? }
            as usize;
    let mut offsets = vec![0];
    for (position, byte) in content.iter().enumerate() {
        if *byte == b'\n' {
            offsets.push(position + 1);
        }
    }
    if offsets.last() != Some(&content.len()) {
        offsets.push(content.len());
    }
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

fn worktree_tree(repo: &Repository) -> Result<Oid> {
    let original = repo.index().map_err(failed)?;
    let mut index = Index::new_ext(repo.object_format()).map_err(failed)?;
    for entry in original.iter().filter(|entry| !crate::commit::is_intent_to_add(entry)) {
        index.add(&entry).map_err(failed)?;
    }
    let mut bytes = 0usize;
    let root = crate::working_file::working_root(repo)?;
    let paths = crate::status::dirty_workdir_paths(repo, true, true)?;
    if paths.len() > MAX_CHANGED_PATHS {
        return Err(invalid(LIMIT));
    }
    for raw in paths {
        let encoded = crate::path_identity::encode(&raw);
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
        let (content, mode) = if metadata.is_symlink() {
            (
                std::fs::read_link(path).map_err(io_error)?.as_os_str().as_bytes().to_vec(),
                SYMLINK_MODE,
            )
        } else if metadata.is_file() {
            let remaining = MAX_SPLIT_BYTES.checked_sub(bytes).ok_or_else(|| invalid(LIMIT))?;
            let inspection =
                match crate::working_file::inspect_working_blob_at(&root, &encoded, remaining)? {
                    crate::working_file::WorkingImageInspection::Ready(inspection) => inspection,
                    crate::working_file::WorkingImageInspection::TooLarge { .. } => {
                        return Err(invalid(LIMIT));
                    }
                    crate::working_file::WorkingImageInspection::Unavailable(_) => {
                        return Err(invalid(UNSUPPORTED));
                    }
                };
            let mode =
                if inspection.mode & EXECUTABLE_BITS == 0 { REGULAR_MODE } else { EXECUTABLE_MODE };
            (inspection.bytes, mode)
        } else {
            return Err(invalid(UNSUPPORTED));
        };
        bytes = bytes.checked_add(content.len()).ok_or_else(|| invalid(LIMIT))?;
        if bytes > MAX_SPLIT_BYTES {
            return Err(invalid(LIMIT));
        }
        let oid = repo.blob(&content).map_err(failed)?;
        index.add(&crate::discard::index_entry(raw, oid, mode)).map_err(failed)?;
    }
    index.write_tree_to(repo).map_err(failed)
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

fn publish_index(repo: &Repository, tree: Oid) -> Result<()> {
    let mut index = repo.index().map_err(failed)?;
    index.read_tree(&repo.find_tree(tree).map_err(failed)?).map_err(failed)?;
    index.write().map_err(failed)
}

struct IndexBackup {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}

impl IndexBackup {
    fn read(repo: &Repository) -> Result<Self> {
        let path =
            repo.index().map_err(failed)?.path().ok_or_else(|| invalid(UNSUPPORTED))?.to_path_buf();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(error)),
        };
        Ok(Self { path, bytes })
    }
}

fn restore(repo: &Repository, snapshot: &Snapshot, backup: &IndexBackup) -> Result<()> {
    let head = match &snapshot.head_reference {
        Some(name) => repo
            .reference(name, snapshot.head, true, RESTORED)
            .map_err(failed)
            .and_then(|_| repo.set_head(name).map_err(failed)),
        None => repo.set_head_detached(snapshot.head).map_err(failed),
    };
    let index = match &backup.bytes {
        Some(bytes) => crate::atomic_write::publish(&backup.path, bytes, false).map_err(io_error),
        None => match std::fs::remove_file(&backup.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(error)),
        },
    };
    match (head, index) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(error.with_cleanup(cleanup)),
    }
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}
fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}
fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
