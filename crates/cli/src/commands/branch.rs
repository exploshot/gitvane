use crate::commands::integrate::{self, IntegrateCommand};
use crate::reply::{Failure, Output, expect_mutation, expect_read, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use serde::Serialize;
use shared_types::{
    AgentLeaseStatus, BranchCreateRequest, BranchDeleteRequest, BranchFastForwardRequest,
    BranchRemovalRequest, BranchRenameRequest, BranchUpstreamRequest,
};
use std::collections::HashSet;
use std::io::IsTerminal;
use std::time::Duration;
use workspace_runtime::branch_hygiene::{BranchCleanupAction, BranchCleanupDecision};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List local branches, remote branches and tags";
const CREATE_ABOUT: &str = "Create a branch";
const DELETE_ABOUT: &str = "Delete a branch";
const MERGED_ABOUT: &str = "Check whether branch tips are merged into a target";
const INTO_HELP: &str = "Target revision for the ancestry check; deletion defaults to HEAD";
const REMOTE_HELP: &str = "Delete branches on this remote";
const DELETE_NAMES_HELP: &str = "Branches to delete";
const MERGED_BRANCHES_HELP: &str = "Branches to check; defaults to all local branches";
const LOCAL_DELETE_SINGLE: &str = "local branch deletion requires exactly one branch";
const RENAME_ABOUT: &str = "Rename a branch";
const UPSTREAM_ABOUT: &str = "Set a branch's upstream reference";
const FAST_FORWARD_ABOUT: &str = "Fast-forward a local branch to its upstream or a target";
const HYGIENE_ABOUT: &str = "Classify local branches against a base reference";
const HYGIENE_COMMAND: &str = "branch.hygiene";
const CLEANUP_PROGRESS: &str = "removing branch";
const HYGIENE_CLASSIFY_COMMAND: &str = "branch.hygiene.classify";
const HYGIENE_REMOVE_COMMAND: &str = "branch.hygiene.remove";
const HYGIENE_UNDO_COMMAND: &str = "branch.hygiene.undo";
const HYGIENE_REMOVE_ABOUT: &str = "Remove a classified branch and its worktree";
const HYGIENE_UNDO_ABOUT: &str = "Restore a branch from its removal backup";
const REMOVAL_REQUEST_HELP: &str = "JSON request from a branch hygiene report";
const REMOVAL_BASE_HELP: &str = "Base reference used by the report";
const REMOVAL_BRANCH_HELP: &str = "Branch name to restore";
const REMOVAL_CONFIRM_HELP: &str = "Confirm after reviewing the branch hygiene report";
const CONFIRM_REQUIRED: &str = "branch removal requires --yes after reviewing branch hygiene";
const INVALID_REMOVAL_REQUEST: &str = "invalid branch removal request";
const MUTATION_HYGIENE_FLAGS: &str = "hygiene parent flags cannot be used with a subcommand";
const DEFAULT_HYGIENE_BASE: &str = "HEAD";
const INVALID_FRESH_GRACE: &str = "fresh grace must be a duration such as 30s, 10m, or 1h";
const SECONDS_PER_MINUTE: u64 = 60;
const SECONDS_PER_HOUR: u64 = 60 * SECONDS_PER_MINUTE;
const PARTIAL_CREATE_ACTIONS: &str = "created branch; checkout did not complete";
const LOGICAL_BYTES_UNAVAILABLE: &str = "logical bytes unavailable";
const CLEANUP_REMOVED: &str = "Removed";
const CLEANUP_PLANNED: &str = "Would remove";
const CLEANUP_SKIPPED_BRANCH: &str = "Skipped branch";
const CLEANUP_SKIPPED: &str = "skipped";
const CLEANUP_FAILED_BRANCH: &str = "Failed branch";
const CLEANUP_BRANCH: &str = "branch";
const CLEANUP_WORKTREE: &str = "worktree";
const CLEANUP_CAUSE: &str = "cause";
const CLEANUP_PRESENT: &str = "present";
const CLEANUP_ABSENT: &str = "absent";
const CLEANUP_UNAVAILABLE: &str = "unavailable";
const CLEANUP_REGISTERED_PRESENT: &str = "registered and present";
const CLEANUP_REGISTERED_ABSENT: &str = "registered and absent";
const CLEANUP_UNREGISTERED_PRESENT: &str = "unregistered and present";
const CLEANUP_UNREGISTERED_ABSENT: &str = "unregistered and absent";
const CLEANUP_REGISTERED_UNKNOWN: &str = "registered; presence unavailable";
const CLEANUP_UNREGISTERED_UNKNOWN: &str = "unregistered; presence unavailable";
const CLEANUP_WORKTREE_UNKNOWN: &str = "worktree location unavailable";
const CLEANUP_STATE_READ_FAILED: &str = "State read failed";
const CLEANUP_EMPTY: &str = "No branches to clean up\n";
const CLEANUP_LOGICAL_BYTES: &str = "logical bytes estimated";
const CLEANUP_MEASUREMENT_FAILED: &str = "Worktree measurement failed";
const CLEANUP_SUMMARY_FAILED: &str = "failed";
pub const BLOCKER_WORKTREE_LOCKED: &str = "worktree locked by an agent";
pub const BLOCKER_REPOSITORY_MUTATION_LEASE: &str =
    "repository mutation lease held by another operation";

const LIST_COMMAND: &str = "branch.list";
const LIST_CONTAINED_COMMAND: &str = "branch.list.contained-in-remote";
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
        #[serde(rename = "logicalBytesEstimate")]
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
    skip_reason: workspace_runtime::branch_hygiene::BranchCleanupSkipReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    ignored_paths: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocker: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanupCounts {
    removed: usize,
    skipped: usize,
    failed: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanupFailure {
    branch_name: String,
    worktree_path: Option<String>,
    branch_present: Option<bool>,
    worktree_registered: Option<bool>,
    worktree_exists: Option<bool>,
    state_error: Option<String>,
    cause: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HygieneCleanupResult {
    counts: CleanupCounts,
    removed: Vec<CleanupChange>,
    skipped: Vec<CleanupSkip>,
    planned: Vec<CleanupChange>,
    failures: Vec<CleanupFailure>,
    #[serde(skip_serializing_if = "std::collections::HashMap::is_empty")]
    measurement_errors: std::collections::HashMap<String, String>,
    report: Option<shared_types::BranchHygieneReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    report_error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cleanup_recovery: Vec<shared_types::MergeCleanupRecoveryOutcome>,
}

impl HygieneCleanupResult {
    fn from_actions(
        prepared_report: &shared_types::BranchHygieneReport,
        report: Option<shared_types::BranchHygieneReport>,
        report_error: Option<String>,
        actions: Vec<BranchCleanupAction>,
        cleanup_recovery: Vec<shared_types::MergeCleanupRecoveryOutcome>,
        failures: Vec<CleanupFailure>,
        worktree_bytes: &std::collections::HashMap<String, u64>,
    ) -> Self {
        let mut result = Self {
            counts: CleanupCounts { removed: 0, skipped: 0, failed: 0 },
            removed: Vec::new(),
            skipped: Vec::new(),
            planned: Vec::new(),
            failures,
            measurement_errors: std::collections::HashMap::new(),
            report,
            report_error,
            cleanup_recovery,
        };
        for action in actions {
            match action {
                BranchCleanupAction::Skip { branch_name, reason } => {
                    let ignored_paths = match &reason {
                        workspace_runtime::branch_hygiene::BranchCleanupSkipReason::Ignored(
                            paths,
                        ) => Some(paths.clone()),
                        _ => None,
                    };
                    let worktree_path = ignored_paths.as_ref().and_then(|_| {
                        let entry = prepared_report
                            .entries
                            .iter()
                            .find(|entry| entry.branch_name == branch_name)?;
                        entry
                            .worktrees
                            .iter()
                            .find(|worktree| {
                                worktree.cleanliness
                                    == shared_types::BranchWorktreeCleanliness::Ignored
                            })
                            .map(|worktree| worktree.path.clone())
                            .or_else(|| entry.worktree_path.clone())
                    });
                    result.skipped.push(CleanupSkip {
                        branch_name,
                        code: reason.code(),
                        reason: reason.to_string(),
                        skip_reason: reason,
                        ignored_paths,
                        worktree_path,
                        blocker: None,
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
        result.counts = CleanupCounts {
            removed: result
                .removed
                .iter()
                .filter(|change| matches!(change, CleanupChange::Branch { .. }))
                .count(),
            skipped: result.skipped.len(),
            failed: result.failures.len(),
        };
        result
    }

    fn with_leased_skips(
        mut self,
        leased_worktrees: &std::collections::HashMap<String, String>,
        busy: Vec<CleanupSkip>,
    ) -> Self {
        for skip in &mut self.skipped {
            if skip.skip_reason == workspace_runtime::branch_hygiene::BranchCleanupSkipReason::InUse
            {
                skip.worktree_path = leased_worktrees.get(&skip.branch_name).cloned();
            }
        }
        self.skipped.extend(busy);
        self.counts.skipped = self.skipped.len();
        self
    }

    fn text(&self) -> String {
        let mut lines = Vec::new();
        for change in &self.removed {
            lines.push(change.line(CLEANUP_REMOVED));
        }
        for change in &self.planned {
            lines.push(change.line(CLEANUP_PLANNED));
        }
        for skip in &self.skipped {
            let location = skip.worktree_path.as_ref().map_or_else(String::new, |path| {
                format!(" ({CLEANUP_WORKTREE} {})", views::sanitize(path))
            });
            let blocker = skip
                .blocker
                .as_ref()
                .map_or_else(String::new, |cause| format!(": {}", views::sanitize(cause)));
            let ignored = skip.ignored_paths.as_ref().map_or_else(String::new, |paths| {
                format!(
                    ": {}",
                    paths.iter().map(|path| views::sanitize(path)).collect::<Vec<_>>().join(", ")
                )
            });
            lines.push(format!(
                "{CLEANUP_SKIPPED_BRANCH} {}: {CLEANUP_SKIPPED}: {}{location}{ignored}{blocker}",
                views::sanitize(&skip.branch_name),
                views::sanitize(&skip.reason)
            ));
        }
        for failure in &self.failures {
            let branch_state = match failure.branch_present {
                Some(true) => CLEANUP_PRESENT,
                Some(false) => CLEANUP_ABSENT,
                None => CLEANUP_UNAVAILABLE,
            };
            let worktree_state = match (failure.worktree_registered, failure.worktree_exists) {
                (Some(true), Some(true)) => CLEANUP_REGISTERED_PRESENT,
                (Some(true), Some(false)) => CLEANUP_REGISTERED_ABSENT,
                (Some(false), Some(true)) => CLEANUP_UNREGISTERED_PRESENT,
                (Some(false), Some(false)) => CLEANUP_UNREGISTERED_ABSENT,
                (Some(true), None) => CLEANUP_REGISTERED_UNKNOWN,
                (Some(false), None) => CLEANUP_UNREGISTERED_UNKNOWN,
                (None, _) => CLEANUP_UNAVAILABLE,
            };
            let worktree = match &failure.worktree_path {
                Some(path) => {
                    format!("{CLEANUP_WORKTREE} {} {worktree_state}", views::sanitize(path))
                }
                None => CLEANUP_WORKTREE_UNKNOWN.to_owned(),
            };
            lines.push(format!(
                "{CLEANUP_FAILED_BRANCH} {}: {CLEANUP_BRANCH} {branch_state}; {worktree}; {CLEANUP_CAUSE}: {}",
                views::sanitize(&failure.branch_name),
                views::sanitize(&failure.cause)
            ));
            if let Some(error) = &failure.state_error {
                lines.push(format!("{CLEANUP_STATE_READ_FAILED}: {}", views::sanitize(error)));
            }
        }
        for (path, error) in &self.measurement_errors {
            lines.push(format!(
                "{CLEANUP_MEASUREMENT_FAILED}: {}: {}",
                views::sanitize(path),
                views::sanitize(error)
            ));
        }
        let mut text = if lines.is_empty() {
            CLEANUP_EMPTY.to_owned()
        } else {
            lines.push(format!(
                "{CLEANUP_REMOVED} {}, {CLEANUP_SKIPPED} {}, {CLEANUP_SUMMARY_FAILED} {}",
                self.counts.removed, self.counts.skipped, self.counts.failed
            ));
            format!("{}\n", lines.join("\n"))
        };
        text.push_str(&views::merge_cleanup_recovery(&self.cleanup_recovery));
        text
    }
}

impl CleanupChange {
    fn line(&self, verb: &str) -> String {
        match self {
            Self::Worktree { worktree_path, logical_bytes_estimate: Some(bytes) } => {
                format!(
                    "{verb} {CLEANUP_WORKTREE} {} ({bytes} {CLEANUP_LOGICAL_BYTES})",
                    views::sanitize(worktree_path)
                )
            }
            Self::Worktree { worktree_path, logical_bytes_estimate: None } => {
                format!(
                    "{verb} {CLEANUP_WORKTREE} {} ({LOGICAL_BYTES_UNAVAILABLE})",
                    views::sanitize(worktree_path)
                )
            }
            Self::Branch { branch_name } => {
                format!("{verb} {CLEANUP_BRANCH} {}", views::sanitize(branch_name))
            }
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum BranchCommand {
    #[command(about = "Preview, run and recover branch integration sessions")]
    Integrate {
        #[command(subcommand)]
        command: IntegrateCommand,
    },
    #[command(about = HYGIENE_ABOUT)]
    Hygiene {
        #[command(subcommand)]
        command: Option<HygieneCommand>,
        #[arg(help = "Base revision used to classify branches", long, value_parser = crate::parse_text)]
        base: Option<String>,
        #[arg(help = "Days without an update before a branch is stale", long)]
        stale_after_days: Option<u32>,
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
        #[arg(help = "Protect worktrees younger than this duration", long, requires = "cleanup", value_parser = parse_fresh_grace)]
        fresh_grace: Option<Duration>,
    },
    #[command(about = LIST_ABOUT)]
    List {
        #[arg(help = "List local branches with the remote branches containing their heads", long)]
        contained_in_remote: bool,
        #[arg(help = "List branches whose head contains this revision", long, value_name = "REV", conflicts_with = "contained_in_remote", value_parser = crate::parse_text)]
        contains: Option<String>,
    },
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
        #[arg(help = DELETE_NAMES_HELP, required = true, num_args = 1.., value_parser = crate::parse_text)]
        names: Vec<String>,
        #[arg(help = "Delete the branch even when it is not merged", short = 'D', long)]
        force: bool,
        #[arg(help = REMOTE_HELP, long, value_parser = crate::parse_text)]
        on_remote: Option<String>,
        #[arg(help = INTO_HELP, long, requires = "on_remote", value_parser = crate::parse_text)]
        into: Option<String>,
        #[command(flatten)]
        token: super::transport::TokenArgs,
    },
    #[command(about = MERGED_ABOUT)]
    Merged {
        #[arg(help = INTO_HELP, long, value_parser = crate::parse_text)]
        into: String,
        #[arg(help = MERGED_BRANCHES_HELP, value_parser = crate::parse_text)]
        branches: Vec<String>,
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

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum HygieneCommand {
    #[command(about = HYGIENE_ABOUT)]
    Classify {
        #[arg(help = "Base revision used to classify branches", long, value_parser = crate::parse_text)]
        base: Option<String>,
        #[arg(help = "Days without an update before a branch is stale", long)]
        stale_after_days: Option<u32>,
    },
    #[command(about = HYGIENE_REMOVE_ABOUT)]
    Remove {
        #[arg(help = REMOVAL_BASE_HELP, value_parser = crate::parse_text)]
        base_ref: String,
        #[arg(help = REMOVAL_REQUEST_HELP, value_parser = crate::parse_text)]
        request: String,
        #[arg(long, help = REMOVAL_CONFIRM_HELP)]
        yes: bool,
    },
    #[command(about = HYGIENE_UNDO_ABOUT)]
    Undo {
        #[arg(help = REMOVAL_BRANCH_HELP, value_parser = crate::parse_text)]
        branch_name: String,
        #[arg(long, help = REMOVAL_CONFIRM_HELP)]
        yes: bool,
    },
}

pub async fn run(command: BranchCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        BranchCommand::Integrate { command } => integrate::run(command, target).await,
        BranchCommand::Hygiene {
            command: Some(command),
            base,
            stale_after_days,
            cleanup,
            dry_run,
            include_ignored,
            fresh_grace,
        } => {
            if base.is_some()
                || stale_after_days.is_some()
                || cleanup
                || dry_run
                || include_ignored
                || fresh_grace.is_some()
            {
                return Err(shared_errors::Error::Validation {
                    reason: MUTATION_HYGIENE_FLAGS.to_owned(),
                }
                .into());
            }
            match command {
                HygieneCommand::Classify { base, stale_after_days } => {
                    classify_hygiene(target, base, stale_after_days, HYGIENE_CLASSIFY_COMMAND).await
                }
                command => hygiene_mutation(command, target).await,
            }
        }
        BranchCommand::Hygiene {
            command: None,
            base,
            stale_after_days,
            cleanup,
            dry_run,
            include_ignored,
            fresh_grace,
        } => {
            if cleanup {
                let base = match base {
                    Some(base) => base,
                    None => DEFAULT_HYGIENE_BASE.to_owned(),
                };
                let stale_after_days = match stale_after_days {
                    Some(days) => days,
                    None => workspace_runtime::branch_hygiene::DEFAULT_STALE_AFTER_DAYS,
                };
                workspace_runtime::branch_hygiene::validate_stale_after_days(stale_after_days)?;
                let grace = match fresh_grace {
                    Some(grace) => grace,
                    None => workspace_runtime::branch_hygiene::DEFAULT_FRESH_GRACE,
                };
                cleanup_branches(target, base, stale_after_days, dry_run, include_ignored, grace)
                    .await
            } else {
                classify_hygiene(target, base, stale_after_days, HYGIENE_COMMAND).await
            }
        }
        BranchCommand::List { contained_in_remote: false, contains: None } => {
            list(target, None).await
        }
        BranchCommand::List { contained_in_remote: true, contains: None } => {
            list_contained(target).await
        }
        BranchCommand::List { contains: Some(revision), .. } => list(target, Some(revision)).await,
        BranchCommand::Create { name, start, checkout } => {
            create(target, name, start, checkout).await
        }
        BranchCommand::Delete { names, force, on_remote: Some(remote), into, token } => {
            super::branch_safety::delete(target, remote, names, into, force, &token).await
        }
        BranchCommand::Delete { names, force, on_remote: None, .. } => match names.as_slice() {
            [name] => delete(target, name.clone(), force).await,
            _ => {
                Err(shared_errors::Error::Validation { reason: LOCAL_DELETE_SINGLE.to_owned() }
                    .into())
            }
        },
        BranchCommand::Merged { into, branches } => {
            super::branch_safety::merged(target, into, branches).await
        }
        BranchCommand::Rename { old_name, new_name } => rename(target, old_name, new_name).await,
        BranchCommand::Upstream { name, upstream } => set_upstream(target, name, upstream).await,
        BranchCommand::FastForward { name, target: revision } => {
            fast_forward(target, name, revision).await
        }
    }
}

async fn classify_hygiene(
    target: &Target,
    base: Option<String>,
    stale_after_days: Option<u32>,
    command: &'static str,
) -> Result<Output, Failure> {
    let base_ref = match base {
        Some(base) => base,
        None => DEFAULT_HYGIENE_BASE.to_owned(),
    };
    let stale_after_days = match stale_after_days {
        Some(days) => days,
        None => workspace_runtime::branch_hygiene::DEFAULT_STALE_AFTER_DAYS,
    };
    workspace_runtime::branch_hygiene::validate_stale_after_days(stale_after_days)?;
    let report = hygiene_report(target, base_ref, stale_after_days).await?;
    Output::new(command, &report, views::branch_hygiene(&report))
}

async fn hygiene_report(
    target: &Target,
    base_ref: String,
    stale_after_days: u32,
) -> Result<shared_types::BranchHygieneReport, Failure> {
    let result = target.read(ReadOperation::BranchHygiene { base_ref, stale_after_days }).await?;
    expect_read!(result, BranchHygiene(report), HYGIENE_COMMAND);
    Ok(report)
}

fn parse_fresh_grace(value: &str) -> Result<Duration, String> {
    let (amount, scale) = if let Some(amount) = value.strip_suffix('s') {
        (amount, 1)
    } else if let Some(amount) = value.strip_suffix('m') {
        (amount, SECONDS_PER_MINUTE)
    } else if let Some(amount) = value.strip_suffix('h') {
        (amount, SECONDS_PER_HOUR)
    } else {
        return Err(INVALID_FRESH_GRACE.to_owned());
    };
    let amount: u64 = amount.parse().map_err(|_| INVALID_FRESH_GRACE.to_owned())?;
    let seconds = amount.checked_mul(scale).ok_or_else(|| INVALID_FRESH_GRACE.to_owned())?;
    Ok(Duration::from_secs(seconds))
}

async fn hygiene_mutation(command: HygieneCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        HygieneCommand::Classify { .. } => Err(result_mismatch(HYGIENE_COMMAND)),
        HygieneCommand::Remove { base_ref, request, yes } => {
            if !yes {
                return Err(shared_errors::Error::Validation {
                    reason: CONFIRM_REQUIRED.to_owned(),
                }
                .into());
            }
            let request: BranchRemovalRequest =
                serde_json::from_str(&request).map_err(|error| {
                    shared_errors::Error::Validation {
                        reason: format!("{INVALID_REMOVAL_REQUEST}: {error}"),
                    }
                })?;
            let result = target
                .mutate(MutationOperation::RemoveBranchAndWorktree { base_ref, request })
                .await?;
            expect_mutation!(result, RemoveBranchAndWorktree(outcome), HYGIENE_REMOVE_COMMAND);
            let mut text = format!("Removed branch {}\n", views::sanitize(&outcome.branch_name));
            if let Some(path) = &outcome.removed_worktree_path {
                text.push_str(&format!("Removed worktree {}\n", views::sanitize(path)));
            }
            text.push_str(&format!("Backup ref {}\n", views::sanitize(&outcome.backup_ref)));
            for recovery in &outcome.cleanup_recovery {
                let path = views::sanitize(&recovery.path);
                text.push_str(&match &recovery.detail {
                    Some(detail) => {
                        format!("Needs attention {path}: {}\n", views::sanitize(detail))
                    }
                    None => format!("Needs attention {path}\n"),
                });
            }
            Output::new(HYGIENE_REMOVE_COMMAND, &outcome, text)
        }
        HygieneCommand::Undo { branch_name, yes } => {
            if !yes {
                return Err(shared_errors::Error::Validation {
                    reason: CONFIRM_REQUIRED.to_owned(),
                }
                .into());
            }
            let result =
                target.mutate(MutationOperation::UndoBranchRemoval { branch_name }).await?;
            expect_mutation!(result, UndoBranchRemoval(outcome), HYGIENE_UNDO_COMMAND);
            let text = format!(
                "Restored branch {} at {}\n",
                views::sanitize(&outcome.branch_name),
                views::sanitize(&outcome.restored_tip_oid)
            );
            Output::new(HYGIENE_UNDO_COMMAND, &outcome, text)
        }
    }
}

fn lease_blocker(
    failed: &workspace_runtime::branch_hygiene::BranchCleanupFailure<Failure>,
) -> Option<String> {
    match &failed.error {
        Failure::Local(shared_errors::Error::WorktreeOccupiedByAgent { .. }) => {
            Some(failed.error.message())
        }
        Failure::Local(
            shared_errors::Error::RepositoryLeaseBusy { .. }
            | shared_errors::Error::RepositoryScopeBusy,
        ) => Some(BLOCKER_REPOSITORY_MUTATION_LEASE.to_owned()),
        Failure::Local(shared_errors::Error::WorktreeLockedByAgent { .. }) => {
            Some(BLOCKER_WORKTREE_LOCKED.to_owned())
        }
        _ => None,
    }
}

pub fn cleanup_failure_worktree_path(
    failed: &workspace_runtime::branch_hygiene::BranchCleanupFailure<Failure>,
    worktrees: Option<&[shared_types::Worktree]>,
) -> Option<String> {
    cleanup_error_worktree_path(&failed.error)
        .map(str::to_owned)
        .or_else(|| failed.worktree_path.clone())
        .or_else(|| {
            worktrees?
                .iter()
                .find(|worktree| worktree.branch_name.as_deref() == Some(&failed.branch_name))
                .map(|worktree| worktree.path.clone())
        })
}

fn cleanup_error_worktree_path(failure: &Failure) -> Option<&str> {
    let error = match failure {
        Failure::Local(error) => error,
        Failure::LocalWithWarning { error, .. } | Failure::GitProcess { error, .. } => {
            error.as_ref()
        }
        Failure::Settlement { primary, .. } => return cleanup_error_worktree_path(primary),
        Failure::PartialActions { source, .. }
        | Failure::MicroVmRefused { source, .. }
        | Failure::PushUpstream { source } => return cleanup_error_worktree_path(source),
        _ => return None,
    };
    match error {
        shared_errors::Error::WorktreeRemoveIgnored { worktree_path, .. }
        | shared_errors::Error::WorktreeRemoveDirty { worktree_path }
        | shared_errors::Error::WorktreeRemoveDirtyCounts { worktree_path, .. }
        | shared_errors::Error::WorktreeRemoveLocked { worktree_path }
        | shared_errors::Error::WorktreeRemoveSymlink { worktree_path }
        | shared_errors::Error::WorktreeNotAWorkingTree { worktree_path }
        | shared_errors::Error::WorktreePathRegistered { worktree_path, .. }
        | shared_errors::Error::WorktreeRemovalPartiallySucceeded { worktree_path, .. }
        | shared_errors::Error::WorktreeBranchCheckedOut { worktree_path, .. } => {
            Some(worktree_path)
        }
        _ => None,
    }
}

async fn cleanup_branches(
    target: &Target,
    base_ref: String,
    stale_after_days: u32,
    dry_run: bool,
    include_ignored: bool,
    fresh_grace: Duration,
) -> Result<Output, Failure> {
    let leases = target.repository_leases().await?;
    if leases.iter().any(|lease| {
        matches!(lease.status, AgentLeaseStatus::OwnerClosed | AgentLeaseStatus::Expired)
    }) {
        return Err(shared_errors::Error::AgentLeaseOwnerStale.into());
    }
    let leased_paths = leases.into_iter().map(|lease| lease.worktree_path).collect::<HashSet<_>>();
    let prepared = target
        .read(ReadOperation::PrepareBranchCleanup {
            base_ref,
            stale_after_days,
            include_ignored,
            fresh_grace,
            leased_paths: leased_paths.clone(),
            dry_run,
        })
        .await?;
    expect_read!(prepared, PrepareBranchCleanup(preparation), HYGIENE_COMMAND);
    let removals = preparation
        .decisions
        .iter()
        .filter(|decision| matches!(decision, BranchCleanupDecision::Remove { .. }))
        .count();
    let interactive = std::io::stderr().is_terminal();
    let mut started = 0;
    let run = workspace_runtime::branch_hygiene::execute_prepared_cleanup(
        &preparation,
        dry_run,
        include_ignored,
        |operation| {
            started += 1;
            if interactive && let MutationOperation::CleanupBranch { candidate, .. } = &operation {
                eprintln!("{CLEANUP_PROGRESS} {started}/{removals}: {}", candidate.branch_name);
            }
            async move {
                match target.mutate(operation).await? {
                    MutationResult::CleanupBranch(outcome) => Ok(outcome),
                    _ => Err(result_mismatch(HYGIENE_COMMAND)),
                }
            }
        },
    )
    .await;
    let leased_worktrees = preparation
        .report
        .entries
        .iter()
        .filter_map(|entry| {
            entry
                .worktrees
                .iter()
                .find(|worktree| leased_paths.contains(&worktree.path))
                .map(|worktree| (entry.branch_name.clone(), worktree.path.clone()))
        })
        .collect::<std::collections::HashMap<_, _>>();
    let mut busy_failures = Vec::new();
    let mut run_failures = Vec::new();
    for failed in run.failures {
        match lease_blocker(&failed) {
            Some(blocker) => busy_failures.push((failed, blocker)),
            None => run_failures.push(failed),
        }
    }
    let mut first_busy = None;
    let mut busy = Vec::new();
    for (failed, blocker) in busy_failures {
        busy.push(CleanupSkip {
            branch_name: failed.branch_name,
            code: workspace_runtime::branch_hygiene::BranchCleanupSkipReason::Busy.code(),
            reason: workspace_runtime::branch_hygiene::BranchCleanupSkipReason::Busy.to_string(),
            skip_reason: workspace_runtime::branch_hygiene::BranchCleanupSkipReason::Busy,
            ignored_paths: None,
            worktree_path: failed.worktree_path,
            blocker: Some(blocker),
        });
        if first_busy.is_none() {
            first_busy = Some(failed.error);
        }
    }
    let branches = if run_failures.is_empty() {
        None
    } else {
        Some(target.read(ReadOperation::BranchRefs {}).await)
    };
    let worktrees = if run_failures.is_empty() {
        None
    } else {
        Some(target.read(ReadOperation::Worktrees {}).await)
    };
    let mut first_error = None;
    let mut failures = Vec::new();
    for failed in run_failures {
        let mut state_errors = Vec::new();
        let branch_present = match &branches {
            Some(Ok(ReadResult::Branches(branches))) => Some(branches.iter().any(|branch| {
                matches!(branch.kind, shared_types::RefKind::LocalBranch)
                    && branch.name == failed.branch_name
            })),
            Some(Ok(_)) => {
                state_errors.push(result_mismatch(HYGIENE_COMMAND).message());
                None
            }
            Some(Err(error)) => {
                state_errors.push(error.message());
                None
            }
            None => None,
        };
        let failed_worktree_path = cleanup_failure_worktree_path(
            &failed,
            match &worktrees {
                Some(Ok(ReadResult::Worktrees(worktrees))) => Some(worktrees),
                _ => None,
            },
        );
        let (worktree_registered, worktree_exists) = match (&worktrees, &failed_worktree_path) {
            (Some(Ok(ReadResult::Worktrees(worktrees))), Some(path)) => {
                match worktrees.iter().find(|worktree| worktree.path == *path) {
                    Some(worktree) => {
                        let exists = match worktree.unavailable_reason {
                            None => Some(true),
                            Some(shared_types::WorktreeUnavailableReason::Missing) => Some(false),
                            Some(_) => None,
                        };
                        (Some(true), exists)
                    }
                    None => (Some(false), None),
                }
            }
            (Some(Ok(_)), Some(_)) => {
                state_errors.push(result_mismatch(HYGIENE_COMMAND).message());
                (None, None)
            }
            (Some(Err(error)), Some(_)) => {
                state_errors.push(error.message());
                (None, None)
            }
            (_, None) => (None, None),
            (None, Some(_)) => (None, None),
        };
        failures.push(CleanupFailure {
            branch_name: failed.branch_name,
            worktree_path: failed_worktree_path,
            branch_present,
            worktree_registered,
            worktree_exists,
            state_error: if state_errors.is_empty() { None } else { Some(state_errors.join("; ")) },
            cause: failed.error.message(),
        });
        if first_error.is_none() {
            first_error = Some(failed.error);
        }
    }
    let report = &preparation.report;
    let post_report = if dry_run {
        Ok(report.clone())
    } else {
        hygiene_report(
            target,
            report.base_ref.clone(),
            workspace_runtime::branch_hygiene::DEFAULT_STALE_AFTER_DAYS,
        )
        .await
    };
    let (post_report, report_error) = match post_report {
        Ok(report) => (Some(report), None),
        Err(error) => (None, Some(error)),
    };
    let mut result = HygieneCleanupResult::from_actions(
        report,
        post_report,
        report_error.as_ref().map(Failure::message),
        run.actions,
        run.cleanup_recovery,
        failures,
        &run.worktree_logical_bytes,
    )
    .with_leased_skips(&leased_worktrees, busy);
    result.measurement_errors = preparation.measurement_errors;
    let text = result.text();
    let output = Output::new(HYGIENE_COMMAND, &result, text)?;
    let output = match (first_error.is_some(), first_busy.is_some()) {
        (true, _) => {
            output.with_exit_status(crate::reply::exit_code(shared_errors::ErrorClass::Internal))
        }
        (false, true) if result.counts.removed == 0 => {
            output.with_exit_status(crate::reply::exit_code(shared_errors::ErrorClass::Busy))
        }
        (false, true) => output.with_exit_status(crate::reply::EXIT_PARTIAL_BUSY),
        (false, false) => output,
    };
    match (first_error.or(first_busy), report_error) {
        (Some(error), Some(report_error)) => {
            Ok(output.with_partial_failure(report_error).with_partial_failure(error))
        }
        (Some(error), None) | (None, Some(error)) => Ok(output.with_partial_failure(error)),
        (None, None) => Ok(output),
    }
}

async fn list(target: &Target, contains: Option<String>) -> Result<Output, Failure> {
    let operation = match contains {
        Some(revision) => ReadOperation::BranchesContaining { revision },
        None => ReadOperation::Branches {},
    };
    let result = target.read(operation).await?;
    expect_read!(&result, Branches(branches), LIST_COMMAND);
    Output::new(LIST_COMMAND, &result, views::branches(branches))
}

async fn list_contained(target: &Target) -> Result<Output, Failure> {
    let branches = target
        .read(ReadOperation::BranchRemoteContainment {})
        .await?
        .into_branch_remote_containment()?;
    Output::new(LIST_CONTAINED_COMMAND, &branches, views::branch_containment(&branches))
}

async fn create(
    target: &Target,
    name: String,
    start_point: String,
    checkout: bool,
) -> Result<Output, Failure> {
    let request = BranchCreateRequest { branch_name: name.clone(), start_point };
    let result = target.mutate(MutationOperation::CreateBranch { request }).await?;
    expect_mutation!(&result, CreateBranch(()), CREATE_COMMAND);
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
    let request = BranchDeleteRequest { branch_name: name.clone(), force, expected_tip_oid: None };
    let result = target.mutate(MutationOperation::DeleteBranch { request }).await?;
    expect_mutation!(&result, DeleteBranch(()), DELETE_COMMAND);
    Output::new(DELETE_COMMAND, &result, views::branch_deleted(&name))
}

async fn rename(target: &Target, old_name: String, new_name: String) -> Result<Output, Failure> {
    let request = BranchRenameRequest { current_name: old_name, new_name: new_name.clone() };
    let result = target.mutate(MutationOperation::RenameBranch { request }).await?;
    expect_mutation!(&result, RenameBranch(()), RENAME_COMMAND);
    Output::new(RENAME_COMMAND, &result, views::branch_renamed(&new_name))
}

async fn set_upstream(target: &Target, name: String, upstream: String) -> Result<Output, Failure> {
    let request = BranchUpstreamRequest { branch_name: name.clone(), upstream_ref: upstream };
    let result = target.mutate(MutationOperation::SetBranchUpstream { request }).await?;
    expect_mutation!(&result, SetBranchUpstream(()), UPSTREAM_COMMAND);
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
    expect_mutation!(&result, FastForwardBranch(outcome), FAST_FORWARD_COMMAND);
    Output::new(FAST_FORWARD_COMMAND, &result, views::branch_fast_forwarded(outcome))
}
