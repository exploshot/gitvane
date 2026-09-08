use git2::{Commit, ErrorCode, Oid, Repository, RepositoryState, Sort, StatusOptions};
use shared_errors::Error;
use shared_types::{
    CommitMoveDirection, ConsequenceBlocker, DestructiveOperation, HistoryEdit,
    OperationConsequence, RebaseAction, RebaseExecution, RebasePlan,
};

use crate::{
    commit_graph::commit_node,
    rebase::{build_rebase_plan, execute_rebase_plan},
    repository::{git_err, open_repository},
    validation::validated_oid,
};

const HISTORY_EDIT: &str = "apply_history_edit";
const DROP_PREVIEW: &str = "preview_drop_commit";
const FIRST_PARENT: usize = 0;
const NO_PARENTS: usize = 0;
const NEIGHBOUR_OFFSET: usize = 1;
const MAX_REPLAYABLE_PARENTS: usize = 1;
const NO_COMMITS_VISITED: usize = 0;
const MAX_HISTORY_EDIT_RANGE_NODES: usize = 5_000;
const DETACHED_HEAD_DETAIL: &str = "history edits require an attached HEAD branch";
const UNREACHABLE_DETAIL: &str = "the commit is not reachable from the current branch tip";
const ROOT_COMMIT_DETAIL: &str = "the root commit has no parent to replay onto";
const OLDEST_COMMIT_DETAIL: &str = "the commit is already the oldest on the branch";
const ROOT_NEIGHBOUR_DETAIL: &str =
    "moving past the root commit would rewrite it, which the sequencer cannot replay";
const NEWEST_COMMIT_DETAIL: &str = "the commit is already the newest on the branch";
const MISSING_STEP_DETAIL: &str = "the derived rebase plan does not contain the commit";
const EMPTY_MESSAGE_DETAIL: &str = "a reword requires a non-empty replacement message";

pub fn apply_history_edit(repo_path: &str, edit: &HistoryEdit) -> Result<RebaseExecution, Error> {
    let repository = open_repository(repo_path)?;
    let target = validated_oid(edit_commit_oid(edit))?;
    let head = attached_head_commit(&repository, HISTORY_EDIT)?
        .ok_or_else(|| refused(target, DETACHED_HEAD_DETAIL))?;
    require_rewritable(&repository, head, target)?;
    let base = rewrite_base(&repository, edit, target)?;
    let plan = build_rebase_plan(repo_path, &base.to_string(), &head.to_string())?;
    execute_rebase_plan(repo_path, edited_plan(plan, edit, target)?)
}

pub fn preview_drop_commit(
    repo_path: &str,
    commit_oid: &str,
) -> Result<OperationConsequence, Error> {
    let repository = open_repository(repo_path)?;
    let target = validated_oid(commit_oid)?;
    let commit = find_commit(&repository, target, DROP_PREVIEW)?;
    let mut blockers = Vec::new();
    let mut truncated = false;
    match rewritable_base_for_preview(&repository, &commit, target)? {
        None => blockers.push(ConsequenceBlocker::CommitOutsideRewritableRange {
            commit_oid: target.to_string(),
        }),
        Some((base, head)) => {
            let (merges, complete) = merge_commits_in_range(&repository, base, head)?;
            truncated = !complete;
            for merge in merges {
                blockers.push(ConsequenceBlocker::MergeCommitUnsupported { commit_oid: merge });
            }
        }
    }
    if dirty_source(&repository)? {
        blockers.push(ConsequenceBlocker::DirtyWorktree);
    }
    Ok(OperationConsequence {
        operation: DestructiveOperation::DropCommit { commit_oid: target.to_string() },
        discarded_commits: vec![commit_node(&repository, target)?],
        deleted_refs: Vec::new(),
        discarded_paths: Vec::new(),
        removed_worktree_paths: Vec::new(),
        truncated,
        blockers,
    })
}

fn rewritable_base_for_preview(
    repository: &Repository,
    commit: &Commit<'_>,
    target: Oid,
) -> Result<Option<(Oid, Oid)>, Error> {
    let Some(head) = attached_head_commit(repository, DROP_PREVIEW)? else {
        return Ok(None);
    };
    if !reachable_from_head(repository, head, target, DROP_PREVIEW)?
        || commit.parent_count() == NO_PARENTS
    {
        return Ok(None);
    }
    Ok(Some((parent_oid(commit, DROP_PREVIEW)?, head)))
}

fn merge_commits_in_range(
    repository: &Repository,
    base: Oid,
    head: Oid,
) -> Result<(Vec<String>, bool), Error> {
    let mut walk = repository.revwalk().map_err(|err| git_err(DROP_PREVIEW, err))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|err| git_err(DROP_PREVIEW, err))?;
    walk.push(head).map_err(|err| git_err(DROP_PREVIEW, err))?;
    walk.hide(base).map_err(|err| git_err(DROP_PREVIEW, err))?;
    let mut merges = Vec::new();
    let mut visited = NO_COMMITS_VISITED;
    for oid in walk {
        if visited >= MAX_HISTORY_EDIT_RANGE_NODES {
            return Ok((merges, false));
        }
        visited += NEIGHBOUR_OFFSET;
        let oid = oid.map_err(|err| git_err(DROP_PREVIEW, err))?;
        let commit = find_commit(repository, oid, DROP_PREVIEW)?;
        if commit.parent_count() > MAX_REPLAYABLE_PARENTS {
            merges.push(oid.to_string());
        }
    }
    Ok((merges, true))
}

fn dirty_source(repository: &Repository) -> Result<bool, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true).include_ignored(true);
    let statuses =
        repository.statuses(Some(&mut options)).map_err(|err| git_err(DROP_PREVIEW, err))?;
    Ok(!statuses.is_empty() || repository.state() != RepositoryState::Clean)
}

fn edit_commit_oid(edit: &HistoryEdit) -> &str {
    match edit {
        HistoryEdit::Reword { commit_oid, .. }
        | HistoryEdit::Drop { commit_oid }
        | HistoryEdit::Move { commit_oid, .. } => commit_oid,
    }
}

fn attached_head_commit(
    repository: &Repository,
    operation: &'static str,
) -> Result<Option<Oid>, Error> {
    let head = match repository.head() {
        Ok(head) => head,
        Err(err) if matches!(err.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {
            return Ok(None);
        }
        Err(err) => return Err(git_err(operation, err)),
    };
    if !head.is_branch() {
        return Ok(None);
    }
    let commit = head.peel_to_commit().map_err(|err| git_err(operation, err))?;
    Ok(Some(commit.id()))
}

fn require_rewritable(repository: &Repository, head: Oid, target: Oid) -> Result<(), Error> {
    find_commit(repository, target, HISTORY_EDIT)?;
    if reachable_from_head(repository, head, target, HISTORY_EDIT)? {
        return Ok(());
    }
    Err(refused(target, UNREACHABLE_DETAIL))
}

fn reachable_from_head(
    repository: &Repository,
    head: Oid,
    target: Oid,
    operation: &'static str,
) -> Result<bool, Error> {
    if head == target {
        return Ok(true);
    }
    repository.graph_descendant_of(head, target).map_err(|err| git_err(operation, err))
}

fn rewrite_base(repository: &Repository, edit: &HistoryEdit, target: Oid) -> Result<Oid, Error> {
    let commit = find_commit(repository, target, HISTORY_EDIT)?;
    match edit {
        HistoryEdit::Move { direction: CommitMoveDirection::Older, .. } => {
            let older = first_parent(&commit, target, OLDEST_COMMIT_DETAIL)?;
            let older = find_commit(repository, older, HISTORY_EDIT)?;
            first_parent(&older, target, ROOT_NEIGHBOUR_DETAIL)
        }
        HistoryEdit::Reword { .. } | HistoryEdit::Drop { .. } | HistoryEdit::Move { .. } => {
            first_parent(&commit, target, ROOT_COMMIT_DETAIL)
        }
    }
}

fn edited_plan(mut plan: RebasePlan, edit: &HistoryEdit, target: Oid) -> Result<RebasePlan, Error> {
    let oid = target.to_string();
    let index = plan
        .steps
        .iter()
        .position(|step| step.commit_oid == oid)
        .ok_or_else(|| refused(target, MISSING_STEP_DETAIL))?;
    match edit {
        HistoryEdit::Reword { message, .. } => {
            if message.trim().is_empty() {
                return Err(refused(target, EMPTY_MESSAGE_DETAIL));
            }
            let step =
                plan.steps.get_mut(index).ok_or_else(|| refused(target, MISSING_STEP_DETAIL))?;
            step.action = RebaseAction::Reword;
            step.message = Some(message.clone());
        }
        HistoryEdit::Drop { .. } => {
            let step =
                plan.steps.get_mut(index).ok_or_else(|| refused(target, MISSING_STEP_DETAIL))?;
            step.action = RebaseAction::Drop;
        }
        HistoryEdit::Move { direction, .. } => {
            let neighbour = neighbour_index(index, *direction, plan.steps.len(), target)?;
            plan.steps.swap(index, neighbour);
        }
    }
    Ok(plan)
}

fn neighbour_index(
    index: usize,
    direction: CommitMoveDirection,
    length: usize,
    target: Oid,
) -> Result<usize, Error> {
    let neighbour = match direction {
        CommitMoveDirection::Older => index
            .checked_sub(NEIGHBOUR_OFFSET)
            .ok_or_else(|| refused(target, OLDEST_COMMIT_DETAIL))?,
        CommitMoveDirection::Newer => index
            .checked_add(NEIGHBOUR_OFFSET)
            .ok_or_else(|| refused(target, NEWEST_COMMIT_DETAIL))?,
    };
    if neighbour >= length {
        return Err(refused(target, NEWEST_COMMIT_DETAIL));
    }
    Ok(neighbour)
}

fn first_parent(commit: &Commit<'_>, target: Oid, detail: &'static str) -> Result<Oid, Error> {
    if commit.parent_count() == NO_PARENTS {
        return Err(refused(target, detail));
    }
    parent_oid(commit, HISTORY_EDIT)
}

fn parent_oid(commit: &Commit<'_>, operation: &'static str) -> Result<Oid, Error> {
    commit.parent_id(FIRST_PARENT).map_err(|err| git_err(operation, err))
}

fn find_commit<'repo>(
    repository: &'repo Repository,
    oid: Oid,
    operation: &'static str,
) -> Result<Commit<'repo>, Error> {
    repository.find_commit(oid).map_err(|err| git_err(operation, err))
}

fn refused(target: Oid, detail: &'static str) -> Error {
    Error::HistoryEditRefused { commit_oid: target.to_string(), detail: detail.to_string() }
}
