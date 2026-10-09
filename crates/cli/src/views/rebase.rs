use super::{render_table, sanitize};
use shared_types::{
    RebaseAction, RebaseAvailability, RebaseExecution, RebasePlan, RebaseRecovery,
    RebaseRecoveryEntry, RebaseRecoveryListing, RebaseRecoveryPhase, RebaseStep,
};

const PLAN_TITLE: &str = "Rebase plan";
const PLAN_HEADERS: [&str; 3] = ["ACTION", "COMMIT", "MESSAGE"];
const AVAILABLE_TEXT: &str = "Interactive rebase is available\n";
const BLOCKED_TEXT: &str = "Interactive rebase is unavailable: the range contains merge commit";
const NONE_TEXT: &str = "(none)";
const PAUSED: &str = "Paused";
const APPLIED: &str = "Applied";
const RECOVERIES_TITLE: &str = "Rebase recoveries";
const RECOVERIES_HEADERS: [&str; 4] = ["PHASE", "CONTINUE", "ABORT", "DETAIL"];
const RECOVERIES_EMPTY: &str = "Rebase recoveries\nNo recoverable rebase state.\n";
const UNAVAILABLE: &str = "unavailable";
const YES: &str = "yes";
const NO: &str = "no";

pub fn availability(availability: &RebaseAvailability) -> String {
    match availability {
        RebaseAvailability::Available => AVAILABLE_TEXT.to_owned(),
        RebaseAvailability::BlockedByMergeCommit { merge_oid } => {
            format!("{BLOCKED_TEXT} {}\n", sanitize(merge_oid))
        }
    }
}

pub fn plan(plan: &RebasePlan) -> String {
    let rows = plan.steps.iter().map(step_row).collect();
    render_table(PLAN_TITLE, PLAN_HEADERS, rows)
}

fn step_row(step: &RebaseStep) -> [String; 3] {
    let message = match &step.message {
        Some(message) => sanitize(message),
        None => NONE_TEXT.to_owned(),
    };
    [action_label(step.action).to_owned(), sanitize(&step.commit_oid), message]
}

fn action_label(action: RebaseAction) -> &'static str {
    match action {
        RebaseAction::Pick => "pick",
        RebaseAction::Reword => "reword",
        RebaseAction::Edit => "edit",
        RebaseAction::Squash => "squash",
        RebaseAction::Fixup => "fixup",
        RebaseAction::Drop => "drop",
    }
}

pub fn execution(execution: &RebaseExecution) -> String {
    match &execution.pause {
        Some(pause) => format!(
            "{PAUSED} at step {} ({})\n",
            pause.next_step_index,
            sanitize(&pause.edit_commit_oid)
        ),
        None => format!(
            "{APPLIED} {} step(s); head is {}\n",
            execution.applied_step_count,
            sanitize(&execution.sequencer_head_oid)
        ),
    }
}

pub fn abort(recovery: &RebaseRecovery) -> String {
    format!("{}\n", sanitize(&recovery.detail))
}

pub fn recoveries(listing: &RebaseRecoveryListing) -> String {
    if listing.entries.is_empty() {
        return RECOVERIES_EMPTY.to_owned();
    }
    let rows = listing.entries.iter().map(recovery_row).collect();
    render_table(RECOVERIES_TITLE, RECOVERIES_HEADERS, rows)
}

fn recovery_row(entry: &RebaseRecoveryEntry) -> [String; 4] {
    match entry {
        RebaseRecoveryEntry::Available(recovery) => [
            phase_label(recovery.phase).to_owned(),
            bool_label(recovery.can_continue).to_owned(),
            bool_label(recovery.can_abort).to_owned(),
            sanitize(&recovery.detail),
        ],
        RebaseRecoveryEntry::Unavailable(unavailable) => [
            UNAVAILABLE.to_owned(),
            bool_label(false).to_owned(),
            bool_label(false).to_owned(),
            sanitize(&unavailable.detail),
        ],
    }
}

fn phase_label(phase: RebaseRecoveryPhase) -> &'static str {
    match phase {
        RebaseRecoveryPhase::Replay => "replay",
        RebaseRecoveryPhase::Applying => "applying",
        RebaseRecoveryPhase::Committing => "committing",
        RebaseRecoveryPhase::Conflict => "conflict",
        RebaseRecoveryPhase::Edit => "edit",
        RebaseRecoveryPhase::Publishing => "publishing",
        RebaseRecoveryPhase::Aborted => "aborted",
    }
}

fn bool_label(value: bool) -> &'static str {
    if value { YES } else { NO }
}
