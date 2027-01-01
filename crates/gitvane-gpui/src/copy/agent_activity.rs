use std::time::Duration;

use crate::model::times::{SECONDS_PER_HOUR, SECONDS_PER_MINUTE};

pub fn agent_activity_prepared(machine: bool, time: Option<String>) -> String {
    let prepared = if machine {
        super::AGENT_ACTIVITY_PREPARED_MACHINE
    } else {
        super::AGENT_ACTIVITY_PREPARED_RUN
    }
    .to_owned();
    [Some(prepared), time].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

pub fn agent_activity_tool(tool: &str, refused: bool, count: usize) -> String {
    match (refused, count) {
        (false, 1) => super::agent_activity_used(tool),
        (false, _) => super::agent_activity_used_times(tool, count),
        (true, 1) => super::agent_activity_denied(tool),
        (true, _) => super::agent_activity_denied_times(tool, count),
    }
}

pub fn agent_activity_message(sender: &str, body: &str) -> String {
    format!("{sender}: \u{201c}{body}\u{201d}")
}

pub fn agent_activity_offset(seconds: i64) -> String {
    if seconds >= SECONDS_PER_HOUR {
        return super::elapsed_label(Duration::from_secs(seconds.unsigned_abs()));
    }
    format!("{}:{:02}", seconds / SECONDS_PER_MINUTE, seconds % SECONDS_PER_MINUTE)
}

pub fn agent_activity_command(command: &str, succeeded: Option<bool>) -> String {
    match succeeded {
        Some(true) => super::agent_activity_command_ok(command),
        Some(false) => super::agent_activity_command_failed(command),
        None => command.to_owned(),
    }
}

pub fn agent_activity_file(path: &str, counts: Option<(u32, u32)>) -> String {
    match counts {
        Some((added, removed)) => format!("{path}  +{added} \u{2212}{removed}"),
        None => path.to_owned(),
    }
}
