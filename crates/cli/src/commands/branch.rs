use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_types::{
    BranchCreateRequest, BranchDeleteRequest, BranchRenameRequest, BranchUpstreamRequest,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List local branches, remote branches and tags";
const CREATE_ABOUT: &str = "Create a branch";
const DELETE_ABOUT: &str = "Delete a branch";
const RENAME_ABOUT: &str = "Rename a branch";
const UPSTREAM_ABOUT: &str = "Set a branch's upstream reference";
const HYGIENE_ABOUT: &str = "Classify local branches against a base reference";
const HYGIENE_COMMAND: &str = "branch.hygiene";
const DEFAULT_HYGIENE_BASE: &str = "HEAD";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";

const LIST_COMMAND: &str = "branch.list";
const CREATE_COMMAND: &str = "branch.create";
const DELETE_COMMAND: &str = "branch.delete";
const RENAME_COMMAND: &str = "branch.rename";
const UPSTREAM_COMMAND: &str = "branch.upstream";

const DEFAULT_START: &str = "HEAD";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum BranchCommand {
    #[command(about = HYGIENE_ABOUT)]
    Hygiene {
        #[arg(help = "Base revision used to classify branches", long, value_parser = crate::parse_text, default_value = DEFAULT_HYGIENE_BASE)]
        base: String,
        #[arg(help = "Remove landed and superseded branches", long)]
        prune: bool,
        #[arg(help = "Show prune actions without applying them", long, requires = "prune")]
        dry_run: bool,
    },
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(help = "Name of the new branch", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "Revision where the new branch starts", long, value_parser = crate::parse_text, default_value = DEFAULT_START)]
        start: String,
        #[arg(help = "Check out the branch after creating it", long)]
        checkout: bool,
    },
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(help = "Branch to delete", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "Delete the branch even when it is not merged", short = 'D', long)]
        force: bool,
    },
    #[command(about = RENAME_ABOUT)]
    Rename {
        #[arg(help = "Current branch name", value_parser = crate::parse_text)]
        old_name: String,
        #[arg(help = "New branch name", value_parser = crate::parse_text)]
        new_name: String,
    },
    #[command(about = UPSTREAM_ABOUT)]
    Upstream {
        #[arg(help = "Local branch to update", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "Upstream reference to track", value_parser = crate::parse_text)]
        upstream: String,
    },
}

pub async fn run(command: BranchCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        BranchCommand::Hygiene { base, prune, dry_run } => {
            let local = target.local()?;
            let path = local.path().to_str().ok_or_else(|| shared_errors::Error::Validation {
                reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
            })?;
            let report = workspace_runtime::branch_hygiene::classify(path, &base)?;
            if prune {
                prune_branches(target, report, dry_run).await
            } else {
                Output::new(HYGIENE_COMMAND, &report, views::branch_hygiene(&report))
            }
        }
        BranchCommand::List => list(target).await,
        BranchCommand::Create { name, start, checkout } => {
            create(target, name, start, checkout).await
        }
        BranchCommand::Delete { name, force } => delete(target, name, force).await,
        BranchCommand::Rename { old_name, new_name } => rename(target, old_name, new_name).await,
        BranchCommand::Upstream { name, upstream } => set_upstream(target, name, upstream).await,
    }
}

async fn prune_branches(
    target: &Target,
    report: shared_types::BranchHygieneReport,
    dry_run: bool,
) -> Result<Output, Failure> {
    let actions = workspace_runtime::branch_hygiene::execute_prune(
        &report,
        dry_run,
        |operation| async move {
            let result = target.mutate(operation.clone()).await?;
            if !result.matches(&operation) {
                return Err(result_mismatch(HYGIENE_COMMAND));
            }
            Ok(())
        },
    )
    .await?;
    let lines: Vec<_> = actions
        .into_iter()
        .map(|action| match action {
            workspace_runtime::branch_hygiene::BranchPruneAction::Skip { branch_name, reason } => {
                format!("Skipped branch {}: {reason}", views::sanitize(&branch_name))
            }
            workspace_runtime::branch_hygiene::BranchPruneAction::WouldRemoveWorktree {
                worktree_path,
            } => format!("Would remove worktree {}", views::sanitize(&worktree_path)),
            workspace_runtime::branch_hygiene::BranchPruneAction::WouldRemoveBranch {
                branch_name,
            } => format!("Would remove branch {}", views::sanitize(&branch_name)),
            workspace_runtime::branch_hygiene::BranchPruneAction::RemovedWorktree {
                worktree_path,
            } => format!("Removed worktree {}", views::sanitize(&worktree_path)),
            workspace_runtime::branch_hygiene::BranchPruneAction::RemovedBranch { branch_name } => {
                format!("Removed branch {}", views::sanitize(&branch_name))
            }
        })
        .collect();
    let lines = match lines.is_empty() {
        true => "No branches to prune".to_owned(),
        false => lines.join("\n"),
    };
    Output::new(HYGIENE_COMMAND, &report, format!("{lines}\n"))
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Branches {}).await?;
    let ReadResult::Branches(branches) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    Output::new(LIST_COMMAND, &result, views::branches(branches))
}

async fn create(
    target: &Target,
    name: String,
    start_point: String,
    checkout: bool,
) -> Result<Output, Failure> {
    let request = BranchCreateRequest { branch_name: name.clone(), start_point };
    let result = target.mutate(MutationOperation::CreateBranch { request }).await?;
    let MutationResult::CreateBranch(()) = &result else {
        return Err(result_mismatch(CREATE_COMMAND));
    };
    if checkout {
        let checkout_request = shared_types::CheckoutRequest { target: name.clone() };
        let checkout_result =
            target.mutate(MutationOperation::Checkout { request: checkout_request }).await?;
        let MutationResult::Checkout(_) = &checkout_result else {
            return Err(result_mismatch(CREATE_COMMAND));
        };
    }
    Output::new(CREATE_COMMAND, &result, views::branch_created(&name, checkout))
}

async fn delete(target: &Target, name: String, force: bool) -> Result<Output, Failure> {
    let request = BranchDeleteRequest { branch_name: name.clone(), force };
    let result = target.mutate(MutationOperation::DeleteBranch { request }).await?;
    let MutationResult::DeleteBranch(()) = &result else {
        return Err(result_mismatch(DELETE_COMMAND));
    };
    Output::new(DELETE_COMMAND, &result, views::branch_deleted(&name))
}

async fn rename(target: &Target, old_name: String, new_name: String) -> Result<Output, Failure> {
    let request = BranchRenameRequest { current_name: old_name, new_name: new_name.clone() };
    let result = target.mutate(MutationOperation::RenameBranch { request }).await?;
    let MutationResult::RenameBranch(()) = &result else {
        return Err(result_mismatch(RENAME_COMMAND));
    };
    Output::new(RENAME_COMMAND, &result, views::branch_renamed(&new_name))
}

async fn set_upstream(target: &Target, name: String, upstream: String) -> Result<Output, Failure> {
    let request = BranchUpstreamRequest { branch_name: name.clone(), upstream_ref: upstream };
    let result = target.mutate(MutationOperation::SetBranchUpstream { request }).await?;
    let MutationResult::SetBranchUpstream(()) = &result else {
        return Err(result_mismatch(UPSTREAM_COMMAND));
    };
    Output::new(UPSTREAM_COMMAND, &result, views::branch_upstream_set(&name))
}
