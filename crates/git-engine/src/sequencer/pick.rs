use git2::{Commit, Oid, Repository, Tree};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::atomic_write;
use crate::commit_message::conflict_comment;
use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, RawIdentity, commit_index,
};
use crate::operation_state::{WorktreeRef, remove_worktree_ref, write_worktree_ref};
use crate::repository::git_err;
use crate::tree_merge::{MergeBase, MergeRequest, MergeSide, TreeMerge, apply_merge, merge_trees};

use super::messages;
use super::{StepAction, StepOptions, StepResult, step_worktree_ref};

const OPERATION: &str = "sequencer_pick";
const COMMENT_CHAR: &str = "#";
const MERGE_MSG_FILE: &str = "MERGE_MSG";
const PICK_REQUIRES_SINGLE_PARENT: &str = "cherry-pick requires a non-merge commit";
const REVERT_MAINLINE_REQUIRED: &str = "revert of a merge commit requires a mainline parent";
const REVERT_MAINLINE_INVALID: &str = "mainline parent index is out of range";

struct StepTrees<'repo> {
    ours: Tree<'repo>,
    theirs: Tree<'repo>,
    base: Tree<'repo>,
    theirs_label: String,
    base_label: String,
}

pub(crate) fn run_step(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    oid: Oid,
    options: StepOptions<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<StepResult, Error> {
    checkpoint()?;
    let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
    let head_commit = current_head_commit(repo)?;
    let trees = step_trees(repo, &head_commit, &commit, &options.action)?;
    let worktree_ref = step_worktree_ref(&options.action);
    write_worktree_ref(repo, policy, worktree_ref, oid)?;
    if trees.ours.id() == trees.theirs.id() {
        remove_worktree_ref(repo, policy, worktree_ref)?;
        return Ok(StepResult::Empty { oid });
    }
    let merged = if options.allow_fast_forward && trees.ours.id() == trees.base.id() {
        TreeMerge { tree: trees.theirs.id(), conflicts: Vec::new(), messages: Vec::new() }
    } else {
        let request = MergeRequest {
            base: MergeBase::Tree { tree: trees.base.id(), label: trees.base_label.clone() },
            ours: MergeSide { tree: trees.ours.id(), label: "HEAD".to_owned() },
            theirs: MergeSide { tree: trees.theirs.id(), label: trees.theirs_label.clone() },
        };
        merge_trees(repo, policy, &request, checkpoint)?
    };
    apply_merge(
        repo,
        policy,
        head_commit.id(),
        &merged,
        crate::worktree_update::IgnoredFiles::Overwrite,
    )?;
    if !merged.conflicts.is_empty() {
        let paths: Vec<Vec<u8>> =
            merged.conflicts.iter().map(|conflict| conflict.path.clone()).collect();
        let mut message = step_message(&commit, &options.action)?;
        message.extend(conflict_comment(&paths, COMMENT_CHAR));
        write_merge_message(repo, &message)?;
        return Ok(StepResult::Conflict { oid, paths });
    }
    if merged.tree == head_commit.tree_id() {
        if options.drop_empty {
            remove_worktree_ref(repo, policy, worktree_ref)?;
        }
        return Ok(StepResult::Empty { oid });
    }
    if !options.commit {
        let message = step_message(&commit, &options.action)?;
        write_merge_message(repo, &message)?;
        return Ok(StepResult::Skipped);
    }
    let draft = step_commit_draft(&commit, &head_commit, &options)?;
    let written = commit_index(repo, policy, draft)?;
    Ok(StepResult::Committed(written.oid))
}

fn current_head_commit(repo: &Repository) -> Result<Commit<'_>, Error> {
    repo.head().and_then(|head| head.peel_to_commit()).map_err(|error| git_err(OPERATION, error))
}

fn step_trees<'repo>(
    repo: &'repo Repository,
    head_commit: &Commit<'repo>,
    commit: &Commit<'repo>,
    action: &StepAction,
) -> Result<StepTrees<'repo>, Error> {
    let _ = repo;
    let ours = head_commit.tree().map_err(|error| git_err(OPERATION, error))?;
    match action {
        StepAction::Pick => {
            if commit.parent_count() != 1 {
                return Err(Error::Validation { reason: PICK_REQUIRES_SINGLE_PARENT.to_owned() });
            }
            let parent = commit.parent(0).map_err(|error| git_err(OPERATION, error))?;
            Ok(StepTrees {
                ours,
                theirs: commit.tree().map_err(|error| git_err(OPERATION, error))?,
                base: parent.tree().map_err(|error| git_err(OPERATION, error))?,
                theirs_label: messages::pick_theirs_label(commit),
                base_label: messages::pick_base_label(&parent),
            })
        }
        StepAction::Revert { mainline } => {
            let parent = revert_mainline_parent(commit, *mainline)?;
            Ok(StepTrees {
                ours,
                theirs: parent.tree().map_err(|error| git_err(OPERATION, error))?,
                base: commit.tree().map_err(|error| git_err(OPERATION, error))?,
                theirs_label: messages::revert_theirs_label(&parent),
                base_label: messages::revert_base_label(commit),
            })
        }
    }
}

fn revert_mainline_parent<'repo>(
    commit: &Commit<'repo>,
    mainline: u32,
) -> Result<Commit<'repo>, Error> {
    let parent_count = commit.parent_count();
    if mainline == 0 {
        if parent_count != 1 {
            return Err(Error::Validation { reason: REVERT_MAINLINE_REQUIRED.to_owned() });
        }
        return commit.parent(0).map_err(|error| git_err(OPERATION, error));
    }
    let index = usize::try_from(mainline - 1)
        .map_err(|_| Error::Validation { reason: REVERT_MAINLINE_INVALID.to_owned() })?;
    if index >= parent_count {
        return Err(Error::Validation { reason: REVERT_MAINLINE_INVALID.to_owned() });
    }
    commit.parent(index).map_err(|error| git_err(OPERATION, error))
}

fn step_message(commit: &Commit<'_>, action: &StepAction) -> Result<Vec<u8>, Error> {
    match action {
        StepAction::Pick => Ok(commit.message_bytes().to_vec()),
        StepAction::Revert { mainline } => {
            let parent = if commit.parent_count() > 1 {
                Some(revert_mainline_parent(commit, *mainline)?)
            } else {
                None
            };
            Ok(messages::revert_message(commit, parent.as_ref()))
        }
    }
}

fn step_commit_draft<'a>(
    commit: &Commit<'_>,
    head_commit: &Commit<'_>,
    options: &StepOptions<'a>,
) -> Result<CommitRequestDraft<'a>, Error> {
    let message = step_message(commit, &options.action)?;
    let (kind, author) = match options.action {
        StepAction::Pick => (CommitKind::Pick, Some(RawIdentity::from_signature(&commit.author()))),
        StepAction::Revert { .. } => (CommitKind::Revert, None),
    };
    Ok(CommitRequestDraft {
        kind,
        parents: vec![head_commit.id()],
        author,
        committer_date: None,
        message,
        clean_up: CleanUp::Whitespace,
        hooks: HookPolicy {
            pre: None,
            prepare: Some(PrepareSource::Message),
            commit_msg: false,
            post_commit: true,
        },
        allow_empty: false,
        reflog: options.reflog.to_owned(),
    })
}

fn write_merge_message(repo: &Repository, message: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(MERGE_MSG_FILE);
    atomic_write::publish(&path, message, false).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })
}
