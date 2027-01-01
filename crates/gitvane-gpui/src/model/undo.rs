use shared_errors::{Error, UndoRejection};
use shared_types::{UndoRequest, UndoStep, UndoStepStatus, UndoStepsListing};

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
    pub loading: bool,
    pub outdated: bool,
    pub queued: bool,
}

impl UndoModel {
    pub fn request_read(&mut self) -> bool {
        if self.loading {
            self.outdated |= !self.queued;
            return false;
        }
        self.loading = true;
        self.queued = true;
        true
    }

    pub fn start_read(&mut self) {
        self.queued = false;
    }

    pub fn finish_read(&mut self) -> bool {
        self.loading = false;
        std::mem::take(&mut self.outdated)
    }

    pub fn step(&self, redo: bool) -> Result<&UndoStep, UndoRejection> {
        let listing = match &self.listing {
            Some(Ok(listing)) if !self.busy => listing,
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
                Ok(step) if redo => {
                    format!("{}. {}", copy::undo_step(step, redo), copy::REDO_ENDS_NOTE)
                }
                Ok(step) => copy::undo_step(step, redo),
                Err(reason) => copy::undo_rejection(&reason),
            },
        }
    }
}

pub fn undo_request(step: &UndoStep) -> UndoRequest {
    UndoRequest {
        entry_id: None,
        expected_entry_oid: Some(step.expected_entry_oid.clone()),
        confirm_published: false,
    }
}
