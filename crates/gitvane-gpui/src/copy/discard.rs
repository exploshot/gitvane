use super::DISCARDS_NO_PATHS;

use shared_types::{
    DiscardConflict, DiscardNotSavedReason, DiscardOperation, DiscardRestoreOutcome,
    DiscardRestoreStatus,
};

use super::scaled_bytes;

pub fn discard_files_message(count: usize) -> String {
    super::discard_files_done(count)
}

pub fn discard_lines_message(count: usize) -> String {
    super::discard_lines_done(count)
}

pub fn discard_evicted_detail(count: usize) -> String {
    super::discard_evicted(count)
}

pub fn discard_not_saved_detail(reason: DiscardNotSavedReason) -> &'static str {
    match reason {
        DiscardNotSavedReason::TooManyPaths => super::DISCARD_NOT_SAVED_PATHS.as_str(),
        DiscardNotSavedReason::TooLarge => super::DISCARD_NOT_SAVED_SIZE.as_str(),
        DiscardNotSavedReason::Failed => super::DISCARD_NOT_SAVED_FAILED.as_str(),
    }
}

pub fn discard_operation_label(operation: DiscardOperation) -> &'static str {
    match operation {
        DiscardOperation::Paths => super::DISCARD_OPERATION_FILES.as_str(),
        DiscardOperation::Hunk => "Hunk",
        DiscardOperation::ResetHard => super::DISCARD_OPERATION_RESET.as_str(),
        DiscardOperation::Merge => "Merge",
        DiscardOperation::Rebase => "Rebase",
    }
}

pub fn discard_row_size(bytes: u64) -> String {
    scaled_bytes(u128::from(bytes))
}

pub fn discard_row_files(paths: &[String]) -> String {
    match paths.split_first() {
        Some((first, [])) => first.clone(),
        Some((first, rest)) => super::discard_row_first_more(first, rest.len()),
        None => DISCARDS_NO_PATHS.to_owned(),
    }
}

pub fn discards_budget_line(used_bytes: u64, max_bytes: u64, retention_days: u32) -> String {
    super::discards_budget(
        scaled_bytes(u128::from(used_bytes)),
        scaled_bytes(u128::from(max_bytes)),
        retention_days,
    )
}

pub fn discards_unreadable_note(count: usize) -> String {
    super::discards_unreadable(count)
}

pub fn discard_restore_summary(outcome: &DiscardRestoreOutcome) -> String {
    match outcome.status {
        DiscardRestoreStatus::Applied => super::discard_restored(outcome.restored_paths.len()),
        DiscardRestoreStatus::Conflicted => super::discard_restored_conflicts(
            super::discard_restored(outcome.restored_paths.len()),
            outcome.conflicted_paths.len(),
        ),
    }
}

pub fn discard_conflict_line(conflict: &DiscardConflict) -> String {
    format!("{}: {}", conflict.path, conflict.reason)
}
