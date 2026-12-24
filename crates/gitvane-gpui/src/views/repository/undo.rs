use gpui::{AnyElement, Context};
use shared_errors::{Error, UndoRejection};
use shared_types::{UndoRequest, UndoStep};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::messages::MessageSeverity;
use crate::model::{UndoConfirmation, undo_moves_files, undo_request};

impl RepositoryView {
    pub(super) fn load_undo_steps(&mut self, cx: &mut Context<Self>) {
        self.undo.epoch = self.undo.epoch.wrapping_add(1);
        let epoch = self.undo.epoch;
        self.undo.listing = None;
        let reading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::ListUndoSteps {},
            ReadResult::into_list_undo_steps,
        );
        self.spawn_loading(copy::UNDO_LOAD_JOB, reading, cx, move |view, result, _| {
            if view.undo.epoch == epoch {
                view.undo.listing = Some(result);
            }
        });
    }

    pub(super) fn start_undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if !self.undo_available() || self.undo.confirmation.is_some() {
            return;
        }
        match self.undo.step(redo).cloned() {
            Ok(step) => {
                let request = undo_request(&step);
                self.request_undo(step, request, redo, cx);
            }
            Err(reason) => self.warn(copy::undo_rejection(&reason), None, cx),
        }
    }

    pub(super) fn undo_unavailable_reason(&self) -> Option<&'static str> {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            Some(copy::UNDO_UNAVAILABLE)
        } else if matches!(&self.state, RepositoryState::Ready(data) if data.operation().is_some())
        {
            Some(copy::UNDO_OPERATION_IN_PROGRESS)
        } else if self.undo.busy || self.ref_actions_pending() {
            Some(copy::UNDO_BUSY)
        } else {
            None
        }
    }

    fn undo_available(&self) -> bool {
        self.undo_unavailable_reason().is_none()
    }

    fn request_undo(
        &mut self,
        step: UndoStep,
        request: UndoRequest,
        redo: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.undo_available() || self.undo.confirmation.is_some() || !self.release_source(cx) {
            return;
        }
        let confirmation = UndoConfirmation { step, request, redo, remotes: Vec::new() };
        if undo_moves_files(confirmation.step.kind) {
            self.show_undo_confirmation(confirmation, cx);
        } else {
            self.run_undo(confirmation, cx);
        }
    }

    fn show_undo_confirmation(&mut self, confirmation: UndoConfirmation, cx: &mut Context<Self>) {
        self.undo.confirmation = Some(confirmation);
        self.undo_modal.open();
        cx.notify();
    }

    pub(super) fn cancel_undo(&mut self, cx: &mut Context<Self>) {
        self.undo.confirmation = None;
        cx.notify();
    }

    pub(super) fn confirm_undo(&mut self, cx: &mut Context<Self>) {
        if !self.undo_available() {
            return;
        }
        if let Some(mut confirmation) = self.undo.confirmation.take() {
            confirmation.request.confirm_published = !confirmation.remotes.is_empty();
            self.run_undo(confirmation, cx);
        }
    }

    fn run_undo(&mut self, confirmation: UndoConfirmation, cx: &mut Context<Self>) {
        let redo = confirmation.redo;
        let operation = if redo {
            MutationOperation::Redo { request: confirmation.request.clone() }
        } else {
            MutationOperation::Undo { request: confirmation.request.clone() }
        };
        let converting = if redo { MutationResult::into_redo } else { MutationResult::into_undo };
        self.undo.busy = true;
        self.undo.epoch = self.undo.epoch.wrapping_add(1);
        self.undo.listing = None;
        let working = self.runtime.mutation_operation(self.path.clone(), operation, converting);
        self.spawn_tracked(
            if redo { copy::REDO_JOB } else { copy::UNDO_JOB },
            working,
            cx,
            move |view, result, cx| {
                view.undo.busy = false;
                match result {
                    Ok(outcome) => {
                        let opposite = outcome.opposite.clone();
                        let step = outcome.step.clone();
                        let action = view.retry_action(
                            if redo { copy::UNDO_LABEL } else { copy::REDO_LABEL },
                            cx,
                            move |view, cx| {
                                view.request_undo(step.clone(), opposite.clone(), !redo, cx)
                            },
                        );
                        let severity = if outcome.warnings.is_empty() {
                            MessageSeverity::Info
                        } else {
                            MessageSeverity::Warning
                        };
                        view.messages.update(cx, |messages, cx| {
                            messages.push_severity(
                                severity,
                                copy::undo_result(&outcome, redo),
                                None,
                                Some(action),
                                cx,
                            )
                        });
                        view.reload(cx);
                    }
                    Err(Error::Undo { reason: UndoRejection::NeedsConfirmation { remotes } }) => {
                        view.show_undo_confirmation(
                            UndoConfirmation { remotes, ..confirmation },
                            cx,
                        );
                        view.load_undo_steps(cx);
                    }
                    Err(Error::Undo { reason }) => {
                        view.warn(copy::undo_rejection(&reason), None, cx);
                        view.load_undo_steps(cx);
                    }
                    Err(error) => {
                        view.report_operation_error(
                            if redo { copy::REDO_FAILED } else { copy::UNDO_FAILED },
                            &error,
                            cx,
                        );
                        view.load_undo_steps(cx);
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn announce_integration(&mut self, cx: &mut Context<Self>) {
        let action = self.retry_action(copy::UNDO_LABEL, cx, |view, cx| view.start_undo(false, cx));
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(
                MessageSeverity::Info,
                copy::INTEGRATION_APPLIED,
                None,
                Some(action),
                cx,
            )
        });
    }

    pub(super) fn git_undo_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.undo.confirmation.as_ref().map(|confirmation| {
            crate::organisms::git_undo_modal(
                confirmation,
                &self.undo_modal.focus,
                &self.undo_modal.scroll,
                &self.operation_handler(cx),
            )
        })
    }
}
