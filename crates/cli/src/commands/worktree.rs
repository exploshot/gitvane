use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::Error;
use shared_types::{WorktreeLockRequest, WorktreeRemoveWithBranchRequest};
use std::path::Path;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List worktrees";
const ADD_ABOUT: &str = "Add a linked worktree";
const REMOVE_ABOUT: &str = "Remove a linked worktree";
const PRUNE_ABOUT: &str = "Prune administrative files for missing worktrees";
const LOCK_ABOUT: &str = "Lock a worktree against removal";
const UNLOCK_ABOUT: &str = "Unlock a worktree";

const LIST_COMMAND: &str = "worktree.list";
const ADD_COMMAND: &str = "worktree.add";
const REMOVE_COMMAND: &str = "worktree.remove";
const PRUNE_COMMAND: &str = "worktree.prune";
const LOCK_COMMAND: &str = "worktree.lock";
const UNLOCK_COMMAND: &str = "worktree.unlock";

const PATH_HAS_NO_NAME: &str = "worktree path has no final path component to derive a name from";
const NO_BRANCH_TO_REMOVE: &str = "worktree has no branch recorded to remove alongside it";
const WORKTREE_NOT_FOUND: &str = "no worktree matches the requested path";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum WorktreeCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = ADD_ABOUT)]
    Add {
        #[arg(value_parser = crate::parse_text)]
        path: String,
        #[arg(long, value_parser = crate::parse_text)]
        branch: Option<String>,
        #[arg(long, value_parser = crate::parse_text)]
        name: Option<String>,
    },
    #[command(about = REMOVE_ABOUT)]
    Remove {
        #[arg(value_parser = crate::parse_text)]
        path: String,
        #[arg(long)]
        with_branch: bool,
    },
    #[command(about = PRUNE_ABOUT)]
    Prune,
    #[command(about = LOCK_ABOUT)]
    Lock {
        #[arg(value_parser = crate::parse_text)]
        path: String,
        #[arg(long, value_parser = crate::parse_text)]
        reason: Option<String>,
    },
    #[command(about = UNLOCK_ABOUT)]
    Unlock {
        #[arg(value_parser = crate::parse_text)]
        path: String,
    },
}

pub async fn run(command: WorktreeCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        WorktreeCommand::List => list(target).await,
        WorktreeCommand::Add { path, branch, name } => add(target, path, branch, name).await,
        WorktreeCommand::Remove { path, with_branch } => remove(target, path, with_branch).await,
        WorktreeCommand::Prune => prune(target).await,
        WorktreeCommand::Lock { path, reason } => lock(target, path, reason).await,
        WorktreeCommand::Unlock { path } => unlock(target, path).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Worktrees {}).await?;
    let ReadResult::Worktrees(worktrees) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    Output::new(LIST_COMMAND, &result, views::worktrees(worktrees))
}

async fn add(
    target: &Target,
    path: String,
    branch: Option<String>,
    name: Option<String>,
) -> Result<Output, Failure> {
    let name = match name {
        Some(name) => name,
        None => derive_name(&path)?,
    };
    let branch_name = match branch {
        Some(branch) => branch,
        None => name.clone(),
    };
    let result = target
        .mutate(MutationOperation::AddWorktree { name, worktree_path: path, branch_name })
        .await?;
    let MutationResult::AddWorktree(state) = &result else {
        return Err(result_mismatch(ADD_COMMAND));
    };
    Output::new(ADD_COMMAND, &result, views::worktree_state(state))
}

async fn remove(target: &Target, path: String, with_branch: bool) -> Result<Output, Failure> {
    if !with_branch {
        let result =
            target.mutate(MutationOperation::RemoveWorktree { worktree_path: path }).await?;
        let MutationResult::RemoveWorktree(state) = &result else {
            return Err(result_mismatch(REMOVE_COMMAND));
        };
        return Output::new(REMOVE_COMMAND, &result, views::worktree_state(state));
    }

    let branch_name = branch_name_at(target, &path).await?;
    let request = WorktreeRemoveWithBranchRequest { worktree_path: path, branch_name };
    let result = target.mutate(MutationOperation::RemoveWorktreeWithBranch { request }).await?;
    let MutationResult::RemoveWorktreeWithBranch(state) = &result else {
        return Err(result_mismatch(REMOVE_COMMAND));
    };
    Output::new(REMOVE_COMMAND, &result, views::worktree_state(state))
}

async fn prune(target: &Target) -> Result<Output, Failure> {
    let result = target.mutate(MutationOperation::PruneWorktrees {}).await?;
    let MutationResult::PruneWorktrees(worktrees) = &result else {
        return Err(result_mismatch(PRUNE_COMMAND));
    };
    Output::new(PRUNE_COMMAND, &result, views::worktrees(worktrees))
}

async fn lock(target: &Target, path: String, reason: Option<String>) -> Result<Output, Failure> {
    let request = WorktreeLockRequest { worktree_path: path, locked: true, reason };
    let result = target.mutate(MutationOperation::WorktreeLock { request }).await?;
    let MutationResult::WorktreeLock(state) = &result else {
        return Err(result_mismatch(LOCK_COMMAND));
    };
    Output::new(LOCK_COMMAND, &result, views::worktree_state(state))
}

async fn unlock(target: &Target, path: String) -> Result<Output, Failure> {
    let request = WorktreeLockRequest { worktree_path: path, locked: false, reason: None };
    let result = target.mutate(MutationOperation::WorktreeLock { request }).await?;
    let MutationResult::WorktreeLock(state) = &result else {
        return Err(result_mismatch(UNLOCK_COMMAND));
    };
    Output::new(UNLOCK_COMMAND, &result, views::worktree_state(state))
}

fn derive_name(path: &str) -> Result<String, Failure> {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: PATH_HAS_NO_NAME.to_owned() }.into())
}

async fn branch_name_at(target: &Target, path: &str) -> Result<String, Failure> {
    let result = target.read(ReadOperation::Worktrees {}).await?;
    let ReadResult::Worktrees(worktrees) = &result else {
        return Err(result_mismatch(REMOVE_COMMAND));
    };
    let worktree = worktrees
        .iter()
        .find(|worktree| worktree.path == path)
        .ok_or_else(|| Error::Validation { reason: WORKTREE_NOT_FOUND.to_owned() })?;
    worktree
        .branch_name
        .clone()
        .ok_or_else(|| Error::Validation { reason: NO_BRANCH_TO_REMOVE.to_owned() }.into())
}
