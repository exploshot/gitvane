use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use serde::Serialize;
use shared_types::{
    BranchCreateRequest, BranchDeleteRequest, BranchFastForwardRequest, BranchRenameRequest,
    BranchUpstreamRequest,
};
use workspace_runtime::branch_hygiene::{BranchCleanupAction, BranchCleanupSkipReason};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List local branches, remote branches and tags";
const CREATE_ABOUT: &str = "Create a branch";
const DELETE_ABOUT: &str = "Delete a branch";
const RENAME_ABOUT: &str = "Rename a branch";
const UPSTREAM_ABOUT: &str = "Set a branch's upstream reference";
const FAST_FORWARD_ABOUT: &str = "Fast-forward a local branch to its upstream or a target";
const HYGIENE_ABOUT: &str = "Classify local branches against a base reference";
const HYGIENE_COMMAND: &str = "branch.hygiene";
const DEFAULT_HYGIENE_BASE: &str = "HEAD";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const WORKTREE_REMOVE_IGNORED_CODE: &str = "worktree_remove_ignored";
const WORKTREE_REMOVE_DIRTY_CODE: &str = "worktree_remove_dirty";
const WORKTREE_REMOVE_LOCKED_CODE: &str = "worktree_remove_locked";
const PARTIAL_CREATE_ACTIONS: &str = "created branch; checkout did not complete";

const LIST_COMMAND: &str = "branch.list";
const CREATE_COMMAND: &str = "branch.create";
const DELETE_COMMAND: &str = "branch.delete";
const RENAME_COMMAND: &str = "branch.rename";
const UPSTREAM_COMMAND: &str = "branch.upstream";
const FAST_FORWARD_COMMAND: &str = "branch.fast-forward";

const DEFAULT_START: &str = "HEAD";

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum CleanupChange {
    Worktree {
        #[serde(rename = "worktreePath")]
        worktree_path: String,
        #[serde(rename = "logicalBytesEstimate", skip_serializing_if = "Option::is_none")]
        logical_bytes_estimate: Option<u64>,
    },
    Branch {
        #[serde(rename = "branchName")]
        branch_name: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanupSkip {
    branch_name: String,
    code: &'static str,
    reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ignored_paths: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HygieneCleanupResult {
    removed: Vec<CleanupChange>,
    skipped: Vec<CleanupSkip>,
    planned: Vec<CleanupChange>,
    report: Option<shared_types::BranchHygieneReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    report_error: Option<String>,
}

impl HygieneCleanupResult {
    fn from_actions(
        report: Option<shared_types::BranchHygieneReport>,
        report_error: Option<String>,
        actions: Vec<BranchCleanupAction>,
        worktree_bytes: &std::collections::HashMap<String, u64>,
    ) -> Self {
        let mut result = Self {
            removed: Vec::new(),
            skipped: Vec::new(),
            planned: Vec::new(),
            report,
            report_error,
        };
        for action in actions {
            match action {
                BranchCleanupAction::Skip { branch_name, reason } => {
                    let ignored_paths = match &reason {
                        BranchCleanupSkipReason::Ignored(paths) => Some(paths.clone()),
                        _ => None,
                    };
                    let detail = match &reason {
                        BranchCleanupSkipReason::MeasurementUnavailable(detail) => {
                            Some(detail.clone())
                        }
                        _ => None,
                    };
                    result.skipped.push(CleanupSkip {
                        branch_name,
                        code: reason.code(),
                        reason: reason.to_string(),
                        detail,
                        ignored_paths,
                    })
                }
                BranchCleanupAction::WouldRemoveWorktree { worktree_path } => result
                    .planned
                    .push(CleanupChange::Worktree { worktree_path, logical_bytes_estimate: None }),
                BranchCleanupAction::WouldRemoveBranch { branch_name } => {
                    result.planned.push(CleanupChange::Branch { branch_name })
                }
                BranchCleanupAction::RemovedWorktree { worktree_path } => {
                    let logical_bytes_estimate = worktree_bytes.get(&worktree_path).copied();
                    result
                        .removed
                        .push(CleanupChange::Worktree { worktree_path, logical_bytes_estimate })
                }
                BranchCleanupAction::RemovedBranch { branch_name } => {
                    result.removed.push(CleanupChange::Branch { branch_name })
                }
            }
        }
        result
    }

    fn text(&self) -> String {
        let mut lines = Vec::new();
        for change in &self.removed {
            lines.push(change.line("Removed"));
        }
        for change in &self.planned {
            lines.push(change.line("Would remove"));
        }
        for skip in &self.skipped {
            lines.push(format!(
                "Skipped branch {}: {}",
                views::sanitize(&skip.branch_name),
                views::sanitize(&skip.reason)
            ));
        }
        if lines.is_empty() {
            return "No branches to clean up\n".to_owned();
        }
        format!("{}\n", lines.join("\n"))
    }
}

impl CleanupChange {
    fn line(&self, verb: &str) -> String {
        match self {
            Self::Worktree { worktree_path, logical_bytes_estimate: Some(bytes) } => {
                format!(
                    "{verb} worktree {} ({bytes} logical bytes estimated)",
                    views::sanitize(worktree_path)
                )
            }
            Self::Worktree { worktree_path, logical_bytes_estimate: None } => {
                format!("{verb} worktree {}", views::sanitize(worktree_path))
            }
            Self::Branch { branch_name } => {
                format!("{verb} branch {}", views::sanitize(branch_name))
            }
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum BranchCommand {
    #[command(about = HYGIENE_ABOUT)]
    Hygiene {
        #[arg(help = "Base revision used to classify branches", long, value_parser = crate::parse_text, default_value = DEFAULT_HYGIENE_BASE)]
        base: String,
        #[arg(help = "Remove landed and superseded branches", long)]
        cleanup: bool,
        #[arg(help = "Show cleanup actions without applying them", long, requires = "cleanup")]
        dry_run: bool,
        #[arg(
            help = "Include worktrees containing ignored files in cleanup",
            long,
            requires = "cleanup"
        )]
        include_ignored: bool,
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
    #[command(about = FAST_FORWARD_ABOUT)]
    FastForward {
        #[arg(help = "Local branch to advance", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "Target revision; defaults to the branch upstream", value_parser = crate::parse_text)]
        target: Option<String>,
    },
}

pub async fn run(command: BranchCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        BranchCommand::Hygiene { base, cleanup, dry_run, include_ignored } => {
            let local = target.local()?;
            let path = local.path().to_str().ok_or_else(|| shared_errors::Error::Validation {
                reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
            })?;
            let report = workspace_runtime::branch_hygiene::classify(path, &base)?;
            if cleanup {
                cleanup_branches(target, path, report, dry_run, include_ignored).await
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
        BranchCommand::FastForward { name, target: revision } => {
            fast_forward(target, name, revision).await
        }
    }
}

async fn cleanup_branches(
    target: &Target,
    repo_path: &str,
    report: shared_types::BranchHygieneReport,
    dry_run: bool,
    include_ignored: bool,
) -> Result<Output, Failure> {
    let run = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        dry_run,
        include_ignored,
        workspace_runtime::branch_hygiene::worktree_logical_bytes,
        |operation| async move {
            let result = target.mutate(operation.clone()).await?;
            match result {
                MutationResult::CleanupBranch(outcome) => Ok(outcome),
                _ => Err(result_mismatch(HYGIENE_COMMAND)),
            }
        },
        |error: &Failure| {
            if error.class() == shared_errors::ErrorClass::Refused {
                Some(match error.code() {
                    WORKTREE_REMOVE_IGNORED_CODE => BranchCleanupSkipReason::Ignored(Vec::new()),
                    WORKTREE_REMOVE_DIRTY_CODE => BranchCleanupSkipReason::Dirty,
                    WORKTREE_REMOVE_LOCKED_CODE => BranchCleanupSkipReason::Locked,
                    _ => BranchCleanupSkipReason::Refused(error.message()),
                })
            } else {
                None
            }
        },
    )
    .await;
    let post_report = if dry_run {
        Ok(report)
    } else {
        workspace_runtime::branch_hygiene::classify(repo_path, &report.base_ref)
    };
    let (post_report, report_error) = match post_report {
        Ok(report) => (Some(report), None),
        Err(error) => (None, Some(error)),
    };
    let result = HygieneCleanupResult::from_actions(
        post_report,
        report_error.as_ref().map(ToString::to_string),
        run.actions,
        &run.worktree_logical_bytes,
    );
    let text = result.text();
    let output = Output::new(HYGIENE_COMMAND, &result, text.clone())?;
    match (run.error, report_error) {
        (None, None) => Ok(output),
        (Some(error), None) => Ok(output.with_partial_failure(Failure::PartialActions {
            source: Box::new(error),
            actions: text,
        })),
        (None, Some(error)) => Ok(output.with_partial_failure(Failure::PartialActions {
            source: Box::new(error.into()),
            actions: text,
        })),
        (Some(error), Some(report_error)) => {
            Ok(output.with_partial_failure(Failure::PartialActions {
                source: Box::new(error),
                actions: format!("{text}Post-cleanup report unavailable: {report_error}"),
            }))
        }
    }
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
    let output = Output::new(CREATE_COMMAND, &result, views::branch_created(&name, checkout))?;
    if checkout {
        let checkout_request = shared_types::CheckoutRequest { target: name.clone() };
        match target.mutate(MutationOperation::Checkout { request: checkout_request }).await {
            Ok(MutationResult::Checkout(_)) => {}
            Ok(_) => {
                return Ok(output.with_partial_failure(Failure::PartialActions {
                    source: Box::new(result_mismatch(CREATE_COMMAND)),
                    actions: format!("{PARTIAL_CREATE_ACTIONS}: {}", views::sanitize(&name)),
                }));
            }
            Err(failure) => {
                return Ok(output.with_partial_failure(Failure::PartialActions {
                    source: Box::new(failure),
                    actions: format!("{PARTIAL_CREATE_ACTIONS}: {}", views::sanitize(&name)),
                }));
            }
        }
    }
    Ok(output)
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

async fn fast_forward(
    target: &Target,
    name: String,
    revision: Option<String>,
) -> Result<Output, Failure> {
    let request =
        BranchFastForwardRequest { branch_name: name, target: revision, expected_tip_oid: None };
    let result = target.mutate(MutationOperation::FastForwardBranch { request }).await?;
    let MutationResult::FastForwardBranch(outcome) = &result else {
        return Err(result_mismatch(FAST_FORWARD_COMMAND));
    };
    Output::new(FAST_FORWARD_COMMAND, &result, views::branch_fast_forwarded(outcome))
}
