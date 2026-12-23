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

fn joined(paths: &[String]) -> String {
    paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", ")
}

fn counted_line(count: usize, noun: &str, clause: &str, paths: &[String]) -> String {
    format!("{count} {noun} {clause}: {}\n", joined(paths))
}

pub fn render(listing: &DiscardListing) -> String {
    let mut text = if listing.entries.is_empty() {
        EMPTY.to_owned()
    } else {
        let rows = listing.entries.iter().map(row).collect();
        render_table(TITLE, HEADERS, rows)
    };
    if !listing.unreadable_entries.is_empty() {
        text.push_str(&counted_line(
            listing.unreadable_entries.len(),
            "entry(ies)",
            "were not made in this clone or could not be read; `gv discard delete <id>` removes one",
            &listing.unreadable_entries,
        ));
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
            "{CONFLICTED_PREFIX}{}: {} file(s) restored, {} left alone: {}\n",
            sanitize(&outcome.id),
            outcome.restored_paths.len(),
            outcome.conflicted_paths.len(),
            outcome
                .conflicted_paths
                .iter()
                .map(|conflict| {
                    format!("{} ({})", sanitize(&conflict.path), sanitize(&conflict.reason))
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    if !outcome.unstaged_paths.is_empty() {
        text.push_str(&counted_line(
            outcome.unstaged_paths.len(),
            "file(s)",
            "were left unstaged",
            &outcome.unstaged_paths,
        ));
    }
    if !outcome.not_restored_paths.is_empty() {
        text.push_str(&counted_line(
            outcome.not_restored_paths.len(),
            "file(s)",
            "were not restored",
            &outcome.not_restored_paths,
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
        text.push_str(&counted_line(
            capture.unsaved_paths.len(),
            "file(s)",
            "were not saved and cannot be brought back",
            &capture.unsaved_paths,
        ));
    }
    if let Some(reason) = capture.not_saved {
        text.push_str(match reason {
            DiscardNotSavedReason::TooManyPaths => TOO_MANY_PATHS_NOTE,
            DiscardNotSavedReason::TooLarge => TOO_LARGE_NOTE,
            DiscardNotSavedReason::Failed => FAILED_NOTE,
        });
    }
    if capture.evicted > 0 {
        text.push_str(&format!(
            "{} older discard(s) were deleted for good to make room\n",
            capture.evicted
        ));
    }
    if let Some(warning) = &capture.cleanup_warning {
        text.push_str(&format!("Old discards were not fully cleaned up: {}\n", sanitize(warning)));
    }
    text
}
