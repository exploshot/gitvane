use shared_errors::{Error, UndoRejection};
use shared_types::{UndoKind, UndoRequest, UndoStep, UndoStepStatus, UndoStepsListing};

use crate::copy;

#[derive(Debug, Clone)]
pub struct UndoConfirmation {
    pub step: UndoStep,
    pub request: UndoRequest,
    pub redo: bool,
    pub remotes: Vec<String>,
}

#[derive(Debug, Default)]
pub struct UndoModel {
    pub listing: Option<Result<UndoStepsListing, Error>>,
    pub confirmation: Option<UndoConfirmation>,
    pub busy: bool,
    pub epoch: u64,
}

impl UndoModel {
    pub fn step(&self, redo: bool) -> Result<&UndoStep, UndoRejection> {
        let listing = match &self.listing {
            Some(Ok(listing)) if !self.busy && listing.unreadable_entries.is_empty() => listing,
            _ => return Err(UndoRejection::EntryChanged),
        };
        let step = listing
            .entries
            .iter()
            .filter(|step| {
                if redo {
                    step.status == UndoStepStatus::Undone
                } else {
                    matches!(
                        step.status,
                        UndoStepStatus::Applied
                            | UndoStepStatus::Pending
                            | UndoStepStatus::Interrupted
                    )
                }
            })
            .max_by_key(|step| if redo { step.changed_at_ms } else { step.created_at_ms })
            .ok_or(if redo {
                UndoRejection::NothingToRedo
            } else {
                UndoRejection::NothingToUndo
            })?;
        if let Some(blocker) = listing.entries.iter().find(|entry| {
            matches!(entry.status, UndoStepStatus::Pending | UndoStepStatus::Interrupted)
                && entry.created_at_ms >= step.created_at_ms
        }) {
            return Err(UndoRejection::Interrupted { entry_id: blocker.entry_id.clone() });
        }
        Ok(step)
    }

    pub fn tooltip(&self, redo: bool) -> String {
        if self.busy {
            return copy::UNDO_BUSY.to_owned();
        }
        match &self.listing {
            None => copy::UNDO_LOADING.to_owned(),
            Some(Err(error)) => match error {
                Error::Undo { reason } => copy::undo_rejection(reason),
                _ => copy::UNDO_UNAVAILABLE.to_owned(),
            },
            Some(Ok(_)) => match self.step(redo) {
                Ok(step) => copy::undo_step(step, redo),
                Err(reason) => copy::undo_rejection(&reason),
            },
        }
    }
}

pub fn undo_request(step: &UndoStep) -> UndoRequest {
    UndoRequest {
        entry_id: Some(step.entry_id.clone()),
        expected_entry_oid: Some(step.expected_entry_oid.clone()),
        confirm_published: false,
    }
}

pub fn undo_moves_files(kind: UndoKind) -> bool {
    !matches!(
        kind,
        UndoKind::Commit
            | UndoKind::Amend
            | UndoKind::ResetSoft
            | UndoKind::ResetMixed
            | UndoKind::CreateTag
            | UndoKind::DeleteTag
    )
}
