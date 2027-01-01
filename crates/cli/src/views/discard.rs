use super::{render_table, sanitize};
use crate::copy;
use shared_types::{
    DiscardCaptureOutcome, DiscardListing, DiscardNotSavedReason, DiscardRestoreOutcome,
    DiscardRestoreStatus, DiscardSummary,
};

fn joined(paths: &[String]) -> String {
    paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", ")
}

pub fn render(listing: &DiscardListing) -> String {
    let mut text = if listing.entries.is_empty() {
        format!("{}\n{}\n", copy::DISCARD_TITLE_LINE, copy::DISCARD_NONE)
    } else {
        let rows = listing.entries.iter().map(row).collect();
        let headers = [
            "ID",
            copy::COMMON_OPERATION.as_str(),
            copy::DISCARD_HEADER_CREATED.as_str(),
            copy::COMMON_FILES_HEADER.as_str(),
            copy::DISCARD_HEADER_BYTES.as_str(),
        ];
        render_table(&copy::DISCARD_TITLE_LINE, headers, rows)
    };
    let unreadable = &listing.unreadable_entries;
    if !unreadable.is_empty() {
        let line = copy::discard_unreadable(unreadable.len(), joined(unreadable));
        text.push_str(&format!("{line}\n"));
    }
    text
}

fn row(entry: &DiscardSummary) -> [String; 5] {
    [
        sanitize(&entry.id),
        texts::words(&entry.operation),
        entry.created_at.to_string(),
        entry.paths.len().to_string(),
        entry.byte_size.to_string(),
    ]
}

pub fn restored(outcome: &DiscardRestoreOutcome) -> String {
    let id = sanitize(&outcome.id);
    let restored = outcome.restored_paths.len();
    let line = match outcome.status {
        DiscardRestoreStatus::Applied => copy::discard_restored_line(id, restored),
        DiscardRestoreStatus::Conflicted => copy::discard_conflicted(
            id,
            restored,
            outcome.conflicted_paths.len(),
            outcome
                .conflicted_paths
                .iter()
                .map(|conflict| {
                    format!("{} ({})", sanitize(&conflict.path), sanitize(&conflict.reason))
                })
                .collect::<Vec<_>>()
                .join(", "),
        ),
    };
    let mut text = format!("{line}\n");
    let unstaged = &outcome.unstaged_paths;
    if !unstaged.is_empty() {
        let line = copy::discard_left_unstaged(unstaged.len(), joined(unstaged));
        text.push_str(&format!("{line}\n"));
    }
    let not_restored = &outcome.not_restored_paths;
    if !not_restored.is_empty() {
        let line = copy::discard_not_restored(not_restored.len(), joined(not_restored));
        text.push_str(&format!("{line}\n"));
    }
    text
}

pub fn deleted(id: &str) -> String {
    format!("{}\n", copy::discard_deleted(sanitize(id)))
}

pub fn note(capture: &DiscardCaptureOutcome) -> String {
    let mut text = String::new();
    if capture.discard_id.is_some() {
        text.push_str(&format!("{}\n", copy::DISCARD_AVAILABLE));
    }
    let unsaved = &capture.unsaved_paths;
    if !unsaved.is_empty() {
        let line = copy::discard_not_saved(unsaved.len(), joined(unsaved));
        text.push_str(&format!("{line}\n"));
    }
    if let Some(reason) = capture.not_saved {
        let note = match reason {
            DiscardNotSavedReason::TooManyPaths => copy::DISCARD_TOO_MANY_PATHS,
            DiscardNotSavedReason::TooLarge => copy::DISCARD_TOO_LARGE,
            DiscardNotSavedReason::Failed => copy::DISCARD_FAILED_LINE,
        };
        text.push_str(&format!("{note}\n"));
    }
    if capture.evicted > 0 {
        text.push_str(&format!("{}\n", copy::discard_evicted_line(capture.evicted)));
    }
    if let Some(warning) = &capture.cleanup_warning {
        text.push_str(&format!("{}\n", copy::discard_cleanup_warning_line(sanitize(warning))));
    }
    text
}
