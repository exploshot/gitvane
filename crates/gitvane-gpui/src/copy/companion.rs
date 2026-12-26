use std::time::Duration;

use shared_types::companion::CompanionCapability;

pub const COMPANION_UNAVAILABLE: &str = "The phone companion is unavailable";
pub const COMPANION_PAIR_TITLE: &str = "Pair a phone";
pub const COMPANION_PAIR_LEAD: &str = "Shows a code for the GitVane phone app.";
pub const COMPANION_PAIR: &str = "Show pairing code";
pub const COMPANION_SCAN_HINT: &str = "Scan it with the GitVane phone app. It works once.";
pub const COMPANION_CONFIRM_TITLE: &str = "Confirm the new phone";
pub const COMPANION_CONFIRM_HINT: &str =
    "Confirm only if the phone shows the same fingerprint. Until then it cannot read anything.";
pub const COMPANION_CONFIRM: &str = "Confirm phone";
pub const COMPANION_DECLINE: &str = "Reject";
pub const COMPANION_FINGERPRINT: &str = "Fingerprint";
pub const COMPANION_GIVEN_NAME: &str = "Name given by the phone";
pub const COMPANION_ACTION_STARTED: &str = "not finished";
pub const COMPANION_ACTION_DONE: &str = "done";
pub const COMPANION_ACTION_FAILED: &str = "refused";
pub const COMPANION_LAST_ACTIVE: &str = "Last active";
pub const COMPANION_NEVER: &str = "never";
pub const COMPANION_ENDPOINT_TITLE: &str = "This computer";
pub const COMPANION_ENDPOINT_OFF: &str =
    "Phones cannot reach it yet. This starts when you pair a phone.";
pub const COMPANION_REACH_RELAY: &str =
    "Phones can reach it on the same network and through the relay.";
pub const COMPANION_REACH_RELAY_DOWN: &str =
    "Phones can reach it on the same network only. The relay is not connected.";
pub const COMPANION_REACH_NOT_OFFERED: &str =
    "Phones can reach it on the same network only. Your account server offers no relay.";
pub const COMPANION_REACH_UNREACHABLE: &str =
    "Phones can reach it on the same network only. The account server cannot be reached.";
pub const COMPANION_REACH_NO_RELAY: &str = "Phones can reach it on the same network only.";
pub const COMPANION_DETAILS: &str = "Details";
pub const COMPANION_DETAILS_TITLE: &str = "Connection of this computer";
pub const COMPANION_COPY: &str = "Copy";
pub const COMPANION_ADDRESSES: &str = "Addresses";
pub const COMPANION_RELAY: &str = "Relay";
pub const COMPANION_NO_RELAY: &str = "None";
pub const COMPANION_NOT_REGISTERED: &str = "The relay does not have the current list of phones";
pub const COMPANION_LIST_SEPARATOR: &str = "\n";
pub const COMPANION_PAIRED: &str = "Paired";
pub const COMPANION_NONE_TITLE: &str = "No phone paired";
pub const COMPANION_NONE_SENTENCE: &str =
    "No phone is paired yet. Pair one to follow repositories, agent runs and approvals.";
pub const COMPANION_GROUP_PHONES: &str = "Paired phones";
pub const COMPANION_GROUP_ACTIVITY: &str = "Phone activity";
pub const COMPANION_MANAGE: &str = "Manage";
pub const COMPANION_CLOSE: &str = "Close";
pub const COMPANION_REMOVE: &str = "Remove phone";
pub const COMPANION_REMOVE_TITLE: &str = "Remove this phone?";
pub const COMPANION_REMOVE_WARNING: &str =
    "The phone is disconnected at once and has to be paired again.";
pub const COMPANION_REMOVED_ELSEWHERE: &str = "This phone was removed";
pub const COMPANION_ALWAYS_READS: &str = "A paired phone can always read repositories, the pull \
    request inbox, issues, stored reviews, agent runs with the agent's answers, and approvals.";
pub const COMPANION_REVIEW: &str = "Review phone";
pub const COMPANION_REVIEW_HINT: &str = "A phone is waiting to be confirmed.";
pub const COMPANION_EXPIRED: &str = "This code has expired";
pub const COMPANION_NEW_CODE: &str = "Show a new code";
pub const COMPANION_PERMISSION_FAILED: &str = "The permission could not be changed";
pub const COMPANION_PAIRING_FAILED: &str = "The pairing code could not be created";
pub const COMPANION_RESUME_FAILED: &str = "Paired phones cannot connect";
pub const JOB_PAIRING_COMPANION: &str = "Creating pairing code";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionGroup {
    Repository,
    PullRequests,
    Issues,
    Agents,
}

impl PermissionGroup {
    pub const ALL: [Self; 4] = [Self::Repository, Self::PullRequests, Self::Issues, Self::Agents];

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
    pub line: &'static str,
}

const fn permission(
    group: PermissionGroup,
    order: u8,
    title: &'static str,
    line: &'static str,
) -> Permission {
    Permission { group, order, title, line }
}

pub const fn companion_permission(capability: CompanionCapability) -> Permission {
    use PermissionGroup::{Agents, Issues, PullRequests, Repository};
    match capability {
        CompanionCapability::SubmitReviews => permission(
            PullRequests,
            0,
            "Review decisions",
            "Approve pull requests and request changes.",
        ),
        CompanionCapability::WriteReviews => permission(
            PullRequests,
            1,
            "Review comments",
            "Write, answer and submit review comments.",
        ),
        CompanionCapability::ManagePullRequests => permission(
            PullRequests,
            2,
            "Pull request changes",
            "Rerun checks and change reviewers, labels and draft state.",
        ),
        CompanionCapability::MergePullRequests => permission(
            PullRequests,
            3,
            "Merging",
            "Merge pull requests. Face ID is asked each time.",
        ),
        CompanionCapability::ChangeRepository => {
            permission(Repository, 0, "Local changes", "Stage, commit, stash and switch branches.")
        }
        CompanionCapability::SyncRepository => permission(
            Repository,
            1,
            "Fetch, pull and push",
            "Fetch, pull and push the current branch. Never a forced push.",
        ),
        CompanionCapability::RewriteRepository => permission(
            Repository,
            2,
            "Delete and rewrite",
            "Delete, discard, rebase and restack. Face ID each time.",
        ),
        CompanionCapability::OverwriteRemote => permission(
            Repository,
            3,
            "Overwrite the remote",
            "After a rejected push; needs fetch, pull and push too. Face ID each time.",
        ),
        CompanionCapability::StartAgents => permission(
            Agents,
            5,
            "Start agents",
            "Start, pause, resume and stop agent runs and flows. Face ID for each start.",
        ),
        CompanionCapability::WriteIssues => {
            permission(Issues, 0, "Issue changes", "Comment on issues and change their state.")
        }
        CompanionCapability::DecideApprovals => {
            permission(Agents, 0, "Flow approvals", "Approve or reject waiting flows.")
        }
        CompanionCapability::DecideToolCalls => permission(
            Agents,
            1,
            "Tool calls",
            "Allow or deny single tool calls and read their arguments.",
        ),
        CompanionCapability::ReadToolOutput => permission(
            Agents,
            2,
            "Tool results",
            "Read what agent tools returned, file contents included.",
        ),
        CompanionCapability::SteerRuns => {
            permission(Agents, 3, "Instructions", "Send instructions to running agents.")
        }
        CompanionCapability::CancelRuns => {
            permission(Agents, 4, "Cancel runs", "Cancel agent runs.")
        }
    }
}

pub fn companion_action_title(
    capability: CompanionCapability,
    approve: Option<bool>,
) -> &'static str {
    match (capability, approve) {
        (CompanionCapability::DecideApprovals, Some(false)) => "Phone action: reject flow",
        (CompanionCapability::DecideApprovals, _) => "Phone action: approve flow",
        (CompanionCapability::CancelRuns, _) => "Phone action: cancel run",
        (CompanionCapability::SteerRuns, _) => "Phone action: instruct agent",
        (CompanionCapability::SubmitReviews, Some(false)) => "Phone action: request changes",
        (CompanionCapability::SubmitReviews, _) => "Phone action: approve pull request",
        (CompanionCapability::WriteReviews, _) => "Phone action: write review comment",
        (CompanionCapability::ManagePullRequests, _) => "Phone action: change pull request",
        (CompanionCapability::MergePullRequests, _) => "Phone action: merge pull request",
        (CompanionCapability::WriteIssues, _) => "Phone action: change issue",
        (CompanionCapability::ChangeRepository, _) => "Phone action: change repository",
        (CompanionCapability::SyncRepository, _) => "Phone action: fetch, pull or push",
        (CompanionCapability::RewriteRepository, _) => "Phone action: delete or rewrite",
        (CompanionCapability::OverwriteRemote, _) => "Phone action: overwrite a remote branch",
        (CompanionCapability::ReadToolOutput, _) => "Phone action: read tool results",
        (CompanionCapability::StartAgents, _) => "Phone action: start or stop agents",
        (CompanionCapability::DecideToolCalls, Some(false)) => "Phone action: deny tool call",
        (CompanionCapability::DecideToolCalls, _) => "Phone action: allow tool call once",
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

pub fn companion_pair_hint(reach: &str) -> String {
    format!("{COMPANION_PAIR_LEAD} {reach}")
}

pub fn companion_expires_in(remaining: Duration) -> String {
    let total = remaining.as_secs();
    format!("Expires in {}:{:02}", total / 60, total % 60)
}

pub fn companion_relay(url: &str, connected: bool) -> String {
    let state = if connected { "connected" } else { "not connected" };
    format!("{url} ({state})")
}

pub fn companion_permission_count(held: usize, all: usize) -> String {
    format!("{held} of {all} permissions on")
}
