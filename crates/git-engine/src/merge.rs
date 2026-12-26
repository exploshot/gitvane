use git2::{BranchType, ErrorCode, Oid, Repository, RepositoryState};
use shared_errors::Error;
use shared_types::{DiscardCaptureOutcome, SwitchReturnOutcome, SwitchReturnStatus};
pub use shared_types::{MergeCleanup, MergeOutcome, MergeStatus};
use std::io::Read;

use crate::StructuralPolicy;
use crate::autostash::{self, AutostashEnd, AutostashFile};
use crate::commit_message::conflict_comment;
use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, commit_index,
};
use crate::git_environment::{GIT_REFLOG_ACTION_ENV, GitEnvironmentPolicy};
use crate::open_change::OpenChange;
use crate::operation_state::MergeState;
use crate::programs::hooks::{HookCall, HookEnvironment, HookName, HookOutcome, run_hook};
use crate::repository::{git_err, open_repository};
use crate::sequence_state::repository_operation_in_progress;
use crate::structural_replay;
use crate::switch::{self, IntegrationChangesMode};
use crate::tree_merge::{MergeBase, MergeRequest, MergeSide, TreeMerge, merge_trees};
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
const DETACHED_HEAD_NO_TARGET: &str = "detached HEAD has no direct target";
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
pub(crate) const PULL: &str = "pull";
const AUTOSTASH_CONFLICT: &str =
    "the saved changes did not apply cleanly; they are also kept in the stash";
const COMMIT_CLEANUP_KEY: &str = "commit.cleanup";
const INVALID_CLEANUP_MODE: &str = "commit.cleanup names an unsupported mode";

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
    let _environment = hook_reflog_action(format!("{MERGE} {revision}"));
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
    // git re-applies the autostash on any failure once it has created one:
    // a refusal here must not leave MERGE_AUTOSTASH behind for the next
    // merge to trip over. See NGG-4248 (review B new M1).
    if let Err(error) =
        switch::check_integration_changes(&repo, target, IntegrationChangesMode::Merge { no_ff })
    {
        apply_pending_merge_autostash(&mut repo, environment)?;
        return Err(error);
    }
    let attempt = if fast_forwardable && !no_ff {
        let head_ref = repo.head().map_err(|error| git_err(MERGE, error))?;
        fast_forward_to(&repo, environment, &head_ref, before, target, revision, message)
    } else {
        true_merge(&repo, environment, policy, (before, target), revision, message, no_ff)
    };
    let mut outcome = match attempt {
        Ok(outcome) => outcome,
        Err(error) => {
            if repo.state() != RepositoryState::Merge {
                apply_pending_merge_autostash(&mut repo, environment)?;
            }
            return Err(error);
        }
    };
    if matches!(outcome.status, MergeStatus::Merged) {
        outcome.local_changes = apply_pending_merge_autostash(&mut repo, environment)?;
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

pub(crate) fn apply_pending_merge_autostash(
    repo: &mut Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Option<SwitchReturnOutcome>, Error> {
    match autostash::apply_autostash(repo, environment, AutostashFile::Merge)? {
        AutostashEnd::None | AutostashEnd::Applied => Ok(None),
        AutostashEnd::KeptInStash(stash) => Ok(Some(SwitchReturnOutcome {
            stash_oid: stash.to_string(),
            status: SwitchReturnStatus::Kept,
            detail: Some(AUTOSTASH_CONFLICT.to_owned()),
        })),
    }
}

pub(crate) fn hook_reflog_action(action: String) -> HookEnvironment {
    let unset = std::env::var_os(GIT_REFLOG_ACTION_ENV).is_none();
    HookEnvironment::add(unset.then(|| (GIT_REFLOG_ACTION_ENV, action.into())))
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
    // git overwrites an ignored file by default even on a fast-forward
    // checkout; see NGG-4248 (review B new H1 #1), proof in
    // exp-fixB2/ff_ignored.
    crate::tree_switch::switch_tree(
        repo,
        environment,
        Some(before),
        target,
        IgnoredFiles::Overwrite,
    )?;
    let ref_name = head_ref.name().map_err(|error| git_err(MERGE, error))?;
    let mut reflog = format!("merge {revision}: Fast-forward");
    if message.is_some() {
        reflog.push_str(" (no commit created; -m option ignored)");
    }
    // A plain lock+set_target never compared the old value, so a concurrent
    // mover's commit could be silently overwritten; see NGG-4248.
    crate::ref_transaction::update(repo, environment, ref_name, Some(target), before, reflog)?;
    run_post_merge_hook(repo, environment)?;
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
    let _environment = hook_reflog_action(PULL.to_owned());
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
        IgnoredFiles::Overwrite,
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
    run_post_merge_hook(&repo, environment)?;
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
        ours: MergeSide { tree: before_commit.tree_id(), label: "HEAD".into() },
        theirs: MergeSide { tree: target_commit.tree_id(), label: revision.into() },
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
            merged = tree_merge_from_index(repo, &index, merged)?;
            structurally_resolved_paths = resolved;
        }
    }
    let still_conflicted = had_conflicts && !merged.conflicts.is_empty();
    let merge_tag_oid = resolve_merge_tag(repo, revision)?;
    let merge_tag = merge_tag_oid.map(|tag_oid| read_tag_bytes(repo, tag_oid)).transpose()?;
    let full_message = full_merge_message(repo, revision, message, merge_tag.as_deref())?;
    // A late worktree-update refusal must leave no MERGE_HEAD behind; the
    // switch runs before merge state is written. NGG-4248 (review B/D H2).
    crate::tree_merge::apply_merge_worktree(
        repo,
        environment,
        before,
        &merged,
        IgnoredFiles::Overwrite,
    )?;
    // MERGE_HEAD keeps the tag's own oid for a tag merge, not its peeled
    // commit; `merge --continue` re-derives mergetag from it. NGG-4248.
    MergeState {
        heads: vec![match merge_tag_oid {
            Some(tag) => tag,
            None => target,
        }],
        mode: no_ff.then_some(NO_FF_MODE),
        message: full_message.clone(),
    }
    .write(repo)?;
    if still_conflicted {
        let paths = merged.staged_conflict_paths();
        let mut with_comment = full_message.clone();
        with_comment.extend(conflict_comment(&paths, COMMENT_CHAR));
        with_comment.extend(merge_continue_advice(repo, COMMENT_CHAR)?);
        write_merge_msg(repo, &with_comment)?;
    }
    crate::tree_merge::reuse_recorded_resolutions(repo, environment, &merged)?;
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
        committer: None,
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
        allow_empty_message: false,
        reflog: format!("merge {revision}: {MERGE_STRATEGY_REFLOG}").into_bytes(),
        extra_headers: match merge_tag.as_deref() {
            Some(raw) if tag_is_signed(raw) => {
                vec![(MERGETAG_HEADER.to_owned(), indent_continuation_lines(raw))]
            }
            _ => Vec::new(),
        },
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

pub(crate) fn run_post_merge_hook(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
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
    crate::tree_merge::stage_conflicts(&mut index, &merged.conflicts)?;
    Ok(index)
}

pub(crate) fn tree_merge_from_index(
    repo: &Repository,
    index: &git2::Index,
    unresolved: TreeMerge,
) -> Result<TreeMerge, Error> {
    let mut clean =
        git2::Index::new_ext(repo.object_format()).map_err(|error| git_err(MERGE, error))?;
    for entry in index.iter() {
        if entry.flags & INDEX_STAGE_MASK == 0 {
            clean.add(&entry).map_err(|error| git_err(MERGE, error))?;
        }
    }
    let tree = clean.write_tree_to(repo).map_err(|error| git_err(MERGE, error))?;
    let TreeMerge { conflicts, messages, .. } = unresolved;
    let mut conflicts: Vec<_> =
        conflicts.into_iter().filter(|conflict| !conflict.is_staged()).collect();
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
    let repo = crate::caller_config::open(repo_path, environment)?;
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
    let mut mergetag_headers = Vec::new();
    for &state_head in &state.heads {
        parents.push(peeled_merge_parent(&repo, state_head)?);
        if let Some(header) = mergetag_header(&repo, state_head)? {
            mergetag_headers.push(header);
        }
    }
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
    // `merge --continue` without -m follows commit.cleanup (default strip);
    // an explicit message uses --cleanup=whitespace. NGG-4248 (review B M6).
    let clean_up = continue_commit_cleanup(&repo, message.is_none())?;
    let draft = CommitRequestDraft {
        kind: CommitKind::MergeContinue,
        parents,
        author: None,
        committer: None,
        committer_date: None,
        message: final_message,
        clean_up,
        hooks: HookPolicy {
            pre: Some(HookName::PreCommit),
            prepare: Some(PrepareSource::Merge),
            commit_msg: true,
            post_commit: true,
        },
        allow_empty: true,
        allow_empty_message: false,
        reflog: Vec::new(),
        extra_headers: mergetag_headers,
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
    let outcome = MergeOutcome {
        local_changes: written.local_changes,
        status: MergeStatus::Merged,
        head_oid: written.oid.to_string(),
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    };
    change.complete();
    Ok(outcome)
}

fn continue_commit_cleanup(repo: &Repository, edited: bool) -> Result<CleanUp, Error> {
    let config = repo.config().map_err(|error| git_err(MERGE, error))?;
    let configured = match config.get_string(COMMIT_CLEANUP_KEY) {
        Ok(value) => Some(value),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(MERGE, error)),
    };
    Ok(match configured.as_deref() {
        None | Some("default") => {
            if edited {
                CleanUp::Strip
            } else {
                CleanUp::Whitespace
            }
        }
        Some("strip") => CleanUp::Strip,
        Some("whitespace") => CleanUp::Whitespace,
        Some("verbatim") => CleanUp::Verbatim,
        // scissors cuts the message at a scissors line that an unattended
        // continue never writes; keep the text instead of silently
        // dropping it. See NGG-4248.
        Some("scissors") => CleanUp::Whitespace,
        Some(_) => return Err(Error::Validation { reason: INVALID_CLEANUP_MODE.to_owned() }),
    })
}

pub fn abort_merge(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<MergeOutcome, Error> {
    let change = OpenChange::begin(MERGE)?;
    // Every entry point opens through caller_config::open (test isolation,
    // GIT_CONFIG_GLOBAL); abort must match. NGG-4248 (review B L4).
    let mut repo = crate::caller_config::open(repo_path, environment)?;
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
    // NGG-4248 review C L1: clear the merge markers before popping the
    // autostash (which removes MERGE_AUTOSTASH itself either way), so a
    // crash in between leaves "not merging", never a stale MERGE_HEAD.
    crate::operation_state::clear_branch_state(&repo, environment, true)?;
    remove_structural_merge_record(&repo)?;
    let local_changes = apply_pending_merge_autostash(&mut repo, environment)?;
    change.complete();
    Ok(MergeOutcome {
        local_changes,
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
    merge_tag: Option<&[u8]>,
) -> Result<Vec<u8>, Error> {
    match message {
        Some(text) => Ok(text.as_bytes().to_vec()),
        None => {
            let mut text = default_merge_message(repo, revision)?;
            if let Some(raw) = merge_tag {
                append_tag_body(raw, &mut text);
            }
            Ok(text)
        }
    }
}

// A tag merge is recognized only when `revision` resolves directly to a
// tag object, not through a peeled commit. NGG-4248 (review B M5).
fn resolve_merge_tag(repo: &Repository, revision: &str) -> Result<Option<Oid>, Error> {
    let object = repo.revparse_single(revision).map_err(|error| git_err(MERGE, error))?;
    Ok(object.as_tag().map(|tag| tag.id()))
}

fn read_tag_bytes(repo: &Repository, tag_oid: Oid) -> Result<Vec<u8>, Error> {
    let odb = repo.odb().map_err(|error| git_err(MERGE, error))?;
    let object = odb.read(tag_oid).map_err(|error| git_err(MERGE, error))?;
    Ok(object.data().to_vec())
}

// A MERGE_HEAD entry left by true_merge is the tag's own oid when the
// original merge was of an annotated tag; `merge --continue` must still
// parent the commit off the tag's peeled commit. See NGG-4248.
pub(crate) fn peeled_merge_parent(repo: &Repository, head: Oid) -> Result<Oid, Error> {
    match repo.find_object(head, None).and_then(|object| object.peel_to_commit()) {
        Ok(commit) => Ok(commit.id()),
        Err(error) => Err(crate::promisor::object_lookup_error(repo, head, MERGE, error)?),
    }
}

// Re-derives the mergetag header on `merge --continue` from the same
// MERGE_HEAD entry, for a signed tag only, matching true_merge's own rule.
// See NGG-4248 (review B new follow-up), proof in exp-fixB3/repo2.
pub(crate) fn mergetag_header(
    repo: &Repository,
    head: Oid,
) -> Result<Option<(String, Vec<u8>)>, Error> {
    match repo.find_tag(head) {
        Ok(_) => {
            let raw = read_tag_bytes(repo, head)?;
            if tag_is_signed(&raw) {
                Ok(Some((MERGETAG_HEADER.to_owned(), indent_continuation_lines(&raw))))
            } else {
                Ok(None)
            }
        }
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(MERGE, error)),
    }
}

const MERGETAG_HEADER: &str = "mergetag";
const PGP_SIGNATURE_MARKER: &[u8] = b"-----BEGIN PGP SIGNATURE-----";
const SSH_SIGNATURE_MARKER: &[u8] = b"-----BEGIN SSH SIGNATURE-----";

// A mergetag header is added only for a *signed* tag, whether or not the
// signature can be verified. NGG-4248 (review B M5).
fn tag_is_signed(raw: &[u8]) -> bool {
    contains_subsequence(raw, PGP_SIGNATURE_MARKER)
        || contains_subsequence(raw, SSH_SIGNATURE_MARKER)
}

fn contains_subsequence(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

// Raw tag bytes verbatim, continuation lines indented by one space;
// rebuilding from the tag's fields would not reproduce the signed bytes.
fn indent_continuation_lines(bytes: &[u8]) -> Vec<u8> {
    let trimmed = match bytes.strip_suffix(b"\n") {
        Some(value) => value,
        None => bytes,
    };
    let mut lines = trimmed.split(|&byte| byte == b'\n');
    let mut result = Vec::with_capacity(trimmed.len() + trimmed.len() / 16 + 1);
    if let Some(first) = lines.next() {
        result.extend_from_slice(first);
    }
    for line in lines {
        result.push(b'\n');
        result.push(b' ');
        result.extend_from_slice(line);
    }
    result
}

// git embeds the tag's own stored text (for a signed tag, including its
// trailing signature armor) after "Merge tag '<name>'"; see exp-fixB2/mtag2.
fn append_tag_body(raw: &[u8], text: &mut Vec<u8>) {
    let body = tag_message_section(raw);
    if body.is_empty() {
        return;
    }
    text.push(b'\n');
    text.extend_from_slice(body);
    if !text.ends_with(b"\n") {
        text.push(b'\n');
    }
}

fn tag_message_section(raw: &[u8]) -> &[u8] {
    match raw.windows(2).position(|window| window == b"\n\n") {
        Some(index) => &raw[index + 2..],
        None => &[],
    }
}

const FULL_REF_SUBJECT_PREFIXES: [(&str, &str); 3] =
    [("refs/heads/", "branch"), ("refs/remotes/", "remote-tracking branch"), ("refs/tags/", "tag")];

fn default_merge_message(repo: &Repository, revision: &str) -> Result<Vec<u8>, Error> {
    let subject = merge_subject(repo, revision);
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

fn full_ref_subject(repo: &Repository, revision: &str) -> Option<String> {
    FULL_REF_SUBJECT_PREFIXES.into_iter().find_map(|(prefix, label)| {
        (revision.starts_with(prefix) && repo.find_reference(revision).is_ok())
            .then(|| format!("{label} '{revision}'"))
    })
}

// Fallback for a full ref (`refs/heads/<name>`); find_branch/find_reference
// expect the short form. NGG-4248 (review B M6).
fn exact_ref_kind_subject(repo: &Repository, revision: &str) -> Option<String> {
    if repo.find_branch(revision, BranchType::Local).is_ok() {
        return Some(format!("branch '{revision}'"));
    }
    if repo.find_reference(&format!("refs/remotes/{revision}")).is_ok() {
        return Some(format!("remote-tracking branch '{revision}'"));
    }
    if repo.find_reference(&format!("refs/tags/{revision}")).is_ok() {
        return Some(format!("tag '{revision}'"));
    }
    None
}

fn merge_subject(repo: &Repository, revision: &str) -> String {
    let named = full_ref_subject(repo, revision)
        .or_else(|| exact_ref_kind_subject(repo, revision))
        .or_else(|| early_part_branch_subject(repo, revision));
    match named {
        Some(subject) => subject,
        None => format!("commit '{revision}'"),
    }
}

// A `<branch>~<n>`/`<branch>^<n>` revision names the branch, "(early
// part)" unless offset zero; tags, remote refs, double suffixes and
// reflog syntax fall back to the literal text. NGG-4248 (review B M6).
fn early_part_branch_subject(repo: &Repository, revision: &str) -> Option<String> {
    let (name, nonzero_offset) = split_ancestor_suffix(revision)?;
    repo.find_branch(name, BranchType::Local).ok()?;
    Some(if nonzero_offset {
        format!("branch '{name}' (early part)")
    } else {
        format!("branch '{name}'")
    })
}

fn split_ancestor_suffix(revision: &str) -> Option<(&str, bool)> {
    let index = revision.rfind(['~', '^'])?;
    let name = &revision[..index];
    let suffix = &revision[index + 1..];
    if name.is_empty() {
        return None;
    }
    let digits_only = !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit());
    let nonzero = match revision.as_bytes()[index] {
        b'~' if digits_only => suffix != "0",
        b'^' if suffix.is_empty() => true,
        b'^' if digits_only => suffix != "0",
        _ => return None,
    };
    Some((name, nonzero))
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

// MERGE_MSG advice git writes before an interactive commit of a
// still-conflicted merge; `strip` cleanup removes every comment
// line here regardless of wording. See NGG-4248.
fn merge_continue_advice(repo: &Repository, comment: &str) -> Result<Vec<u8>, Error> {
    let mut text = format!(
        "{comment}\n\
{comment} It looks like you may be committing a merge.\n\
{comment} If this is not correct, please run\n\
{comment}\tgit update-ref -d MERGE_HEAD\n\
{comment} and try again.\n\
\n\
{comment} Please enter the commit message for your changes. Lines starting\n\
{comment} with '{comment}' will be kept; you may remove them yourself if you want to.\n\
{comment} An empty message aborts the commit.\n\
{comment}\n"
    );
    text.push_str(&branch_state_comment(repo, comment)?);
    text.push_str(&format!(
        "{comment} All conflicts fixed but you are still merging.\n{comment}\n"
    ));
    Ok(text.into_bytes())
}

fn branch_state_comment(repo: &Repository, comment: &str) -> Result<String, Error> {
    if let Some(branch) = current_branch_shorthand(repo)? {
        return Ok(format!("{comment} On branch {branch}\n"));
    }
    let head = repo.head().map_err(|error| git_err(HEAD_SHORTHAND_OPERATION, error))?;
    let target = head
        .target()
        .ok_or_else(|| Error::Validation { reason: DETACHED_HEAD_NO_TARGET.to_owned() })?;
    let object =
        repo.find_object(target, None).map_err(|error| git_err(HEAD_SHORTHAND_OPERATION, error))?;
    let short = object.short_id().map_err(|error| git_err(HEAD_SHORTHAND_OPERATION, error))?;
    let short = short.as_str().map_err(|error| git_err(HEAD_SHORTHAND_OPERATION, error))?;
    Ok(format!("{comment} HEAD detached at {short}\n"))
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
