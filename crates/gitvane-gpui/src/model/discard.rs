use std::path::PathBuf;

use shared_errors::{
    CHANGES_BY_HAND_CODE, CONFLICT_MARKERS_CODE, DiscardRejection, Error, IndexMark, Result,
    SAVE_REQUIRED_CODE, StashMutationRefusal,
};
use shared_types::{
    DiscardCaptureOutcome, DiscardListing, DiscardOperation, DiscardSummary, HunkLineSelection,
    ResetOutcome, ResetRequest,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};

use super::composer::ComposerAction;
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
        MutationOperation::AbortMerge { expected, discard, keep_changes, .. } => {
            MutationOperation::AbortMerge {
                expected,
                discard,
                keep_changes,
                confirm_without_backup: true,
                confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
            }
        }
        MutationOperation::AbortNativeRebase { keep_changes, .. } => {
            MutationOperation::AbortNativeRebase {
                keep_changes,
                confirm_without_backup: true,
                confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
            }
        }
        other => other,
    }
}

fn keeping_changes(operations: &[MutationOperation]) -> Vec<MutationOperation> {
    operations
        .iter()
        .cloned()
        .map(|operation| match operation {
            MutationOperation::AbortMerge {
                expected,
                discard,
                confirm_without_backup,
                confirmed_unsaved_paths,
                ..
            } => MutationOperation::AbortMerge {
                expected,
                discard,
                confirm_without_backup,
                confirmed_unsaved_paths,
                keep_changes: true,
            },
            MutationOperation::AbortNativeRebase {
                confirm_without_backup,
                confirmed_unsaved_paths,
                ..
            } => MutationOperation::AbortNativeRebase {
                keep_changes: true,
                confirm_without_backup,
                confirmed_unsaved_paths,
            },
            other => other,
        })
        .collect()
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
    pub title: ::texts::Text,
    pub warning: ::texts::Text,
    pub confirm: ::texts::Text,
    pub paths: Vec<String>,
    pub reason: String,
    pub path: PathBuf,
    pub retry: DiscardRetry,
    pub action: Option<ComposerAction>,
}

fn keeping_markers(
    operations: &[MutationOperation],
    named: impl Fn(&str) -> bool,
) -> Vec<MutationOperation> {
    operations
        .iter()
        .filter(|operation| {
            !matches!(
                operation,
                MutationOperation::ResolveConflicts { .. }
                    | MutationOperation::ResolveBranchIntegrationConflicts { .. }
            )
        })
        .cloned()
        .map(|operation| match &operation {
            MutationOperation::StageFile { path } if !named(path) => operation,
            _ => operation.keeping_markers(),
        })
        .collect()
}

fn refused(
    error: &Error,
    operations: &[MutationOperation],
    path: PathBuf,
    retry: impl FnOnce(Vec<MutationOperation>) -> DiscardRetry,
) -> Option<DiscardSaveRequired> {
    let by_hand = match error {
        Error::Discard { reason: DiscardRejection::ChangesByHand { paths } } => Some(paths.clone()),
        Error::RemoteCall { message, .. } if error.code() == CHANGES_BY_HAND_CODE => {
            Some(vec![message.clone()])
        }
        _ => None,
    };
    if let Some(paths) = by_hand {
        return Some(DiscardSaveRequired {
            title: copy::ABORT_CHANGES_TITLE,
            warning: copy::ABORT_CHANGES_WARNING,
            confirm: copy::ABORT_CHANGES_CONFIRM,
            paths,
            reason: copy::ABORT_CHANGES_SUBJECT.to_owned(),
            path,
            retry: retry(keeping_changes(operations)),
            action: None,
        });
    }
    if let Error::StashMutationRefused {
        reason: StashMutationRefusal::MarkedFilesChanged { mark, paths },
        ..
    } = error
        && *mark != IndexMark::SparseCheckout
    {
        let mut unmarking = vec![MutationOperation::ClearIndexMarks { paths: paths.clone() }];
        unmarking.extend_from_slice(operations);
        return Some(DiscardSaveRequired {
            title: copy::MARKED_FILES_TITLE,
            warning: copy::MARKED_FILES_WARNING,
            confirm: copy::MARKED_FILES_CONFIRM,
            paths: paths.clone(),
            reason: error.to_string(),
            path,
            retry: retry(unmarking),
            action: None,
        });
    }
    let marked = match error {
        Error::ConflictMarkers { files } => Some((
            files.iter().map(ToString::to_string).collect(),
            keeping_markers(operations, |path| files.iter().any(|file| file.path == path)),
        )),
        Error::RemoteCall { message, .. } if error.code() == CONFLICT_MARKERS_CODE => Some((
            vec![message.clone()],
            keeping_markers(operations, |path| message.contains(path)),
        )),
        _ => None,
    };
    if let Some((paths, operations)) = marked {
        return Some(DiscardSaveRequired {
            title: copy::CONFLICT_MARKERS_TITLE,
            warning: copy::CONFLICT_MARKERS_WARNING,
            confirm: copy::CONFLICT_MARKERS_CONFIRM,
            paths,
            reason: copy::CONFLICT_MARKERS_SUBJECT.to_owned(),
            path,
            retry: retry(operations),
            action: None,
        });
    }
    let aborting = operations.iter().all(|operation| {
        matches!(
            operation,
            MutationOperation::AbortMerge { .. } | MutationOperation::AbortNativeRebase { .. }
        )
    });
    let (paths, reason) = match error {
        Error::RemoteCall { message, .. } if aborting && error.code() == SAVE_REQUIRED_CODE => {
            (Vec::new(), message.clone())
        }
        _ => save_required(error)?,
    };
    let retry = retry(retry_without_backup(operations, &paths));
    Some(DiscardSaveRequired {
        title: copy::DISCARD_SAVE_REQUIRED_TITLE,
        warning: copy::DISCARD_SAVE_REQUIRED_WARNING,
        confirm: copy::DISCARD_WITHOUT_BACKUP,
        paths,
        reason,
        path,
        retry,
        action: None,
    })
}

pub fn save_required_plan(
    error: &Error,
    job: ::texts::Text,
    failure: ::texts::Text,
    operations: &[MutationOperation],
    path: PathBuf,
) -> Option<DiscardSaveRequired> {
    refused(error, operations, path, |operations| {
        DiscardRetry::Plan(OperationPlan { operations, job, failure })
    })
}

pub fn save_required_mutation(
    error: &Error,
    job: ::texts::Text,
    failure: ::texts::Text,
    operations: &[MutationOperation],
    follow: Option<WorkingSelection>,
    path: PathBuf,
) -> Option<DiscardSaveRequired> {
    if operations.iter().any(|operation| matches!(operation, MutationOperation::RevertFile { .. }))
    {
        return None;
    }
    refused(error, operations, path, |operations| {
        DiscardRetry::Mutation(WorkingMutation { job, failure, operations, follow })
    })
}

pub fn discard_capture(results: &[MutationResult]) -> Option<DiscardCaptureOutcome> {
    let outcome = results.iter().find_map(|result| match result {
        MutationResult::RestorePaths(outcome)
        | MutationResult::DiscardHunk(outcome)
        | MutationResult::RevertFile(outcome) => Some(outcome.clone()),
        MutationResult::ResetBranch(ResetOutcome { discard, .. }) => Some(discard.clone()),
        MutationResult::AbortMerge(merge) => Some(merge.discard.clone()),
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
