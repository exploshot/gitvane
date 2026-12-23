use shared_errors::{DiscardRejection, Error, Result};
use shared_types::{
    DiscardCaptureOutcome, DiscardListing, DiscardOperation, DiscardRestoreOutcome, DiscardSummary,
    HunkLineSelection, ResetOutcome, ResetRequest,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};

use super::operations::OperationPlan;
use super::times::relative_long;
use super::working_tree::{WorkingMutation, WorkingSelection};
use crate::copy;

fn without_backup(
    operation: MutationOperation,
    confirmed_unsaved_paths: &[String],
) -> MutationOperation {
    match operation {
        MutationOperation::RestorePaths { paths, .. } => MutationOperation::RestorePaths {
            paths,
            confirm_without_backup: true,
            confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
        },
        MutationOperation::DiscardHunk { selection, .. } => {
            MutationOperation::DiscardHunk { selection, confirm_without_backup: true }
        }
        MutationOperation::ResetBranch { request } => MutationOperation::ResetBranch {
            request: ResetRequest {
                confirm_without_backup: true,
                confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
                ..request
            },
        },
        other => other,
    }
}

fn retry_without_backup(
    operations: &[MutationOperation],
    confirmed_unsaved_paths: &[String],
) -> Vec<MutationOperation> {
    operations
        .iter()
        .cloned()
        .map(|operation| without_backup(operation, confirmed_unsaved_paths))
        .collect()
}

fn save_required(error: &Error) -> Option<(Vec<String>, String)> {
    match error {
        Error::Discard { reason: DiscardRejection::SaveRequired { paths, reason } } => {
            Some((paths.clone(), reason.clone()))
        }
        _ => None,
    }
}

#[derive(Debug)]
pub enum DiscardRetry {
    Plan(OperationPlan),
    Mutation(WorkingMutation),
}

#[derive(Debug)]
pub struct DiscardSaveRequired {
    pub paths: Vec<String>,
    pub reason: String,
    pub retry: DiscardRetry,
}

pub fn save_required_plan(
    error: &Error,
    job: &'static str,
    failure: &'static str,
    checkout: bool,
    operations: &[MutationOperation],
) -> Option<DiscardSaveRequired> {
    let (paths, reason) = save_required(error)?;
    let retry = OperationPlan {
        operations: retry_without_backup(operations, &paths),
        job,
        failure,
        checkout,
    };
    Some(DiscardSaveRequired { paths, reason, retry: DiscardRetry::Plan(retry) })
}

pub fn save_required_mutation(
    error: &Error,
    job: &'static str,
    failure: &'static str,
    operations: &[MutationOperation],
    follow: Option<WorkingSelection>,
) -> Option<DiscardSaveRequired> {
    let (paths, reason) = save_required(error)?;
    let retry = WorkingMutation {
        job,
        failure,
        operations: retry_without_backup(operations, &paths),
        follow,
    };
    Some(DiscardSaveRequired { paths, reason, retry: DiscardRetry::Mutation(retry) })
}

pub fn discard_capture(results: &[MutationResult]) -> Option<DiscardCaptureOutcome> {
    let outcome = results.iter().find_map(|result| match result {
        MutationResult::RestorePaths(outcome) | MutationResult::DiscardHunk(outcome) => {
            Some(outcome.clone())
        }
        MutationResult::ResetBranch(ResetOutcome { discard, .. }) => Some(discard.clone()),
        _ => None,
    })?;
    (outcome != DiscardCaptureOutcome::default()).then_some(outcome)
}

pub fn discard_summary(operations: &[MutationOperation]) -> String {
    let found = operations.iter().find_map(|operation| match operation {
        MutationOperation::RestorePaths { paths, .. } => {
            Some(copy::discard_files_message(paths.len()))
        }
        MutationOperation::DiscardHunk { selection, .. } => Some(match &selection.lines {
            HunkLineSelection::WholeHunk => copy::DISCARD_HUNK_MESSAGE.to_owned(),
            HunkLineSelection::Lines { line_indices } => {
                copy::discard_lines_message(line_indices.len())
            }
        }),
        MutationOperation::ResetBranch { .. } => Some(copy::DISCARD_RESET_HARD_MESSAGE.to_owned()),
        _ => None,
    });
    match found {
        Some(summary) => summary,
        None => copy::DISCARD_RESET_HARD_MESSAGE.to_owned(),
    }
}

#[derive(Debug, Default, Clone)]
pub enum DiscardsStatus {
    #[default]
    Loading,
    Ready(DiscardListing),
    Failed,
}

#[derive(Debug, Default)]
pub struct DiscardsModalModel {
    status: DiscardsStatus,
    delete_confirm: Option<String>,
    restore_result: Option<(String, DiscardRestoreOutcome)>,
}

impl DiscardsModalModel {
    pub fn reset(&mut self) {
        self.status = DiscardsStatus::Loading;
        self.delete_confirm = None;
        self.restore_result = None;
    }

    pub fn apply(&mut self, listing: Result<DiscardListing>) {
        self.status = match listing {
            Ok(listing) => DiscardsStatus::Ready(listing),
            Err(_) => DiscardsStatus::Failed,
        };
        self.delete_confirm = None;
    }

    pub fn status(&self) -> &DiscardsStatus {
        &self.status
    }

    pub fn entries(&self) -> &[DiscardSummary] {
        match &self.status {
            DiscardsStatus::Ready(listing) => &listing.entries,
            DiscardsStatus::Loading | DiscardsStatus::Failed => &[],
        }
    }

    pub fn unreadable_entries(&self) -> &[String] {
        match &self.status {
            DiscardsStatus::Ready(listing) => &listing.unreadable_entries,
            DiscardsStatus::Loading | DiscardsStatus::Failed => &[],
        }
    }

    pub fn budget(&self) -> Option<(u64, u64, u32)> {
        match &self.status {
            DiscardsStatus::Ready(listing) => {
                Some((listing.budget_bytes_used, listing.budget_bytes_max, listing.retention_days))
            }
            DiscardsStatus::Loading | DiscardsStatus::Failed => None,
        }
    }

    pub fn ask_delete(&mut self, id: String) {
        self.delete_confirm = Some(id);
    }

    pub fn cancel_delete(&mut self) {
        self.delete_confirm = None;
    }

    pub fn delete_confirm(&self) -> Option<&str> {
        self.delete_confirm.as_deref()
    }

    pub fn take_delete_confirm(&mut self) -> Option<String> {
        self.delete_confirm.take()
    }

    pub fn remove_entry(&mut self, id: &str) {
        if let DiscardsStatus::Ready(listing) = &mut self.status {
            listing.entries.retain(|entry| entry.id != id);
        }
        if self.restore_result.as_ref().is_some_and(|(restored, _)| restored == id) {
            self.restore_result = None;
        }
    }

    pub fn set_restore_result(&mut self, id: String, outcome: DiscardRestoreOutcome) {
        self.restore_result = Some((id, outcome));
    }

    pub fn restore_result(&self) -> Option<(&str, &DiscardRestoreOutcome)> {
        self.restore_result.as_ref().map(|(id, outcome)| (id.as_str(), outcome))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscardsModalAction {
    Close,
    Restore(String),
    AskDelete(String),
    ConfirmDelete,
    CancelDelete,
}

#[derive(Debug, Clone)]
pub struct DiscardRow {
    pub id: String,
    pub operation: DiscardOperation,
    pub files: String,
    pub size: String,
    pub time: String,
}

pub fn discard_rows(entries: &[DiscardSummary], now: i64) -> Vec<DiscardRow> {
    entries
        .iter()
        .map(|entry| DiscardRow {
            id: entry.id.clone(),
            operation: entry.operation,
            files: copy::discard_row_files(&entry.paths),
            size: copy::discard_row_size(entry.byte_size),
            time: relative_long(now, entry.created_at),
        })
        .collect()
}
