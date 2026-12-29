use std::time::Duration;

use shared_types::companion::CompanionCapability;

pub const COMPANION_UNAVAILABLE: &str = "The companion is unavailable";
pub const COMPANION_PAIR_TITLE: &str = "Pair a companion";
pub const COMPANION_PAIR: &str = "Show pairing code";
pub const COMPANION_SCAN_HINT: &str = "Scan with the GitVane companion app.";
pub const COMPANION_CONFIRM_TITLE: &str = "Confirm the new companion";
pub const COMPANION_CONFIRM_HINT: &str =
    "Confirm only if the companion shows the same fingerprint. Until then it cannot read anything.";
pub const COMPANION_CONFIRM: &str = "Confirm companion";
pub const COMPANION_DECLINE: &str = "Reject";
pub const COMPANION_FINGERPRINT: &str = "Fingerprint";
pub const COMPANION_GIVEN_NAME: &str = "Name given by the companion";
pub const COMPANION_ACTION_STARTED: &str = "not finished";
pub const COMPANION_ACTION_DONE: &str = "done";
pub const COMPANION_ACTION_FAILED: &str = "refused";
pub const COMPANION_LAST_ACTIVE: &str = "Last active";
pub const COMPANION_NEVER: &str = "never";
pub const COMPANION_ENDPOINT_TITLE: &str = "This computer";
pub const COMPANION_ENDPOINT_OFF: &str =
    "Companions cannot reach it yet. Listening starts when you pair a companion.";
pub const COMPANION_REACH_RELAY: &str =
    "Companions can reach it on the same network and through the relay.";
pub const COMPANION_REACH_RELAY_DOWN: &str =
    "Companions can reach it on the same network only. The relay is not connected.";
pub const COMPANION_REACH_NOT_OFFERED: &str =
    "Companions can reach it on the same network only. Your account server offers no relay.";
pub const COMPANION_REACH_UNREACHABLE: &str =
    "Companions can reach it on the same network only. The account server cannot be reached.";
pub const COMPANION_REACH_NO_RELAY: &str = "Companions can reach it on the same network only.";
pub const COMPANION_STATE_OFF: &str = "Not reachable yet";
pub const COMPANION_STATE_RELAY: &str = "Network and relay";
pub const COMPANION_STATE_RELAY_DOWN: &str = "Relay not connected";
pub const COMPANION_STATE_NOT_OFFERED: &str = "No relay offered";
pub const COMPANION_STATE_UNREACHABLE: &str = "Server unreachable";
pub const COMPANION_STATE_NO_RELAY: &str = "Same network only";
pub const COMPANION_DETAILS: &str = "Details";
pub const COMPANION_DETAILS_TITLE: &str = "Connection of this computer";
pub const COMPANION_COPY: &str = "Copy";
pub const COMPANION_ADDRESSES: &str = "Addresses";
pub const COMPANION_RELAY: &str = "Relay";
pub const COMPANION_NO_RELAY: &str = "None";
pub const COMPANION_NOT_REGISTERED: &str = "The relay does not have the current list of companions";
pub const COMPANION_LIST_SEPARATOR: &str = "\n";
pub const COMPANION_PAIRED: &str = "Paired";
pub const COMPANION_NONE_TITLE: &str = "No companion paired";
pub const COMPANION_GROUP_PHONES: &str = "Paired companions";
pub const COMPANION_GROUP_ACTIVITY: &str = "Companion activity";
pub const COMPANION_MANAGE: &str = "Manage";
pub const COMPANION_CLOSE: &str = "Close";
pub const COMPANION_ALLOW_ALL: &str = "Allow all";
pub const COMPANION_REMOVE: &str = "Remove companion";
pub const COMPANION_REMOVE_TITLE: &str = "Remove this companion?";
pub const COMPANION_REMOVE_WARNING: &str =
    "The companion is disconnected at once and has to be paired again.";
pub const COMPANION_REMOVED_ELSEWHERE: &str = "This companion was removed";
pub const COMPANION_REVIEW: &str = "Review companion";
pub const COMPANION_REVIEW_HINT: &str = "Companion waiting";
pub const COMPANION_EXPIRED: &str = "This code has expired";
pub const COMPANION_NEW_CODE: &str = "Show a new code";
pub const COMPANION_PERMISSION_FAILED: &str = "The permission could not be changed";
pub const COMPANION_PAIRING_FAILED: &str = "The pairing code could not be created";
pub const COMPANION_RESUME_FAILED: &str = "Paired companions cannot connect";
pub const JOB_PAIRING_COMPANION: &str = "Creating pairing code";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionGroup {
    Repository,
    PullRequests,
    Issues,
    Agents,
}

impl PermissionGroup {
    pub const ALL: [Self; 4] = [Self::Repository, Self::PullRequests, Self::Agents, Self::Issues];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Repository => "Repository",
            Self::PullRequests => "Pull requests",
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

const fn permission(group: PermissionGroup, order: u8, title: &'static str) -> Permission {
    Permission { group, order, title }
}

pub const fn companion_permission(capability: CompanionCapability) -> Permission {
    use PermissionGroup::{Agents, Issues, PullRequests, Repository};
    match capability {
        CompanionCapability::SubmitReviews => permission(PullRequests, 0, "Review decisions"),
        CompanionCapability::WriteReviews => permission(PullRequests, 1, "Review comments"),
        CompanionCapability::ManagePullRequests => {
            permission(PullRequests, 2, "Pull request changes")
        }
        CompanionCapability::MergePullRequests => permission(PullRequests, 3, "Merging"),
        CompanionCapability::ChangeRepository => permission(Repository, 0, "Local changes"),
        CompanionCapability::SyncRepository => permission(Repository, 1, "Fetch, pull and push"),
        CompanionCapability::RewriteRepository => permission(Repository, 2, "Delete and rewrite"),
        CompanionCapability::OverwriteRemote => permission(Repository, 3, "Overwrite the remote"),
        CompanionCapability::StartAgents => permission(Agents, 5, "Start agents"),
        CompanionCapability::WriteIssues => permission(Issues, 0, "Issue changes"),
        CompanionCapability::DecideApprovals => permission(Agents, 0, "Flow approvals"),
        CompanionCapability::DecideToolCalls => permission(Agents, 1, "Tool calls"),
        CompanionCapability::ReadToolOutput => permission(Agents, 2, "Tool results"),
        CompanionCapability::SteerRuns => permission(Agents, 3, "Instructions"),
        CompanionCapability::CancelRuns => permission(Agents, 4, "Cancel runs"),
    }
}

pub fn companion_action_title(
    capability: CompanionCapability,
    approve: Option<bool>,
) -> &'static str {
    match (capability, approve) {
        (CompanionCapability::DecideApprovals, Some(false)) => "Companion action: reject flow",
        (CompanionCapability::DecideApprovals, _) => "Companion action: approve flow",
        (CompanionCapability::CancelRuns, _) => "Companion action: cancel run",
        (CompanionCapability::SteerRuns, _) => "Companion action: instruct agent",
        (CompanionCapability::SubmitReviews, Some(false)) => "Companion action: request changes",
        (CompanionCapability::SubmitReviews, _) => "Companion action: approve pull request",
        (CompanionCapability::WriteReviews, _) => "Companion action: write review comment",
        (CompanionCapability::ManagePullRequests, _) => "Companion action: change pull request",
        (CompanionCapability::MergePullRequests, _) => "Companion action: merge pull request",
        (CompanionCapability::WriteIssues, _) => "Companion action: change issue",
        (CompanionCapability::ChangeRepository, _) => "Companion action: change repository",
        (CompanionCapability::SyncRepository, _) => "Companion action: fetch, pull or push",
        (CompanionCapability::RewriteRepository, _) => "Companion action: delete or rewrite",
        (CompanionCapability::OverwriteRemote, _) => "Companion action: overwrite a remote branch",
        (CompanionCapability::ReadToolOutput, _) => "Companion action: read tool results",
        (CompanionCapability::StartAgents, _) => "Companion action: start or stop agents",
        (CompanionCapability::DecideToolCalls, Some(false)) => "Companion action: deny tool call",
        (CompanionCapability::DecideToolCalls, _) => "Companion action: allow tool call once",
    }
}

pub fn companion_subject(name: &str, fingerprint: &str) -> String {
    format!("{name:?}, fingerprint {}", companion_fingerprint_label(fingerprint))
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
    format!("Expires in {}:{:02}", total / 60, total % 60)
}

pub fn companion_relay(url: &str, connected: bool) -> String {
    let state = if connected { "connected" } else { "not connected" };
    format!("{url} ({state})")
}

pub fn companion_share(held: usize, all: usize) -> String {
    format!("{held} of {all}")
}

pub fn companion_permission_count(held: usize, all: usize) -> String {
    format!("{} allowed", companion_share(held, all))
}
