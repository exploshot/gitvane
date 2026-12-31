use super::FLOW_RUN;

use crate::symbols::DOT_SEPARATOR;
use shared_types::flow::FlowLimits;
use workspace_runtime::flow_edit::FlowChange;
use workspace_runtime::flows::{
    FLOW_AGENT_ANTIGRAVITY, FLOW_AGENT_AUTOMATIC, FLOW_AGENT_CLAUDE, FLOW_AGENT_CODEX,
};
pub fn flow_version_summary(version: u32, steps: usize) -> String {
    format!(
        "{}{DOT_SEPARATOR}{}",
        super::flow_version_label(version),
        super::flow_step_count(steps)
    )
}

pub fn flow_started_from(phone: &str) -> String {
    super::flow_started_from_phone(phone)
}

pub fn flow_outcome_text(outcome: &str) -> Option<&'static str> {
    match outcome {
        "received" => Some(super::FLOW_OUTCOME_RECEIVED.as_str()),
        "completed" => Some(super::FLOW_OUTCOME_COMPLETED.as_str()),
        "failed" => Some(super::FLOW_OUTCOME_FAILED.as_str()),
        "accepted" => Some(super::FLOW_OUTCOME_ACCEPTED.as_str()),
        "changes_needed" => Some(super::FLOW_OUTCOME_CHANGES_NEEDED.as_str()),
        "retry" => Some(super::FLOW_OUTCOME_RETRY.as_str()),
        "exhausted" => Some(super::FLOW_OUTCOME_EXHAUSTED.as_str()),
        "passed" => Some(super::FLOW_OUTCOME_PASSED.as_str()),
        "resumed" => Some(super::FLOW_OUTCOME_RESUMED.as_str()),
        "interrupted" => Some(super::FLOW_OUTCOME_INTERRUPTED.as_str()),
        "interrupted_before_start" => Some(super::FLOW_OUTCOME_INTERRUPTED_BEFORE_START.as_str()),
        "task_completed" => Some(super::FLOW_OUTCOME_TASK_COMPLETED.as_str()),
        "approved" => Some(super::FLOW_OUTCOME_APPROVED.as_str()),
        _ => None,
    }
}

pub fn flow_outcome_label(outcome: &str) -> String {
    match flow_outcome_text(outcome) {
        Some(text) => text.to_owned(),
        None => outcome.to_owned(),
    }
}

pub fn flow_edge(outcome: &str, target: &str) -> String {
    format!("{} \u{2192} {target}", flow_outcome_label(outcome))
}

pub fn flow_agent_label(value: &str) -> &str {
    match value {
        FLOW_AGENT_AUTOMATIC => super::FLOWS_AUTOMATIC.as_str(),
        FLOW_AGENT_CODEX => "Codex",
        FLOW_AGENT_CLAUDE => "Claude Code",
        FLOW_AGENT_ANTIGRAVITY => "Antigravity",
        model => model,
    }
}

pub fn release_was_put_back(target: &str, before: Option<String>) -> String {
    match before {
        Some(before) => super::flow_release_moved_back(target, before),
        None => super::flow_release_removed_again(target),
    }
}

pub fn release_put_back(target: &str, before: Option<String>) -> String {
    match before {
        Some(before) => super::flow_release_put_back(target, before),
        None => super::flow_release_remove_again(target),
    }
}

pub fn release_pushed_ref(name: &str, before: Option<String>, after: &str, commits: u32) -> String {
    match before {
        Some(before) => super::flow_release_pushed_ref(name, before, after, commits),
        None => super::flow_release_pushed_new(name, after, commits),
    }
}

pub fn release_source_move(name: &str, from: Option<String>) -> String {
    match from {
        Some(from) => super::flow_release_moves_here(name, from),
        None => super::flow_release_creates_here(name),
    }
}

pub fn release_quoted(line: &str) -> String {
    format!("| {line}")
}

pub fn release_commits(ref_name: &str, total: u32) -> String {
    super::flow_release_commits(total, ref_name)
}

pub const FLOW_VERSION_HINT: &[::texts::Text] = &[super::FLOW_VERSION_HINT_0];
pub const FLOW_ADD_HINT: &[::texts::Text] = &[super::FLOW_ADD_HINT_0];
pub const FLOW_SIMULATE_HINT: &[::texts::Text] = &[super::FLOW_SIMULATE_HINT_0];
pub const FLOW_RELEASE_PATH_HINT: &[::texts::Text] = &[super::FLOW_RELEASE_PATH_HINT_0];
pub const RELEASE_APPROVAL_HINT: &[::texts::Text] = &[super::RELEASE_APPROVAL_HINT_0];

pub fn flow_row_meta(steps: Option<usize>, version: u32, unsaved: bool) -> String {
    let parts = [
        steps.map(super::flow_step_count),
        (version > 0).then(|| super::flow_version_lower(version)),
        unsaved.then(|| super::FLOW_UNSAVED_MARK.as_str().to_owned()),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(DOT_SEPARATOR)
}

pub fn flow_shape(steps: usize, limits: &FlowLimits) -> String {
    [
        super::flow_step_count(steps),
        super::flow_shape_agents(limits.max_parallel_agents),
        super::FLOW_SHAPE_COPIES.as_str().to_owned(),
        super::flow_shape_stops(limits.max_steps),
    ]
    .join(DOT_SEPARATOR)
}

pub fn flow_release_shape(steps: usize) -> String {
    format!(
        "{}{DOT_SEPARATOR}{}",
        super::flow_step_count(steps),
        super::FLOW_RELEASE_APPROVED_FIRST.as_str()
    )
}

pub fn flow_unwired(step: &str, outcome: &str) -> String {
    match outcome {
        "received" => super::flow_unwired_received(step),
        "completed" => super::flow_unwired_completed(step),
        "failed" => super::flow_unwired_failed(step),
        "accepted" => super::flow_unwired_accepted(step),
        "changes_needed" => super::flow_unwired_changes_needed(step),
        "retry" => super::flow_unwired_retry(step),
        "exhausted" => super::flow_unwired_exhausted(step),
        "passed" => super::flow_unwired_passed(step),
        "resumed" => super::flow_unwired_resumed(step),
        "interrupted" => super::flow_unwired_interrupted(step),
        "interrupted_before_start" => super::flow_unwired_interrupted_before_start(step),
        "task_completed" => super::flow_unwired_task_completed(step),
        "approved" => super::flow_unwired_approved(step),
        other => super::flow_unwired_other(step, other),
    }
}

pub fn flow_change(change: &FlowChange) -> String {
    match change {
        FlowChange::Renamed => super::FLOW_CHANGE_RENAMED.as_str().to_owned(),
        FlowChange::Limits => super::FLOW_CHANGE_LIMITS_MADE.as_str().to_owned(),
        FlowChange::Moved => super::FLOW_CHANGE_MOVED.as_str().to_owned(),
        FlowChange::Added(step) => super::flow_change_added(step),
        FlowChange::Removed(step) => super::flow_change_removed(step),
        FlowChange::Changed(step) => super::flow_change_changed(step),
        FlowChange::Connected { from, outcome, to } => {
            super::flow_change_connected(from, flow_edge(outcome, to))
        }
        FlowChange::Disconnected { from, outcome, to } => {
            super::flow_change_disconnected(from, flow_edge(outcome, to))
        }
    }
}

pub fn flow_connect_title(outcome: &str) -> String {
    match outcome {
        "received" => super::FLOW_CONNECT_RECEIVED.as_str().to_owned(),
        "completed" => super::FLOW_CONNECT_COMPLETED.as_str().to_owned(),
        "failed" => super::FLOW_CONNECT_FAILED.as_str().to_owned(),
        "accepted" => super::FLOW_CONNECT_ACCEPTED.as_str().to_owned(),
        "changes_needed" => super::FLOW_CONNECT_CHANGES_NEEDED.as_str().to_owned(),
        "retry" => super::FLOW_CONNECT_RETRY.as_str().to_owned(),
        "exhausted" => super::FLOW_CONNECT_EXHAUSTED.as_str().to_owned(),
        "passed" => super::FLOW_CONNECT_PASSED.as_str().to_owned(),
        "resumed" => super::FLOW_CONNECT_RESUMED.as_str().to_owned(),
        "interrupted" => super::FLOW_CONNECT_INTERRUPTED.as_str().to_owned(),
        "interrupted_before_start" => {
            super::FLOW_CONNECT_INTERRUPTED_BEFORE_START.as_str().to_owned()
        }
        "task_completed" => super::FLOW_CONNECT_TASK_COMPLETED.as_str().to_owned(),
        "approved" => super::FLOW_CONNECT_APPROVED.as_str().to_owned(),
        other => super::flow_connect_other(other),
    }
}

pub fn flow_path_title(steps: usize) -> String {
    format!("{}{DOT_SEPARATOR}{}", super::FLOW_PATH_WORD.as_str(), super::flow_step_count(steps))
}

pub fn flow_clock(minutes: i64, seconds: i64) -> String {
    format!("{minutes}:{seconds:02}")
}

pub fn flow_plan_line(number: usize, task: &str) -> String {
    format!("{number}. {task}")
}

pub fn flow_text_title(version: u32) -> String {
    format!("{}{DOT_SEPARATOR}{}", super::FLOW_AS_TEXT.as_str(), super::flow_version_lower(version))
}

pub fn flow_run_title(name: Option<&str>) -> String {
    match name {
        Some(name) => super::flow_run_named(name),
        None => FLOW_RUN.to_owned(),
    }
}
