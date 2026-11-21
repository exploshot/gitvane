use serde::Serialize;
use shared_types::{
    AgentWorktreeLease, BranchRef, RefKind, WorkingTreeStatus, Worktree, WorktreeStateRead,
    WorktreeUnavailableReason,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeOverview {
    pub path: String,
    pub branch_name: Option<String>,
    pub dirty: Option<bool>,
    pub upstream: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub agent: Option<AgentWorktreeLease>,
    pub locked: bool,
    pub prunable: bool,
    pub unavailable_reason: Option<WorktreeUnavailableReason>,
    pub error: Option<String>,
}

pub fn summarize_worktrees(
    worktrees: Vec<Worktree>,
    states: Vec<WorktreeStateRead>,
    branches: &[BranchRef],
    leases: Vec<AgentWorktreeLease>,
) -> Vec<WorktreeOverview> {
    let states: HashMap<String, WorktreeStateRead> =
        states.into_iter().map(|state| (state.path.clone(), state)).collect();
    let local_branches: HashMap<&str, &BranchRef> = branches
        .iter()
        .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
        .map(|branch| (branch.name.as_str(), branch))
        .collect();
    let mut leases: HashMap<String, AgentWorktreeLease> =
        leases.into_iter().map(|lease| (lease.worktree_path.clone(), lease)).collect();
    worktrees
        .into_iter()
        .map(|worktree| {
            let state = states.get(&worktree.path);
            let branch = worktree
                .branch_name
                .as_deref()
                .and_then(|name| local_branches.get(name))
                .filter(|branch| branch.upstream.is_some());
            WorktreeOverview {
                dirty: state.and_then(|read| read.state.as_ref()).map(|state| {
                    state.status.entries.iter().any(|entry| {
                        !matches!(
                            (entry.index_status, entry.worktree_status),
                            (WorkingTreeStatus::Unmodified, WorkingTreeStatus::Unmodified)
                                | (WorkingTreeStatus::Ignored, WorkingTreeStatus::Ignored)
                        )
                    })
                }),
                upstream: branch.and_then(|branch| branch.upstream.clone()),
                ahead: branch.map(|branch| branch.ahead),
                behind: branch.map(|branch| branch.behind),
                agent: leases.remove(&worktree.path),
                error: state.and_then(|read| read.error.clone()),
                path: worktree.path,
                branch_name: worktree.branch_name,
                locked: worktree.locked,
                prunable: worktree.prunable,
                unavailable_reason: worktree.unavailable_reason,
            }
        })
        .collect()
}
