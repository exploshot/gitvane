use git2::{BranchType, ErrorCode, Oid, Repository, RepositoryState};
use shared_errors::Error;
use shared_types::DiscardCaptureOutcome;
pub use shared_types::{MergeCleanup, MergeOutcome, MergeStatus};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;

use crate::StructuralPolicy;
use crate::autostash::{self, AutostashFile};
use crate::commit_message::conflict_comment;
use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, commit_index,
};
use crate::git_environment::GitEnvironmentPolicy;
use crate::open_change::OpenChange;
use crate::operation_state::MergeState;
use crate::programs::hooks::{HookCall, HookName, HookOutcome, run_hook};
use crate::repository::{git_err, open_repository};
use crate::sequence_state::repository_operation_in_progress;
use crate::structural_replay;
use crate::switch::{self, IntegrationChangesMode};
use crate::tree_merge::{MergeBase, MergeRequest, MergeSide, TreeMerge, apply_merge, merge_trees};
use crate::tree_switch::IgnoredFiles;

const MERGE: &str = "merge";
const NO_FF: &str = "--no-ff";
const FF_ONLY: &str = "--ff-only";
const MERGE_MESSAGE_FILE: &str = "MERGE_MSG";
const INVALID_MESSAGE: &str = "merge message contains NUL";
const BLANK_MESSAGE: &str = "merge message is blank";
const INVALID_STATE: &str = "repository is not in a merge";
const MERGE_ALREADY_ACTIVE: &str = "repository already has an operation in progress";
const NOT_FAST_FORWARD: &str = "the current tip is not an ancestor of the target";
const UNRELATED_HISTORIES: &str = "refusing to merge unrelated histories";
const COMMENT_CHAR: &str = "#";
const NO_FF_MODE: &str = "no-ff";
const HEAD_SHORTHAND_OPERATION: &str = "merge_head_shorthand";
const STRUCTURAL_MERGE_RECORD: &str = "gitvane-structural-merge.json";
const MAX_STRUCTURAL_MERGE_RECORD_BYTES: usize = 4 * 1024 * 1024;
const MAX_MERGE_HEAD_BYTES: usize = 64 * 1024;
const SUPPRESS_DEST_KEY: &str = "merge.suppressdest";
const DEFAULT_SUPPRESSED_BRANCHES: [&str; 2] = ["main", "master"];
const INDEX_STAGE_MASK: u16 = 0x3000;
const STRUCTURAL_INDEX_ENTRY_MISSING: &str = "structurally resolved path is absent from index";
const MERGE_AUTOSTASH_KEY: &str = "merge.autostash";
const MERGE_STRATEGY_REFLOG: &str = "Merge made by the 'ort' strategy.";
const DETACHED_HEAD_EXPRESSION: &str = "HEAD";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuralMergeRecord {
    head_oid: String,
    merge_head_oid: String,
    paths: Vec<StructuralMergePath>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuralMergePath {
    path: String,
    oid: String,
}

pub fn start_merge(
    repo_path: &str,
    revision: &str,
    no_ff: bool,
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    let flag = no_ff.then_some(NO_FF);
    run_merge(repo_path, revision, flag, message, environment, policy)
}

pub fn start_fast_forward_merge(
    repo_path: &str,
    revision: &str,
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    run_merge(repo_path, revision, Some(FF_ONLY), message, environment, policy)
}

fn run_merge(
    repo_path: &str,
    revision: &str,
    flag: Option<&str>,
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    if message.is_some_and(|value| value.contains('\0')) {
        return Err(Error::Validation { reason: INVALID_MESSAGE.to_owned() });
    }
    let change = OpenChange::begin(MERGE)?;
    let mut repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    if repository_operation_in_progress(&repo)? {
        return Err(Error::Validation { reason: MERGE_ALREADY_ACTIVE.to_owned() });
    }
    let target = resolve_target(&repo, revision)?;
    let before = {
        let head_ref = repo.head().map_err(|error| git_err(MERGE, error))?;
        head_ref.peel_to_commit().map_err(|error| git_err(MERGE, error))?.id()
    };
    // git writes ORIG_HEAD before any later refusal (ff-only, unrelated
    // histories, local changes, hooks) and even when already up to date;
    // see NGG-4248.
    crate::operation_state::write_worktree_ref(
        &repo,
        environment,
        crate::operation_state::WorktreeRef::OrigHead,
        before,
    )?;
    let up_to_date = before == target
        || repo.graph_descendant_of(before, target).map_err(|error| git_err(MERGE, error))?;
    if up_to_date {
        return Ok(up_to_date_outcome(before));
    }
    let fast_forwardable =
        repo.graph_descendant_of(target, before).map_err(|error| git_err(MERGE, error))?;
    if flag == Some(FF_ONLY) && !fast_forwardable {
        let head_ref = repo.head().map_err(|error| git_err(MERGE, error))?;
        let branch_name = head_ref.shorthand().map_err(|error| git_err(MERGE, error))?.to_owned();
        return Err(Error::BranchFastForwardRefused {
            branch_name,
            detail: NOT_FAST_FORWARD.to_owned(),
        });
    }
    let no_ff = flag == Some(NO_FF);
    let merge_bases = repo.merge_bases(before, target).map_err(|error| git_err(MERGE, error))?;
    if merge_bases.is_empty() {
        return Err(Error::Validation { reason: UNRELATED_HISTORIES.to_owned() });
    }
    prepare_merge_checkout(&repo, environment, target, &merge_bases)?;
    create_merge_autostash(&mut repo, environment)?;
    switch::check_integration_changes(&repo, target, IntegrationChangesMode::Merge { no_ff })?;
    let outcome = if fast_forwardable && !no_ff {
        let head_ref = repo.head().map_err(|error| git_err(MERGE, error))?;
        fast_forward_to(&repo, environment, &head_ref, before, target, revision, message)?
    } else {
        true_merge(&repo, environment, policy, (before, target), revision, message, no_ff)?
    };
    if matches!(outcome.status, MergeStatus::Merged) {
        apply_pending_merge_autostash(&mut repo, environment)?;
    }
    change.complete();
    Ok(outcome)
}

fn commit_tree_for_checkout(repo: &Repository, oid: Oid) -> Result<git2::Tree<'_>, Error> {
    match repo.find_commit(oid).and_then(|commit| commit.tree()) {
        Ok(tree) => Ok(tree),
        Err(error) => Err(crate::promisor::object_lookup_error(repo, oid, MERGE, error)?),
    }
}

fn prepare_merge_checkout(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    target: Oid,
    bases: &[Oid],
) -> Result<(), Error> {
    let target_tree = commit_tree_for_checkout(repo, target)?;
    crate::promisor::prepare_checkout(repo, environment, &target_tree)?;
    for &base in bases {
        let base_tree = commit_tree_for_checkout(repo, base)?;
        crate::promisor::prepare_checkout(repo, environment, &base_tree)?;
    }
    Ok(())
}

fn merge_autostash_enabled(repo: &Repository) -> Result<bool, Error> {
    let config = repo.config().map_err(|error| git_err(MERGE, error))?;
    match config.get_bool(MERGE_AUTOSTASH_KEY) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(MERGE, error)),
    }
}

fn create_merge_autostash(
    repo: &mut Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    if !merge_autostash_enabled(repo)? {
        return Ok(());
    }
    autostash::create_autostash(repo, environment, AutostashFile::Merge)?;
    Ok(())
}

fn apply_pending_merge_autostash(
    repo: &mut Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    autostash::apply_autostash(repo, environment, AutostashFile::Merge)?;
    Ok(())
}

fn resolve_target(repo: &Repository, revision: &str) -> Result<Oid, Error> {
    repo.revparse_single(revision)
        .and_then(|object| object.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| git_err(MERGE, error))
}

fn fast_forward_to(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    head_ref: &git2::Reference<'_>,
    before: Oid,
    target: Oid,
    revision: &str,
    message: Option<&str>,
) -> Result<MergeOutcome, Error> {
    crate::tree_switch::switch_tree(repo, environment, Some(before), target, IgnoredFiles::Keep)?;
    let ref_name = head_ref.name().map_err(|error| git_err(MERGE, error))?;
    let mut reflog = format!("merge {revision}: Fast-forward");
    if message.is_some() {
        reflog.push_str(" (no commit created; -m option ignored)");
    }
    // A plain lock+set_target never compared the old value, so a concurrent
    // mover's commit could be silently overwritten; see NGG-4248.
    crate::ref_transaction::update(repo, environment, ref_name, Some(target), before, reflog)?;
    Ok(MergeOutcome {
        local_changes: None,
        status: MergeStatus::Merged,
        head_oid: target.to_string(),
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    })
}

pub(crate) fn fast_forward_merge(
    repo_path: &str,
    branch_ref: &str,
    previous: Oid,
    target: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let change = OpenChange::begin(MERGE)?;
    let repo = open_repository(repo_path)?;
    let head = repo.head().map_err(|error| git_err(MERGE, error))?;
    if head.name().map_err(|error| git_err(MERGE, error))? != branch_ref
        || head.target() != Some(previous)
    {
        return Ok(false);
    }
    crate::tree_switch::switch_tree(
        &repo,
        environment,
        Some(previous),
        target,
        IgnoredFiles::Keep,
    )?;
    // A plain lock+set_target never compared the old value, so a concurrent
    // mover's commit could be silently overwritten; see NGG-4248.
    crate::ref_transaction::update(
        &repo,
        environment,
        branch_ref,
        Some(target),
        previous,
        "pull: Fast-forward",
    )?;
    let head = repo.head().map_err(|error| git_err(MERGE, error))?;
    let moved = head.name().map_err(|error| git_err(MERGE, error))? == branch_ref
        && head.target() == Some(target);
    change.complete();
    Ok(moved)
}

fn true_merge(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
    tips: (Oid, Oid),
    revision: &str,
    message: Option<&str>,
    no_ff: bool,
) -> Result<MergeOutcome, Error> {
    let (before, target) = tips;
    let before_commit = repo.find_commit(before).map_err(|error| git_err(MERGE, error))?;
    let target_commit = repo.find_commit(target).map_err(|error| git_err(MERGE, error))?;
    let bases = repo.merge_bases(before, target).map_err(|error| git_err(MERGE, error))?;
    let base = MergeBase::Commits(bases.iter().copied().collect());
    let request = MergeRequest {
        base,
        ours: MergeSide { tree: before_commit.tree_id(), label: "HEAD".to_owned() },
        theirs: MergeSide { tree: target_commit.tree_id(), label: revision.to_owned() },
        options: crate::merge_options::MergeOptions::default(),
    };
    // A no-op checkpoint ignored with_process_limit/with_unattended_processes
    // entirely; see NGG-4248 (review B L3).
    let mut merged =
        merge_trees(repo, environment, &request, &crate::external_filter::cancellation)?;
    let had_conflicts = !merged.conflicts.is_empty();
    let mut structurally_resolved_paths = Vec::new();
    if had_conflicts && policy.is_enabled() {
        let mut index = index_from_tree_merge(repo, &merged)?;
        let resolved = structural_replay::resolve_merge_conflicts_in_memory(repo, &mut index)?;
        if !resolved.is_empty() {
            merged = tree_merge_from_index(repo, &index, merged.messages)?;
            structurally_resolved_paths = resolved;
        }
    }
    let still_conflicted = had_conflicts && !merged.conflicts.is_empty();
    let full_message = full_merge_message(repo, revision, message)?;
    // git writes MERGE_HEAD/MERGE_MODE/MERGE_MSG before touching the
    // worktree, so an abort can still recover from a failure in between;
    // see NGG-4248.
    MergeState {
        heads: vec![target],
        mode: no_ff.then_some(NO_FF_MODE),
        message: full_message.clone(),
    }
    .write(repo)?;
    if still_conflicted {
        // git lists "# Conflicts:" in pathname order regardless of how the
        // merge discovered each path (rename handling appends out of
        // order); see NGG-4248.
        let mut paths: Vec<Vec<u8>> =
            merged.conflicts.iter().map(|conflict| conflict.path.clone()).collect();
        paths.sort();
        let mut with_comment = full_message.clone();
        with_comment.extend(conflict_comment(&paths, COMMENT_CHAR));
        write_merge_msg(repo, &with_comment)?;
    }
    apply_merge(repo, environment, before, &merged, IgnoredFiles::Overwrite)?;
    if had_conflicts {
        write_structural_merge_record(repo, &before.to_string(), &structurally_resolved_paths)?;
        let status = if still_conflicted { MergeStatus::Conflicted } else { MergeStatus::Paused };
        return Ok(MergeOutcome {
            local_changes: None,
            status,
            head_oid: before.to_string(),
            structurally_resolved_paths,
            cleanup: MergeCleanup::default(),
            discard: DiscardCaptureOutcome::default(),
        });
    }
    let draft = CommitRequestDraft {
        kind: CommitKind::Merge,
        parents: vec![before, target],
        author: None,
        committer_date: None,
        message: full_message,
        clean_up: CleanUp::Whitespace,
        hooks: HookPolicy {
            pre: Some(HookName::PreMergeCommit),
            prepare: Some(PrepareSource::Merge),
            commit_msg: true,
            post_commit: false,
        },
        allow_empty: true,
        reflog: format!("merge {revision}: {MERGE_STRATEGY_REFLOG}").into_bytes(),
    };
    let written = commit_index(repo, environment, draft)?;
    run_post_merge_hook(repo, environment)?;
    Ok(MergeOutcome {
        local_changes: None,
        status: MergeStatus::Merged,
        head_oid: written.oid.to_string(),
        structurally_resolved_paths,
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    })
}

fn run_post_merge_hook(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    let call = HookCall {
        name: HookName::PostMerge,
        arguments: vec![std::ffi::OsString::from("0")],
        input: None,
        environment: Vec::new(),
    };
    match run_hook(repo, environment, call, None)? {
        HookOutcome::Absent | HookOutcome::Ignored(_) | HookOutcome::Passed(_) => Ok(()),
        HookOutcome::Refused(_) => Ok(()),
    }
}

pub(crate) fn index_from_tree_merge(
    repo: &Repository,
    merged: &TreeMerge,
) -> Result<git2::Index, Error> {
    let tree = repo.find_tree(merged.tree).map_err(|error| git_err(MERGE, error))?;
    let mut index =
        git2::Index::new_ext(repo.object_format()).map_err(|error| git_err(MERGE, error))?;
    index.read_tree(&tree).map_err(|error| git_err(MERGE, error))?;
    for conflict in &merged.conflicts {
        let native = std::path::Path::new(std::ffi::OsStr::from_bytes(&conflict.path));
        for stage in 0..=3 {
            match index.remove(native, stage) {
                Ok(()) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_err(MERGE, error)),
            }
        }
        for (slot, entry) in conflict.entries.iter().enumerate() {
            if let Some((mode, oid)) = entry {
                let stage_bits = (slot as u16 + 1) << 12;
                let mut owned = crate::discard::index_entry(conflict.path.clone(), *oid, *mode);
                owned.flags = (owned.flags & !INDEX_STAGE_MASK) | stage_bits;
                index.add(&owned).map_err(|error| git_err(MERGE, error))?;
            }
        }
    }
    Ok(index)
}

pub(crate) fn tree_merge_from_index(
    repo: &Repository,
    index: &git2::Index,
    messages: Vec<String>,
) -> Result<TreeMerge, Error> {
    let mut clean =
        git2::Index::new_ext(repo.object_format()).map_err(|error| git_err(MERGE, error))?;
    for entry in index.iter() {
        if entry.flags & INDEX_STAGE_MASK == 0 {
            clean.add(&entry).map_err(|error| git_err(MERGE, error))?;
        }
    }
    let tree = clean.write_tree_to(repo).map_err(|error| git_err(MERGE, error))?;
    let mut conflicts = Vec::new();
    for conflict in index.conflicts().map_err(|error| git_err(MERGE, error))? {
        let conflict = conflict.map_err(|error| git_err(MERGE, error))?;
        let path = conflict
            .ancestor
            .as_ref()
            .or(conflict.our.as_ref())
            .or(conflict.their.as_ref())
            .map(|entry| entry.path.clone())
            .ok_or_else(|| Error::Validation {
                reason: "merge conflict has no path-bearing entry".to_owned(),
            })?;
        let entries = [
            conflict.ancestor.as_ref().map(|entry| (entry.mode, entry.id)),
            conflict.our.as_ref().map(|entry| (entry.mode, entry.id)),
            conflict.their.as_ref().map(|entry| (entry.mode, entry.id)),
        ];
        conflicts.push(crate::tree_merge::ConflictStages { path, entries });
    }
    Ok(TreeMerge { tree, conflicts, messages })
}

pub fn continue_merge(
    repo_path: &str,
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    if message.is_some_and(|value| value.contains('\0')) {
        return Err(Error::Validation { reason: INVALID_MESSAGE.to_owned() });
    }
    if message.is_some_and(|value| value.trim().is_empty()) {
        return Err(Error::Validation { reason: BLANK_MESSAGE.to_owned() });
    }
    let change = OpenChange::begin(MERGE)?;
    let mut repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: INVALID_STATE.to_owned() });
    }
    let state = MergeState::read(&repo)?
        .ok_or_else(|| Error::Validation { reason: INVALID_STATE.to_owned() })?;
    let mut index = repo.index().map_err(|error| git_err(MERGE, error))?;
    index.read(true).map_err(|error| git_err(MERGE, error))?;
    if index.has_conflicts() {
        let resolved = if policy.is_enabled() {
            structural_replay::resolve_merge_conflicts(&repo, &mut index)?
        } else {
            Vec::new()
        };
        write_structural_merge_record(&repo, &head_oid(&repo)?, &resolved)?;
        let status =
            if index.has_conflicts() { MergeStatus::Conflicted } else { MergeStatus::Paused };
        let outcome = MergeOutcome {
            local_changes: None,
            status,
            head_oid: head_oid(&repo)?,
            structurally_resolved_paths: resolved,
            cleanup: MergeCleanup::default(),
            discard: DiscardCaptureOutcome::default(),
        };
        change.complete();
        return Ok(outcome);
    }
    let head = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| git_err(MERGE, error))?;
    let mut parents = vec![head];
    parents.extend(state.heads);
    let final_message = match message {
        Some(text) => text.as_bytes().to_vec(),
        None => state.message,
    };
    let message_path = repo.path().join(MERGE_MESSAGE_FILE);
    let original_message = std::fs::read(&message_path).map_err(|error| Error::Repo {
        operation: MERGE,
        path: Some(message_path.clone()),
        detail: error.to_string(),
    })?;
    if message.is_some() {
        write_merge_msg(&repo, &final_message)?;
    }
    // Plain `merge --continue` is the editor path (strip comments); an
    // explicit message is `commit --no-edit --cleanup=whitespace` (NGG-4248).
    let clean_up = if message.is_some() { CleanUp::Whitespace } else { CleanUp::Strip };
    let draft = CommitRequestDraft {
        kind: CommitKind::MergeContinue,
        parents,
        author: None,
        committer_date: None,
        message: final_message,
        clean_up,
        hooks: HookPolicy {
            pre: Some(HookName::PreCommit),
            prepare: Some(PrepareSource::Merge),
            commit_msg: true,
            post_commit: false,
        },
        allow_empty: true,
        reflog: Vec::new(),
    };
    let written = match commit_index(&repo, environment, draft) {
        Ok(written) => written,
        Err(error) => {
            if message.is_some() {
                write_merge_msg(&repo, &original_message)?;
            }
            return Err(error);
        }
    };
    run_post_merge_hook(&repo, environment)?;
    apply_pending_merge_autostash(&mut repo, environment)?;
    let outcome = MergeOutcome {
        local_changes: None,
        status: MergeStatus::Merged,
        head_oid: written.oid.to_string(),
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    };
    change.complete();
    Ok(outcome)
}

pub fn abort_merge(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<MergeOutcome, Error> {
    let change = OpenChange::begin(MERGE)?;
    let mut repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: INVALID_STATE.to_owned() });
    }
    let pre_abort_head = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| git_err(MERGE, error))?;
    // git records "reset: moving to HEAD" (the literal word) for this abort,
    // unlike cherry-pick/revert abort which log the oid; see NGG-4248.
    crate::tree_switch::reset_to(
        &repo,
        environment,
        crate::tree_switch::ResetKind::Merge,
        pre_abort_head,
        DETACHED_HEAD_EXPRESSION,
        Some(pre_abort_head),
    )?;
    apply_pending_merge_autostash(&mut repo, environment)?;
    crate::operation_state::remove_branch_state(&repo, environment)?;
    remove_structural_merge_record(&repo)?;
    change.complete();
    Ok(MergeOutcome {
        local_changes: None,
        status: MergeStatus::Aborted,
        head_oid: head_oid(&repo)?,
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    })
}

pub fn structurally_resolved_merge_paths(repo_path: &str) -> Result<Vec<String>, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Ok(Vec::new());
    }
    let file = match std::fs::File::open(repo.path().join(STRUCTURAL_MERGE_RECORD)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(process_error(error.to_string())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STRUCTURAL_MERGE_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| process_error(error.to_string()))?;
    if bytes.len() > MAX_STRUCTURAL_MERGE_RECORD_BYTES {
        return Err(process_error("structural merge record is too large".to_owned()));
    }
    let record: StructuralMergeRecord =
        serde_json::from_slice(&bytes).map_err(|error| process_error(error.to_string()))?;
    if record.head_oid != head_oid(&repo)? || record.merge_head_oid != merge_head_oid(&repo)? {
        return Ok(Vec::new());
    }
    let index = repo.index().map_err(|error| git_err(MERGE, error))?;
    Ok(record
        .paths
        .into_iter()
        .filter(|entry| {
            structural_replay::safe_path(&entry.path)
                && index
                    .get_path(std::path::Path::new(&entry.path), 0)
                    .is_some_and(|current| current.id.to_string() == entry.oid)
        })
        .map(|entry| entry.path)
        .collect())
}

pub(crate) fn remove_structural_merge_record(repo: &Repository) -> Result<(), Error> {
    match std::fs::remove_file(repo.path().join(STRUCTURAL_MERGE_RECORD)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(process_error(error.to_string())),
    }
}

fn write_structural_merge_record(
    repo: &Repository,
    head_oid: &str,
    paths: &[String],
) -> Result<(), Error> {
    if paths.is_empty() {
        return remove_structural_merge_record(repo);
    }
    let record_path = repo.path().join(STRUCTURAL_MERGE_RECORD);
    let index = repo.index().map_err(|error| git_err(MERGE, error))?;
    let resolved_paths = paths
        .iter()
        .map(|path| {
            let entry = index
                .get_path(std::path::Path::new(path), 0)
                .ok_or_else(|| process_error(STRUCTURAL_INDEX_ENTRY_MISSING.to_owned()))?;
            Ok(StructuralMergePath { path: path.clone(), oid: entry.id.to_string() })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let record = StructuralMergeRecord {
        head_oid: head_oid.to_owned(),
        merge_head_oid: merge_head_oid(repo)?,
        paths: resolved_paths,
    };
    let bytes = serde_json::to_vec(&record).map_err(|error| process_error(error.to_string()))?;
    if bytes.len() > MAX_STRUCTURAL_MERGE_RECORD_BYTES {
        return Err(process_error("structural merge record is too large".to_owned()));
    }
    crate::atomic_write::publish(&record_path, &bytes, false)
        .map_err(|error| process_error(error.to_string()))
}

fn merge_head_oid(repo: &Repository) -> Result<String, Error> {
    let mut bytes = Vec::with_capacity(MAX_MERGE_HEAD_BYTES);
    std::fs::File::open(repo.path().join("MERGE_HEAD"))
        .map_err(|error| process_error(error.to_string()))?
        .take(MAX_MERGE_HEAD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| process_error(error.to_string()))?;
    if bytes.len() > MAX_MERGE_HEAD_BYTES {
        return Err(Error::OutputLimitExceeded { operation: MERGE, limit: MAX_MERGE_HEAD_BYTES });
    }
    let value = String::from_utf8(bytes).map_err(|error| process_error(error.to_string()))?;
    Ok(value.trim().to_owned())
}

fn write_merge_msg(repo: &Repository, message: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(MERGE_MESSAGE_FILE);
    crate::atomic_write::publish(&path, message, false)
        .map_err(|error| process_error(error.to_string()))
}

fn full_merge_message(
    repo: &Repository,
    revision: &str,
    message: Option<&str>,
) -> Result<Vec<u8>, Error> {
    match message {
        Some(text) => Ok(text.as_bytes().to_vec()),
        None => default_merge_message(repo, revision),
    }
}

fn default_merge_message(repo: &Repository, revision: &str) -> Result<Vec<u8>, Error> {
    let subject = if repo.find_branch(revision, BranchType::Local).is_ok() {
        format!("branch '{revision}'")
    } else if repo.find_reference(&format!("refs/remotes/{revision}")).is_ok() {
        format!("remote-tracking branch '{revision}'")
    } else if repo.find_reference(&format!("refs/tags/{revision}")).is_ok() {
        format!("tag '{revision}'")
    } else {
        format!("commit '{revision}'")
    };
    let mut text = format!("Merge {subject}");
    if let Some(branch) = current_branch_shorthand(repo)?
        && !suppressed_destination(repo, &branch)?
    {
        text.push_str(" into ");
        text.push_str(&branch);
    }
    text.push('\n');
    Ok(text.into_bytes())
}

fn current_branch_shorthand(repo: &Repository) -> Result<Option<String>, Error> {
    match repo.head() {
        Ok(head) if head.is_branch() => head
            .shorthand()
            .map(|name| Some(name.to_owned()))
            .map_err(|error| git_err(HEAD_SHORTHAND_OPERATION, error)),
        Ok(_) => Ok(None),
        Err(error) if error.code() == ErrorCode::UnbornBranch => Ok(None),
        Err(error) => Err(git_err(HEAD_SHORTHAND_OPERATION, error)),
    }
}

fn suppressed_destination(repo: &Repository, branch: &str) -> Result<bool, Error> {
    let config = repo.config().map_err(|error| git_err(MERGE, error))?;
    let mut entries = match config.multivar(SUPPRESS_DEST_KEY, None) {
        Ok(entries) => entries,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(DEFAULT_SUPPRESSED_BRANCHES.contains(&branch));
        }
        Err(error) => return Err(git_err(MERGE, error)),
    };
    let mut configured = false;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(MERGE, error))?;
        if !entry.has_value() {
            continue;
        }
        let pattern = entry.value().map_err(|error| git_err(MERGE, error))?;
        configured = true;
        if glob_matches(pattern, branch) {
            return Ok(true);
        }
    }
    if configured { Ok(false) } else { Ok(DEFAULT_SUPPRESSED_BRANCHES.contains(&branch)) }
}

fn glob_matches(pattern: &str, branch: &str) -> bool {
    let options = glob::MatchOptions {
        case_sensitive: true,
        require_literal_separator: false,
        require_literal_leading_dot: false,
    };
    match glob::Pattern::new(pattern) {
        Ok(compiled) => compiled.matches_with(branch, options),
        // An unparsable merge.suppressdest glob is treated as a literal
        // branch name, matching git's config leniency; see NGG-4248.
        Err(_) => pattern == branch,
    }
}

fn up_to_date_outcome(head: Oid) -> MergeOutcome {
    MergeOutcome {
        local_changes: None,
        status: MergeStatus::UpToDate,
        head_oid: head.to_string(),
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    }
}

pub(crate) fn head_oid(repo: &Repository) -> Result<String, Error> {
    let head = repo.head().map_err(|error| git_err(MERGE, error))?;
    let commit = head.peel_to_commit().map_err(|error| git_err(MERGE, error))?;
    Ok(commit.id().to_string())
}

pub(crate) fn process_error(detail: String) -> Error {
    Error::Git { operation: MERGE, detail }
}
