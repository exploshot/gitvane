use std::time::Duration;

use shared_types::companion::CompanionCapability;

pub const COMPANION_LIST_SEPARATOR: &str = "\n";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionGroup {
    Repository,
    PullRequests,
    Issues,
    Agents,
}

impl PermissionGroup {
    pub const ALL: [Self; 4] = [Self::Repository, Self::PullRequests, Self::Agents, Self::Issues];

    pub fn title(self) -> &'static str {
        match self {
            Self::Repository => "Repository",
            Self::PullRequests => super::COMPANION_TITLE_PULL_REQUESTS.as_str(),
            Self::Issues => "Issues",
            Self::Agents => "Agents",
        }
    }
}

pub struct Permission {
    pub group: PermissionGroup,
    pub order: u8,
    pub title: &'static str,
}

fn permission(group: PermissionGroup, order: u8, title: &'static str) -> Permission {
    Permission { group, order, title }
}

pub fn companion_permission(capability: CompanionCapability) -> Permission {
    use PermissionGroup::{Agents, Issues, PullRequests, Repository};
    match capability {
        CompanionCapability::SubmitReviews => {
            permission(PullRequests, 0, super::COMPANION_PERMISSION_REVIEWS_SUBMIT.as_str())
        }
        CompanionCapability::WriteReviews => {
            permission(PullRequests, 1, super::COMPANION_PERMISSION_REVIEWS_WRITE.as_str())
        }
        CompanionCapability::ManagePullRequests => {
            permission(PullRequests, 2, super::COMPANION_PERMISSION_PR_MANAGE.as_str())
        }
        CompanionCapability::MergePullRequests => {
            permission(PullRequests, 3, super::COMPANION_PERMISSION_PR_MERGE.as_str())
        }
        CompanionCapability::ChangeRepository => {
            permission(Repository, 0, super::COMPANION_PERMISSION_REPO_CHANGE.as_str())
        }
        CompanionCapability::SyncRepository => {
            permission(Repository, 1, super::COMPANION_PERMISSION_REPO_SYNC.as_str())
        }
        CompanionCapability::RewriteRepository => {
            permission(Repository, 2, super::COMPANION_PERMISSION_REPO_REWRITE.as_str())
        }
        CompanionCapability::OverwriteRemote => {
            permission(Repository, 3, super::COMPANION_PERMISSION_REPO_OVERWRITE.as_str())
        }
        CompanionCapability::StartAgents => {
            permission(Agents, 5, super::COMPANION_PERMISSION_AGENTS_START.as_str())
        }
        CompanionCapability::WriteIssues => {
            permission(Issues, 0, super::COMPANION_PERMISSION_ISSUES_WRITE.as_str())
        }
        CompanionCapability::DecideApprovals => {
            permission(Agents, 0, super::COMPANION_PERMISSION_FLOW_APPROVALS.as_str())
        }
        CompanionCapability::DecideToolCalls => {
            permission(Agents, 1, super::COMPANION_PERMISSION_TOOL_CALLS.as_str())
        }
        CompanionCapability::ReadToolOutput => {
            permission(Agents, 2, super::COMPANION_PERMISSION_TOOL_RESULTS.as_str())
        }
        CompanionCapability::SteerRuns => {
            permission(Agents, 3, super::COMPANION_PERMISSION_INSTRUCTIONS.as_str())
        }
        CompanionCapability::CancelRuns => {
            permission(Agents, 4, super::COMPANION_PERMISSION_CANCEL_RUNS.as_str())
        }
    }
}

pub fn companion_action_title(
    capability: CompanionCapability,
    approve: Option<bool>,
) -> &'static str {
    match (capability, approve) {
        (CompanionCapability::DecideApprovals, Some(false)) => {
            super::COMPANION_ACTION_TITLE_REJECT_FLOW.as_str()
        }
        (CompanionCapability::DecideApprovals, _) => {
            super::COMPANION_ACTION_TITLE_APPROVE_FLOW.as_str()
        }
        (CompanionCapability::CancelRuns, _) => super::COMPANION_ACTION_TITLE_CANCEL_RUN.as_str(),
        (CompanionCapability::SteerRuns, _) => {
            super::COMPANION_ACTION_TITLE_INSTRUCT_AGENT.as_str()
        }
        (CompanionCapability::SubmitReviews, Some(false)) => {
            super::COMPANION_ACTION_TITLE_REQUEST_CHANGES.as_str()
        }
        (CompanionCapability::SubmitReviews, _) => {
            super::COMPANION_ACTION_TITLE_APPROVE_PULL_REQUEST.as_str()
        }
        (CompanionCapability::WriteReviews, _) => {
            super::COMPANION_ACTION_TITLE_WRITE_REVIEW_COMMENT.as_str()
        }
        (CompanionCapability::ManagePullRequests, _) => {
            super::COMPANION_ACTION_TITLE_CHANGE_PULL_REQUEST.as_str()
        }
        (CompanionCapability::MergePullRequests, _) => {
            super::COMPANION_ACTION_TITLE_MERGE_PULL_REQUEST.as_str()
        }
        (CompanionCapability::WriteIssues, _) => {
            super::COMPANION_ACTION_TITLE_CHANGE_ISSUE.as_str()
        }
        (CompanionCapability::ChangeRepository, _) => {
            super::COMPANION_ACTION_TITLE_CHANGE_REPOSITORY.as_str()
        }
        (CompanionCapability::SyncRepository, _) => super::COMPANION_ACTION_TITLE_SYNC.as_str(),
        (CompanionCapability::RewriteRepository, _) => {
            super::COMPANION_ACTION_TITLE_REWRITE.as_str()
        }
        (CompanionCapability::OverwriteRemote, _) => {
            super::COMPANION_ACTION_TITLE_OVERWRITE.as_str()
        }
        (CompanionCapability::ReadToolOutput, _) => {
            super::COMPANION_ACTION_TITLE_READ_TOOL_RESULTS.as_str()
        }
        (CompanionCapability::StartAgents, _) => {
            super::COMPANION_ACTION_TITLE_START_STOP_AGENTS.as_str()
        }
        (CompanionCapability::DecideToolCalls, Some(false)) => {
            super::COMPANION_ACTION_TITLE_DENY_TOOL_CALL.as_str()
        }
        (CompanionCapability::DecideToolCalls, _) => {
            super::COMPANION_ACTION_TITLE_ALLOW_TOOL_CALL.as_str()
        }
    }
}

pub fn companion_subject(name: &str, fingerprint: &str) -> String {
    super::companion_subject_line(format!("{name:?}"), companion_fingerprint_label(fingerprint))
}

pub fn companion_fingerprint_label(fingerprint: &str) -> String {
    fingerprint
        .chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn companion_expires_in(remaining: Duration) -> String {
    let total = remaining.as_secs();
    super::companion_expires(format!("{}:{:02}", total / 60, total % 60))
}

pub fn companion_relay(url: &str, connected: bool) -> String {
    if connected {
        super::companion_relay_connected(url)
    } else {
        super::companion_relay_disconnected(url)
    }
}

pub fn companion_share(held: usize, all: usize) -> String {
    super::companion_share_line(held, all)
}

pub fn companion_permission_count(held: usize, all: usize) -> String {
    super::companion_allowed_count(held, all)
}
