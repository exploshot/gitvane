use super::{render_table, sanitize};
use shared_types::{
    DiscardCaptureOutcome, DiscardListing, DiscardNotSavedReason, DiscardRestoreOutcome,
    DiscardRestoreStatus, DiscardSummary,
};

const TITLE: &str = "Discards";
const HEADERS: [&str; 5] = ["ID", "OPERATION", "CREATED_AT", "FILES", "BYTES"];
const EMPTY: &str = "Discards\nNo discarded changes.\n";
const RESTORED_PREFIX: &str = "Restored discard ";
const CONFLICTED_PREFIX: &str = "Discard ";
const DELETED_PREFIX: &str = "Deleted discard ";
const DISCARD_AVAILABLE_HINT: &str = "You can bring this back: see `gv discard list`.\n";
const TOO_MANY_PATHS_NOTE: &str = "Too many paths changed; nothing was saved for this action.\n";
const TOO_LARGE_NOTE: &str =
    "The change was too large to save; nothing was saved for this action.\n";
const FAILED_NOTE: &str = "Saving this action's discard failed; nothing was saved.\n";

pub fn render(listing: &DiscardListing) -> String {
    let mut text = if listing.entries.is_empty() {
        EMPTY.to_owned()
    } else {
        let rows = listing.entries.iter().map(row).collect();
        render_table(TITLE, HEADERS, rows)
    };
    if !listing.unreadable_entries.is_empty() {
        text.push_str(&format!(
            "{} entry(ies) could not be read and were left in place: {}\n",
            listing.unreadable_entries.len(),
            listing.unreadable_entries.iter().map(|id| sanitize(id)).collect::<Vec<_>>().join(", ")
        ));
    }
    if listing.truncated {
        text.push_str("This list was cut off; some older entries are not shown.\n");
    }
    text
}

fn row(entry: &DiscardSummary) -> [String; 5] {
    [
        sanitize(&entry.id),
        format!("{:?}", entry.operation),
        entry.created_at.to_string(),
        entry.paths.len().to_string(),
        entry.byte_size.to_string(),
    ]
}

pub fn restored(outcome: &DiscardRestoreOutcome) -> String {
    let mut text = match outcome.status {
        DiscardRestoreStatus::Applied => format!(
            "{RESTORED_PREFIX}{}: {} file(s) restored\n",
            sanitize(&outcome.id),
            outcome.restored_paths.len()
        ),
        DiscardRestoreStatus::Conflicted => format!(
            "{CONFLICTED_PREFIX}{} could not be restored: {} file(s) changed since the discard and were left alone\n",
            sanitize(&outcome.id),
            outcome.conflicted_paths.len()
        ),
    };
    if !outcome.unstaged_paths.is_empty() {
        text.push_str(&format!(
            "{} file(s) came back unstaged because the index changed since the discard: {}\n",
            outcome.unstaged_paths.len(),
            outcome.unstaged_paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", ")
        ));
    }
    if !outcome.not_restored_paths.is_empty() {
        text.push_str(&format!(
            "{} file(s) were not restored: {}\n",
            outcome.not_restored_paths.len(),
            outcome
                .not_restored_paths
                .iter()
                .map(|path| sanitize(path))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    text
}

pub fn deleted(id: &str) -> String {
    format!("{DELETED_PREFIX}{}\n", sanitize(id))
}

pub fn note(capture: &DiscardCaptureOutcome) -> String {
    let mut text = String::new();
    if capture.discard_id.is_some() {
        text.push_str(DISCARD_AVAILABLE_HINT);
    }
    if !capture.unsaved_paths.is_empty() {
        text.push_str(&format!(
            "{} file(s) were not saved and cannot be brought back: {}\n",
            capture.unsaved_paths.len(),
            capture.unsaved_paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", ")
        ));
    }
    if let Some(reason) = capture.not_saved {
        text.push_str(match reason {
            DiscardNotSavedReason::TooManyPaths => TOO_MANY_PATHS_NOTE,
            DiscardNotSavedReason::TooLarge => TOO_LARGE_NOTE,
            DiscardNotSavedReason::Failed => FAILED_NOTE,
        });
    }
    if let Some(warning) = &capture.cleanup_warning {
        text.push_str(&format!("Cleaning up old discards failed: {}\n", sanitize(warning)));
    }
    text
}
