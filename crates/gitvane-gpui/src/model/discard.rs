use std::path::PathBuf;

use shared_errors::{DiscardRejection, Error, MarkedFile, Result};
use shared_types::{
    DiscardCaptureOutcome, DiscardListing, DiscardOperation, DiscardSummary, HunkLineSelection,
    ResetOutcome, ResetRequest,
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
        MutationOperation::RemoveWorktree { worktree_path, force, .. } => {
            MutationOperation::RemoveWorktree {
                worktree_path,
                force,
                confirm_without_backup: true,
                confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
            }
        }
        MutationOperation::RemoveWorktreeWithBranch { request, force, .. } => {
            MutationOperation::RemoveWorktreeWithBranch {
                request,
                force,
                confirm_without_backup: true,
                confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
            }
        }
        MutationOperation::DiscardHunk { selection, .. } => {
            MutationOperation::DiscardHunk { selection, confirm_without_backup: true }
        }
        MutationOperation::StopBisect { worktree_path, force, .. } => {
            MutationOperation::StopBisect {
                worktree_path,
                force,
                confirm_without_backup: true,
                confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
            }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptText {
    pub title: &'static str,
    pub warning: &'static str,
    pub confirm: &'static str,
}

const SAVE_REQUIRED_TEXT: PromptText = PromptText {
    title: copy::DISCARD_SAVE_REQUIRED_TITLE,
    warning: copy::DISCARD_SAVE_REQUIRED_WARNING,
    confirm: copy::DISCARD_WITHOUT_BACKUP,
};

const CONFLICT_MARKERS_TEXT: PromptText = PromptText {
    title: copy::CONFLICT_MARKERS_TITLE,
    warning: copy::CONFLICT_MARKERS_WARNING,
    confirm: copy::CONFLICT_MARKERS_CONFIRM,
};

struct Refused {
    text: PromptText,
    paths: Vec<String>,
    reason: String,
    operations: Vec<MutationOperation>,
}

fn refused(error: &Error, operations: &[MutationOperation]) -> Option<Refused> {
    if let Error::ConflictMarkers { files } = error {
        return Some(Refused {
            text: CONFLICT_MARKERS_TEXT,
            paths: files.iter().map(ToString::to_string).collect(),
            reason: copy::CONFLICT_MARKERS_SUBJECT.to_owned(),
            operations: keeping_markers(operations, files),
        });
    }
    let (paths, reason) = save_required(error)?;
    let operations = retry_without_backup(operations, &paths);
    Some(Refused { text: SAVE_REQUIRED_TEXT, paths, reason, operations })
}

fn keeping_markers(
    operations: &[MutationOperation],
    files: &[MarkedFile],
) -> Vec<MutationOperation> {
    operations
        .iter()
        .filter(|operation| !matches!(operation, MutationOperation::ResolveConflicts { .. }))
        .cloned()
        .map(|operation| match operation {
            MutationOperation::StageFile { ref path }
                if !files.iter().any(|file| &file.path == path) =>
            {
                operation
            }
            operation @ (MutationOperation::StageFile { .. }
            | MutationOperation::StagePathspec { .. }
            | MutationOperation::ContinueMerge { .. }
            | MutationOperation::ContinueCherryPick {}
            | MutationOperation::ContinueRevert {}
            | MutationOperation::ContinueNativeRebase {}
            | MutationOperation::ContinueRebase { .. }
            | MutationOperation::ContinueBranchIntegrationMerge { .. }
            | MutationOperation::ContinueBranchIntegrationRebase { .. }) => {
                MutationOperation::KeepConflictMarkers { operation: Box::new(operation) }
            }
            operation => operation,
        })
        .collect()
}

#[derive(Debug)]
pub struct DiscardSaveRequired {
    pub text: PromptText,
    pub paths: Vec<String>,
    pub reason: String,
    pub path: PathBuf,
    pub retry: DiscardRetry,
}

pub fn save_required_plan(
    error: &Error,
    job: &'static str,
    failure: &'static str,
    operations: &[MutationOperation],
    path: PathBuf,
) -> Option<DiscardSaveRequired> {
    let Refused { text, paths, reason, operations } = refused(error, operations)?;
    let retry = DiscardRetry::Plan(OperationPlan { operations, job, failure });
    Some(DiscardSaveRequired { text, paths, reason, path, retry })
}

pub fn save_required_mutation(
    error: &Error,
    job: &'static str,
    failure: &'static str,
    operations: &[MutationOperation],
    follow: Option<WorkingSelection>,
    path: PathBuf,
) -> Option<DiscardSaveRequired> {
    if operations.iter().any(|operation| matches!(operation, MutationOperation::RevertFile { .. }))
    {
        return None;
    }
    let Refused { text, paths, reason, operations } = refused(error, operations)?;
    let retry = DiscardRetry::Mutation(WorkingMutation { job, failure, operations, follow });
    Some(DiscardSaveRequired { text, paths, reason, path, retry })
}

pub fn discard_capture(results: &[MutationResult]) -> Option<DiscardCaptureOutcome> {
    let outcome = results.iter().find_map(|result| match result {
        MutationResult::RestorePaths(outcome)
        | MutationResult::DiscardHunk(outcome)
        | MutationResult::RevertFile(outcome) => Some(outcome.clone()),
        MutationResult::ResetBranch(ResetOutcome { discard, .. }) => Some(discard.clone()),
        _ => None,
    })?;
    (outcome != DiscardCaptureOutcome::default()).then_some(outcome)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardMutationSummary {
    Files(usize),
    Lines(usize),
    Hunk,
    RevertedFile,
    ResetHard,
    Unknown,
}

impl DiscardMutationSummary {
    pub fn text(self) -> String {
        match self {
            Self::Files(count) => copy::discard_files_message(count),
            Self::Lines(count) => copy::discard_lines_message(count),
            Self::Hunk => copy::DISCARD_HUNK_MESSAGE.to_owned(),
            Self::RevertedFile => copy::FILE_REVERTED_MESSAGE.to_owned(),
            Self::ResetHard => copy::DISCARD_RESET_HARD_MESSAGE.to_owned(),
            Self::Unknown => copy::DISCARD_UNKNOWN_OPERATION_MESSAGE.to_owned(),
        }
    }
}

pub fn discard_summary(operations: &[MutationOperation]) -> DiscardMutationSummary {
    for operation in operations {
        match operation {
            MutationOperation::RestorePaths { paths, .. } => {
                return DiscardMutationSummary::Files(paths.len());
            }
            MutationOperation::DiscardHunk { selection, .. } => {
                return match &selection.lines {
                    HunkLineSelection::WholeHunk => DiscardMutationSummary::Hunk,
                    HunkLineSelection::Lines { line_indices } => {
                        DiscardMutationSummary::Lines(line_indices.len())
                    }
                };
            }
            MutationOperation::RevertFile { .. } => return DiscardMutationSummary::RevertedFile,
            MutationOperation::ResetBranch { .. } => return DiscardMutationSummary::ResetHard,
            _ => {}
        }
    }
    DiscardMutationSummary::Unknown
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
}

impl DiscardsModalModel {
    pub fn reset(&mut self) {
        self.status = DiscardsStatus::Loading;
        self.delete_confirm = None;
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
