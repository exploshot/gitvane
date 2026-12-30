use crate::model::times::SECONDS_PER_MINUTE;

pub const AGENT_PAGE_FAILED: &str = "Failed";

pub fn agent_activity_prepared(machine: bool, time: Option<String>) -> String {
    let place = if machine { "the virtual machine" } else { "the run" };
    let prepared = format!("Prepared {place}");
    [Some(prepared), time].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

pub fn agent_activity_refused(count: u64) -> String {
    format!("{} to blocked addresses", super::plural(count, "request", "requests"))
}

pub fn agent_activity_tool(tool: &str, refused: bool, count: usize) -> String {
    let verb = if refused { "Refused" } else { "Used" };
    match count {
        1 => format!("{verb} {tool}"),
        _ => format!("{verb} {tool}, {count} times"),
    }
}

pub fn agent_activity_step_failed(step: &str) -> String {
    format!("{step} failed")
}

pub fn agent_activity_message(sender: &str, body: &str) -> String {
    format!("{sender}: \u{201c}{body}\u{201d}")
}

pub fn agent_activity_offset(seconds: i64) -> String {
    format!("{}:{:02}", seconds / SECONDS_PER_MINUTE, seconds % SECONDS_PER_MINUTE)
}

pub fn agent_activity_command(command: &str, succeeded: Option<bool>) -> String {
    match succeeded {
        Some(true) => format!("{command} \u{2014} ok"),
        Some(false) => format!("{command} \u{2014} failed"),
        None => command.to_owned(),
    }
}

pub fn agent_activity_file(path: &str, counts: Option<(u32, u32)>) -> String {
    match counts {
        Some((added, removed)) => format!("{path}  +{added} \u{2212}{removed}"),
        None => path.to_owned(),
    }
}
