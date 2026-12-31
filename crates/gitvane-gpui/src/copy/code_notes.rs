use super::diff_thread_range;

const SHOWN_DEVICE_CHARS: usize = 8;

fn short_device(device: &str) -> String {
    device.chars().take(SHOWN_DEVICE_CHARS).collect()
}

pub fn code_note_device(device: &str) -> String {
    super::code_note_from_device(short_device(device))
}

pub fn code_note_unknown_device(device: &str) -> String {
    super::code_note_from_unknown_device(short_device(device))
}

pub fn code_note_agent(agent: &str, unknown_device: Option<&str>) -> String {
    match unknown_device {
        Some(device) => super::code_note_from_agent_unknown(agent, short_device(device)),
        None => super::code_note_from_agent(agent),
    }
}

pub fn code_note_lines(start: u32, end: u32) -> String {
    match start == end {
        true => super::code_note_line(start),
        false => diff_thread_range(start, end),
    }
}
