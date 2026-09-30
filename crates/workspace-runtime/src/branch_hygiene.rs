use crate::mutations::MutationOperation;
use shared_errors::Result as SharedResult;
use shared_types::{
    BranchDeleteRequest, BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict,
    BranchWorktreeCleanliness,
};
use std::future::Future;

const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchPruneDecision {
    Remove { branch_name: String, worktree_path: Option<String> },
    Skip { branch_name: String, reason: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchPruneAction {
    Skip { branch_name: String, reason: &'static str },
    WouldRemoveWorktree { worktree_path: String },
    WouldRemoveBranch { branch_name: String },
    RemovedWorktree { worktree_path: String },
    RemovedBranch { branch_name: String },
}

pub fn classify(repo_path: &str, base_ref: &str) -> SharedResult<BranchHygieneReport> {
    let mut report = git_engine::classify_local_branches(
        repo_path,
        base_ref,
        git_engine::BranchHygieneLimits::standard(),
    )?;
    for entry in &mut report.entries {
        entry.worktree_path = entry.worktree.as_ref().map(|worktree| worktree.path.clone());
        entry.worktree_dirty =
            entry.worktree.as_ref().and_then(|worktree| match worktree.cleanliness {
                BranchWorktreeCleanliness::Clean => Some(false),
                BranchWorktreeCleanliness::Dirty => Some(true),
                BranchWorktreeCleanliness::Unavailable => None,
            });
    }
    Ok(report)
}

pub fn prune_plan(report: &BranchHygieneReport) -> Vec<BranchPruneDecision> {
    let mut decisions: Vec<_> = report
        .entries
        .iter()
        .filter(|entry| is_removable_verdict(&entry.verdict))
        .map(|entry| prune_decision(entry, &report.base_ref_name))
        .collect();
    if let Some(base_branch) = report.base_ref_name.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        if !report.entries.iter().any(|entry| entry.branch_name == base_branch) {
            decisions.push(BranchPruneDecision::Skip {
                branch_name: base_branch.to_owned(),
                reason: "base",
            });
        }
    }
    decisions
}

pub async fn execute_prune<F, Fut, E>(
    report: &BranchHygieneReport,
    dry_run: bool,
    mut mutate: F,
) -> std::result::Result<Vec<BranchPruneAction>, E>
where
    F: FnMut(MutationOperation) -> Fut,
    Fut: Future<Output = std::result::Result<(), E>>,
{
    let mut actions = Vec::new();
    for decision in prune_plan(report) {
        match decision {
            BranchPruneDecision::Skip { branch_name, reason } => {
                actions.push(BranchPruneAction::Skip { branch_name, reason });
            }
            BranchPruneDecision::Remove { branch_name, worktree_path } => {
                if dry_run {
                    if let Some(path) = worktree_path {
                        actions
                            .push(BranchPruneAction::WouldRemoveWorktree { worktree_path: path });
                    }
                    actions.push(BranchPruneAction::WouldRemoveBranch { branch_name });
                    continue;
                }
                if let Some(path) = worktree_path {
                    mutate(MutationOperation::RemoveWorktree {
                        worktree_path: path.clone(),
                        force: 0,
                    })
                    .await?;
                    actions.push(BranchPruneAction::RemovedWorktree { worktree_path: path });
                }
                mutate(MutationOperation::DeleteBranch {
                    request: BranchDeleteRequest { branch_name: branch_name.clone(), force: true },
                })
                .await?;
                actions.push(BranchPruneAction::RemovedBranch { branch_name });
            }
        }
    }
    Ok(actions)
}

fn prune_decision(entry: &BranchHygieneEntry, base_ref_name: &str) -> BranchPruneDecision {
    let reason = if entry.is_head {
        Some("HEAD")
    } else if format!("{LOCAL_BRANCH_REF_PREFIX}{}", entry.branch_name) == base_ref_name {
        Some("base")
    } else {
        match &entry.worktree {
            Some(worktree) if worktree.locked => Some("locked"),
            Some(worktree) if worktree.cleanliness == BranchWorktreeCleanliness::Dirty => {
                Some("dirty")
            }
            Some(worktree) if worktree.cleanliness == BranchWorktreeCleanliness::Unavailable => {
                Some("status unavailable")
            }
            _ => None,
        }
    };
    match reason {
        Some(reason) => {
            BranchPruneDecision::Skip { branch_name: entry.branch_name.clone(), reason }
        }
        None => BranchPruneDecision::Remove {
            branch_name: entry.branch_name.clone(),
            worktree_path: entry.worktree.as_ref().map(|worktree| worktree.path.clone()),
        },
    }
}

fn is_removable_verdict(verdict: &BranchHygieneVerdict) -> bool {
    matches!(verdict, BranchHygieneVerdict::Landed { .. } | BranchHygieneVerdict::Superseded { .. })
}
