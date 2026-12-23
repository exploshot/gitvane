use super::{render_table, sanitize};
use shared_types::{
    RebaseAvailability, RebaseExecution, RebasePlan, RebaseRecovery, RebaseRecoveryEntry,
    RebaseRecoveryListing, RebaseStep,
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
    [step.action.keyword().to_owned(), sanitize(&step.commit_oid), message]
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
            recovery.phase.to_string(),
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

fn bool_label(value: bool) -> &'static str {
    if value { YES } else { NO }
}

pub fn remote_rewrite_warning(warning: &shared_types::RemoteRewrite) -> String {
    if warning.published_commits == 0 {
        return String::new();
    }
    let branches = warning
        .branches
        .iter()
        .map(|(name, count)| format!("{count} on {name}"))
        .collect::<Vec<_>>()
        .join(", ");
    let consequence = match (warning.touches_default_branch, warning.own_branch) {
        (Some(true), _) => "Default branch: revert is safer. Others may have them.",
        (_, true) => "These are your commits.",
        _ => "Others may have these commits.",
    };
    let fetched = match &warning.last_fetched_at {
        Some(at) => at,
        None => "unknown",
    };
    let count = warning.published_commits;
    format!(
        "{count} of these commits are already on a remote ({branches}). {consequence} Rewriting needs a remote overwrite. Last recorded local fetch: {fetched}."
    )
}

pub const REWRITE_CONFIRM_HELP: &str = "Confirm rewriting commits already on a remote";
