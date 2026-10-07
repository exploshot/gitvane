use crate::mutations::MutationOperation;
use git_engine::{BranchCleanupCondition, MergeCleanupCandidate};
use shared_errors::Error;
use shared_errors::Result as SharedResult;
use shared_types::{
    BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict, BranchRemovalOutcome,
    BranchRemovalRequest, BranchRemovalUndo, BranchWorktreeCleanliness, MergeCleanup,
};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::Path;

const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
const MEASURE_OPERATION: &str = "measure_worktree_bytes";
const WORKTREE_SIZE_OVERFLOW: &str = "worktree byte count exceeds u64";

pub fn worktree_logical_bytes(path: &Path) -> SharedResult<u64> {
    let mut pending = vec![path.to_path_buf()];
    let mut bytes = 0_u64;
    while let Some(current) = pending.pop() {
        let metadata = match std::fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(Error::Worktree {
                    operation: MEASURE_OPERATION,
                    detail: format!("{}: {error}", current.display()),
                });
            }
        };
        if metadata.is_dir() {
            for entry in std::fs::read_dir(&current).map_err(|error| Error::Worktree {
                operation: MEASURE_OPERATION,
                detail: format!("{}: {error}", current.display()),
            })? {
                let entry = entry.map_err(|error| Error::Worktree {
                    operation: MEASURE_OPERATION,
                    detail: format!("{}: {error}", current.display()),
                })?;
                pending.push(entry.path());
            }
        } else {
            bytes = bytes.checked_add(metadata.len()).ok_or_else(|| Error::Worktree {
                operation: MEASURE_OPERATION,
                detail: WORKTREE_SIZE_OVERFLOW.to_owned(),
            })?;
        }
    }
    Ok(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchCleanupSkipReason {
    Head,
    Base,
    MainWorktree,
    CurrentWorktree,
    Locked,
    Dirty,
    Ignored(Vec<String>),
    MeasurementUnavailable(String),
    StatusUnavailable,
    MultipleWorktrees,
    TipUnavailable,
    Refused(String),
}

impl fmt::Display for BranchCleanupSkipReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            Self::Head => "HEAD",
            Self::Base => "base",
            Self::MainWorktree => "main worktree",
            Self::CurrentWorktree => "current worktree",
            Self::Locked => "locked",
            Self::Dirty => "dirty",
            Self::Ignored(_) => "ignored",
            Self::MeasurementUnavailable(_) => "measurement unavailable",
            Self::StatusUnavailable => "status unavailable",
            Self::MultipleWorktrees => "multiple worktrees",
            Self::TipUnavailable => "tip unavailable",
            Self::Refused(reason) => reason,
        };
        formatter.write_str(reason)
    }
}

impl BranchCleanupSkipReason {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Base => "base",
            Self::MainWorktree => "mainWorktree",
            Self::CurrentWorktree => "currentWorktree",
            Self::Locked => "locked",
            Self::Dirty => "dirty",
            Self::Ignored(_) => "ignoredContent",
            Self::MeasurementUnavailable(_) => "measurementUnavailable",
            Self::StatusUnavailable => "statusUnavailable",
            Self::MultipleWorktrees => "multipleWorktrees",
            Self::TipUnavailable => "tipUnavailable",
            Self::Refused(_) => "refused",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchCleanupDecision {
    Remove {
        branch_name: String,
        tip_oid: String,
        verdict: Box<BranchHygieneVerdict>,
        worktree_path: Option<String>,
    },
    Skip {
        branch_name: String,
        reason: BranchCleanupSkipReason,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchCleanupAction {
    Skip { branch_name: String, reason: BranchCleanupSkipReason },
    WouldRemoveWorktree { worktree_path: String },
    WouldRemoveBranch { branch_name: String },
    RemovedWorktree { worktree_path: String },
    RemovedBranch { branch_name: String },
}

pub struct BranchCleanupRun<E> {
    pub actions: Vec<BranchCleanupAction>,
    pub worktree_logical_bytes: HashMap<String, u64>,
    pub error: Option<E>,
}

pub fn classify(repo_path: &str, base_ref: &str) -> SharedResult<BranchHygieneReport> {
    git_engine::classify_local_branches(
        repo_path,
        base_ref,
        git_engine::BranchHygieneLimits::standard(),
    )
}

pub fn remove(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
) -> SharedResult<BranchRemovalOutcome> {
    git_engine::remove_branch_and_worktree(repo_path, base_ref, request)
}

pub fn undo(repo_path: &str, branch_name: &str) -> SharedResult<BranchRemovalUndo> {
    git_engine::undo_branch_removal(repo_path, branch_name)
}

pub fn cleanup_plan(
    report: &BranchHygieneReport,
    include_ignored: bool,
) -> Vec<BranchCleanupDecision> {
    let mut decisions: Vec<_> = report
        .entries
        .iter()
        .filter(|entry| is_removable_verdict(&entry.verdict))
        .map(|entry| cleanup_decision(entry, &report.base_ref_name, include_ignored))
        .collect();
    if let Some(base_branch) = report.base_ref_name.strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        && !report.entries.iter().any(|entry| entry.branch_name == base_branch)
    {
        decisions.push(BranchCleanupDecision::Skip {
            branch_name: base_branch.to_owned(),
            reason: BranchCleanupSkipReason::Base,
        });
    }
    decisions
}

pub async fn execute_cleanup<F, Fut, E, R, M>(
    report: &BranchHygieneReport,
    dry_run: bool,
    include_ignored: bool,
    mut measure: M,
    mut mutate: F,
    refusal_reason: R,
) -> BranchCleanupRun<E>
where
    F: FnMut(MutationOperation) -> Fut,
    Fut: Future<Output = std::result::Result<MergeCleanup, E>>,
    R: Fn(&E) -> Option<BranchCleanupSkipReason>,
    M: FnMut(&Path) -> SharedResult<u64>,
{
    let mut actions = Vec::new();
    let mut worktree_logical_bytes = HashMap::new();
    for decision in cleanup_plan(report, include_ignored) {
        match decision {
            BranchCleanupDecision::Skip { branch_name, reason } => {
                actions.push(BranchCleanupAction::Skip { branch_name, reason });
            }
            BranchCleanupDecision::Remove { branch_name, tip_oid, verdict, worktree_path } => {
                if dry_run {
                    if let Some(path) = worktree_path {
                        actions
                            .push(BranchCleanupAction::WouldRemoveWorktree { worktree_path: path });
                    }
                    actions.push(BranchCleanupAction::WouldRemoveBranch { branch_name });
                    continue;
                }
                if let Some(path) = &worktree_path {
                    match measure(Path::new(path)) {
                        Ok(bytes) => {
                            worktree_logical_bytes.insert(path.clone(), bytes);
                        }
                        Err(error) => {
                            actions.push(BranchCleanupAction::Skip {
                                branch_name,
                                reason: BranchCleanupSkipReason::MeasurementUnavailable(
                                    error.to_string(),
                                ),
                            });
                            continue;
                        }
                    }
                }
                let operation = MutationOperation::CleanupBranch {
                    candidate: MergeCleanupCandidate { branch_name: branch_name.clone(), tip_oid },
                    condition: BranchCleanupCondition::Hygiene {
                        base_ref: report.base_ref.clone(),
                        base_tip_oid: report.base_tip_oid.clone(),
                        verdict,
                        include_ignored,
                    },
                };
                match mutate(operation).await {
                    Ok(outcome) => {
                        if let Some(path) = outcome.worktree_removed {
                            actions
                                .push(BranchCleanupAction::RemovedWorktree { worktree_path: path });
                        }
                        if outcome.branch_deleted {
                            actions.push(BranchCleanupAction::RemovedBranch { branch_name });
                        }
                    }
                    Err(error) => {
                        if let Some(mut reason) = refusal_reason(&error) {
                            if matches!(reason, BranchCleanupSkipReason::Ignored(_))
                                && let Some(path) = &worktree_path
                            {
                                reason = match git_engine::ignored_worktree_top_level_paths(path) {
                                    Ok(paths) => BranchCleanupSkipReason::Ignored(paths),
                                    Err(_) => BranchCleanupSkipReason::StatusUnavailable,
                                };
                            }
                            actions.push(BranchCleanupAction::Skip { branch_name, reason });
                        } else {
                            return BranchCleanupRun {
                                actions,
                                worktree_logical_bytes,
                                error: Some(error),
                            };
                        }
                    }
                }
            }
        }
    }
    BranchCleanupRun { actions, worktree_logical_bytes, error: None }
}

fn cleanup_decision(
    entry: &BranchHygieneEntry,
    base_ref_name: &str,
    include_ignored: bool,
) -> BranchCleanupDecision {
    let ignored_worktree = entry.worktrees.iter().find(|worktree| {
        !include_ignored && worktree.cleanliness == BranchWorktreeCleanliness::Ignored
    });
    let reason = if entry.is_head {
        Some(BranchCleanupSkipReason::Head)
    } else if format!("{LOCAL_BRANCH_REF_PREFIX}{}", entry.branch_name) == base_ref_name {
        Some(BranchCleanupSkipReason::Base)
    } else if entry.worktrees.iter().any(|worktree| worktree.is_main) {
        Some(BranchCleanupSkipReason::MainWorktree)
    } else if entry.worktrees.iter().any(|worktree| worktree.is_current) {
        Some(BranchCleanupSkipReason::CurrentWorktree)
    } else if entry.worktrees.iter().any(|worktree| worktree.locked) {
        Some(BranchCleanupSkipReason::Locked)
    } else if entry
        .worktrees
        .iter()
        .any(|worktree| worktree.cleanliness == BranchWorktreeCleanliness::Dirty)
    {
        Some(BranchCleanupSkipReason::Dirty)
    } else if let Some(worktree) = ignored_worktree {
        Some(match git_engine::ignored_worktree_top_level_paths(&worktree.path) {
            Ok(paths) => BranchCleanupSkipReason::Ignored(paths),
            Err(_) => BranchCleanupSkipReason::StatusUnavailable,
        })
    } else if entry.worktrees.iter().any(|worktree| {
        worktree.cleanliness == BranchWorktreeCleanliness::Unavailable && !worktree.prunable
    }) {
        Some(BranchCleanupSkipReason::StatusUnavailable)
    } else if entry.worktrees.len() > 1 {
        Some(BranchCleanupSkipReason::MultipleWorktrees)
    } else if entry.tip_oid.is_none() {
        Some(BranchCleanupSkipReason::TipUnavailable)
    } else {
        None
    };
    if let Some(reason) = reason {
        return BranchCleanupDecision::Skip { branch_name: entry.branch_name.clone(), reason };
    }
    match &entry.tip_oid {
        Some(tip_oid) => BranchCleanupDecision::Remove {
            branch_name: entry.branch_name.clone(),
            tip_oid: tip_oid.clone(),
            verdict: Box::new(entry.verdict.clone()),
            worktree_path: entry.worktrees.first().map(|worktree| worktree.path.clone()),
        },
        None => BranchCleanupDecision::Skip {
            branch_name: entry.branch_name.clone(),
            reason: BranchCleanupSkipReason::TipUnavailable,
        },
    }
}

fn is_removable_verdict(verdict: &BranchHygieneVerdict) -> bool {
    matches!(verdict, BranchHygieneVerdict::Landed { .. } | BranchHygieneVerdict::Superseded { .. })
}
