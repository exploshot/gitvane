use super::diff_thread_range;

pub const CODE_NOTES_TITLE: &str = "Notes";
pub const CODE_NOTES_CLOSE: &str = "Close notes";
pub const CODE_NOTES_ADD: &str = "Add note";
pub const CODE_NOTES_SAVE: &str = "Save note";
pub const CODE_NOTES_EDIT: &str = "Edit";
pub const CODE_NOTES_REMOVE: &str = "Remove";
pub const CODE_NOTES_PLACEHOLDER: &str = "Write a note about this file";
pub const CODE_NOTES_LOADING: &str = "Loading notes";
pub const CODE_NOTES_EMPTY: &str = "No notes on this file.";
pub const CODE_NOTES_LOAD_FAILED: &str = "Could not load notes";
pub const CODE_NOTES_SAVE_FAILED: &str = "Could not save the note";
pub const CODE_NOTES_REMOVE_FAILED: &str = "Could not remove the note";
pub const CODE_NOTES_OTHER_VERSION: &str =
    "This line is from another version of the file. Add the note from the current version.";
pub const CODE_NOTES_LOCAL_ONLY: &str = "Only this computer sees notes on this repository.";
pub const CODE_NOTES_SHARED: &str =
    "Members of the space this repository is linked to see this note.";
pub const CODE_NOTES_AUDIENCE_PENDING: &str = "Checking who will see this note";
pub const CODE_NOTES_REMOVE_TITLE: &str = "Remove this note?";
pub const CODE_NOTES_REMOVE_WARNING: &str = "The note cannot be brought back.";
pub const CODE_NOTES_DISCARD_TITLE: &str = "Discard the typed text?";
pub const CODE_NOTES_DISCARD_WARNING: &str = "The typed text has not been saved.";
pub const CODE_NOTES_DISCARD: &str = "Discard text";
pub const CODE_NOTES_OLDER: &str = "Written for an older version";
pub const CODE_NOTES_OWN: &str = "You";
pub const CODE_NOTES_MARKER_LABEL: &str = "Show the notes on this line";
pub const JOB_LOADING_CODE_NOTES: &str = "Loading notes";
pub const JOB_SAVING_CODE_NOTE: &str = "Saving note";
pub const JOB_CHECKING_CODE_NOTE_STORE: &str = "Checking whether notes can be saved";
pub const JOB_CHECKING_CODE_NOTE_LINE: &str = "Checking the line for a note";
const SHOWN_DEVICE_CHARS: usize = 8;

fn short_device(device: &str) -> String {
    device.chars().take(SHOWN_DEVICE_CHARS).collect()
}

pub fn code_note_device(device: &str) -> String {
    format!("Device {}", short_device(device))
}

pub fn code_note_unknown_device(device: &str) -> String {
    format!("Unknown device {}", short_device(device))
}

pub fn code_note_agent(agent: &str, unknown_device: Option<&str>) -> String {
    match unknown_device {
        Some(device) => format!("Agent {agent} (unknown device {})", short_device(device)),
        None => format!("Agent {agent}"),
    }
}

pub fn code_note_lines(start: u32, end: u32) -> String {
    match start == end {
        true => format!("Line {start}"),
        false => diff_thread_range(start, end),
    }
}
