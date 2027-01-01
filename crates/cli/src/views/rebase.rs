use super::{render_table, sanitize};
use crate::copy;
use shared_types::{
    RebaseAvailability, RebaseExecution, RebasePlan, RebaseRecovery, RebaseRecoveryEntry,
    RebaseRecoveryListing, RebaseStep,
};

pub fn availability(availability: &RebaseAvailability) -> String {
    match availability {
        RebaseAvailability::Available => format!("{}\n", copy::REBASE_AVAILABLE),
        RebaseAvailability::BlockedByMergeCommit { merge_oid } => {
            format!("{}\n", copy::rebase_blocked(sanitize(merge_oid)))
        }
    }
}

pub fn plan(plan: &RebasePlan) -> String {
    let rows = plan.steps.iter().map(step_row).collect();
    let headers =
        [copy::COMMON_ACTION.as_str(), copy::COMMON_COMMIT.as_str(), copy::COMMON_MESSAGE.as_str()];
    render_table(&copy::COMMON_REBASE_PLAN, headers, rows)
}

fn step_row(step: &RebaseStep) -> [String; 3] {
    let message = match &step.message {
        Some(message) => sanitize(message),
        None => copy::COMMON_NONE.to_owned(),
    };
    [step.action.keyword().to_owned(), sanitize(&step.commit_oid), message]
}

pub fn execution(execution: &RebaseExecution) -> String {
    match &execution.pause {
        Some(pause) => format!(
            "{}\n",
            copy::rebase_paused_line(pause.next_step_index, sanitize(&pause.edit_commit_oid))
        ),
        None => format!(
            "{}\n{}",
            copy::rebase_applied(
                execution.applied_step_count,
                sanitize(&execution.sequencer_head_oid)
            ),
            conflicts(execution)
        ),
    }
}

pub fn conflicts(execution: &RebaseExecution) -> String {
    match execution.conflicted_commit_count {
        0 => String::new(),
        count => format!("{}\n", copy::jujutsu_conflicts(count)),
    }
}

pub fn abort(recovery: &RebaseRecovery) -> String {
    format!("{}\n", sanitize(&recovery.detail))
}

pub fn recoveries(listing: &RebaseRecoveryListing) -> String {
    if listing.entries.is_empty() {
        return format!("{}\n{}\n", copy::REBASE_RECOVERIES_TITLE, copy::REBASE_RECOVERIES_NONE);
    }
    let rows = listing.entries.iter().map(recovery_row).collect();
    let headers = [
        copy::REBASE_HEADER_PHASE.as_str(),
        copy::REBASE_HEADER_CONTINUE.as_str(),
        copy::REBASE_HEADER_ABORT.as_str(),
        copy::REBASE_HEADER_DETAIL.as_str(),
    ];
    render_table(&copy::REBASE_RECOVERIES_TITLE, headers, rows)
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
            copy::COMMON_UNAVAILABLE_2.to_owned(),
            bool_label(false).to_owned(),
            bool_label(false).to_owned(),
            sanitize(&unavailable.detail),
        ],
    }
}

fn bool_label(value: bool) -> &'static str {
    if value { copy::COMMON_YES.as_str() } else { copy::COMMON_NO.as_str() }
}

pub const REWRITE_CONFIRM_HELP: &str = "Confirm rewriting commits already on a remote";
