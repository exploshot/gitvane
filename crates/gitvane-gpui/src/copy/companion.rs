use std::collections::BTreeSet;

use shared_types::companion::CompanionCapability;

pub const COMPANION_UNAVAILABLE: &str = "The phone companion is unavailable";
pub const COMPANION_PAIR_TITLE: &str = "Pair a phone";
pub const COMPANION_PAIR_HINT: &str =
    "Shows a code for the GitVane phone app. The phone and this computer must share a network.";
pub const COMPANION_PAIR: &str = "Show pairing code";
pub const COMPANION_SCAN_TITLE: &str = "Scan this code with the phone";
pub const COMPANION_SCAN_HINT: &str = "The code works once and expires after two minutes.";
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
pub const COMPANION_ENDPOINT_TITLE: &str = "Connection of this computer";
pub const COMPANION_ENDPOINT_OFF: &str = "Off. It starts when you pair a phone.";
pub const COMPANION_ADDRESSES: &str = "Addresses";
pub const COMPANION_RELAY: &str = "Relay";
pub const COMPANION_RELAY_NOT_OFFERED: &str = "The account server offers no relay";
pub const COMPANION_RELAY_UNREACHABLE: &str = "The account server cannot be reached";
pub const COMPANION_NOT_REGISTERED: &str = "The relay does not have the current list of phones";
pub const COMPANION_NO_RELAY: &str = "none, phones must share a network with this computer";
pub const COMPANION_LIST_SEPARATOR: &str = ", ";
pub const COMPANION_PAIR_AGAIN: &str = "New code";
pub const COMPANION_PAIRED: &str = "Paired";
pub const COMPANION_READS: &str =
    "Can read repositories, stored reviews, agent runs with the agent's answers, and approvals";
pub const COMPANION_REVOKE_TITLE: &str = "Revoke access for";
pub const COMPANION_REVOKE_WARNING: &str =
    "The phone is disconnected at once and has to be paired again.";
pub const COMPANION_REVOKE_CONFIRM: &str = "Revoke access";
pub const COMPANION_PAIRING_FAILED: &str = "The pairing code could not be created";
pub const COMPANION_RESUME_FAILED: &str = "Paired phones cannot connect";
pub const JOB_PAIRING_COMPANION: &str = "Creating pairing code";
const COMPANION_RIGHT_SEPARATOR: &str = "; ";

fn companion_right(capability: CompanionCapability) -> &'static str {
    match capability {
        CompanionCapability::DecideApprovals => "can approve or reject waiting flows",
        CompanionCapability::CancelRuns => "can cancel agent runs",
        CompanionCapability::SteerRuns => "can send instructions to running agents",
        CompanionCapability::SubmitReviews => "can approve and request changes on pull requests",
        CompanionCapability::ReadToolOutput => {
            "can read tool results of agent runs, file contents included"
        }
        CompanionCapability::WriteReviews => "can write, answer and submit review comments",
        CompanionCapability::ManagePullRequests => {
            "can rerun checks and change reviewers, labels and draft state"
        }
        CompanionCapability::MergePullRequests => "can merge pull requests",
        CompanionCapability::DecideToolCalls => {
            "can allow or deny single tool calls of agent runs and read their arguments"
        }
    }
}

pub fn companion_rights(capabilities: &BTreeSet<CompanionCapability>) -> String {
    std::iter::once(COMPANION_READS)
        .chain(capabilities.iter().copied().map(companion_right))
        .collect::<Vec<_>>()
        .join(COMPANION_RIGHT_SEPARATOR)
}

pub fn companion_action(capability: CompanionCapability, allowed: bool) -> &'static str {
    match (capability, allowed) {
        (CompanionCapability::DecideApprovals, false) => "Allow approvals",
        (CompanionCapability::DecideApprovals, true) => "Stop approvals",
        (CompanionCapability::CancelRuns, false) => "Allow cancelling runs",
        (CompanionCapability::CancelRuns, true) => "Stop cancelling runs",
        (CompanionCapability::SteerRuns, false) => "Allow instructing agents",
        (CompanionCapability::SteerRuns, true) => "Stop instructing agents",
        (CompanionCapability::SubmitReviews, false) => "Allow review decisions",
        (CompanionCapability::SubmitReviews, true) => "Stop review decisions",
        (CompanionCapability::WriteReviews, false) => "Allow review comments",
        (CompanionCapability::WriteReviews, true) => "Stop review comments",
        (CompanionCapability::ManagePullRequests, false) => "Allow pull request changes",
        (CompanionCapability::ManagePullRequests, true) => "Stop pull request changes",
        (CompanionCapability::MergePullRequests, false) => "Allow merging",
        (CompanionCapability::MergePullRequests, true) => "Stop merging",
        (CompanionCapability::ReadToolOutput, false) => "Allow tool results",
        (CompanionCapability::ReadToolOutput, true) => "Stop tool results",
        (CompanionCapability::DecideToolCalls, false) => "Allow deciding tool calls",
        (CompanionCapability::DecideToolCalls, true) => "Stop deciding tool calls",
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
        (CompanionCapability::ReadToolOutput, _) => "Phone action: read tool results",
        (CompanionCapability::DecideToolCalls, Some(false)) => "Phone action: deny tool call",
        (CompanionCapability::DecideToolCalls, _) => "Phone action: allow tool call once",
    }
}

pub fn companion_subject(name: &str, fingerprint: &str) -> String {
    format!("{fingerprint}, named {name:?}")
}

pub fn companion_relay(url: &str, connected: bool) -> String {
    let state = if connected { "connected" } else { "not connected" };
    format!("{url} ({state})")
}
