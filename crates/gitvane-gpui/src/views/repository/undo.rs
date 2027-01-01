use std::path::Path;

use gpui::{AnyElement, App, Context, WeakEntity};
use shared_errors::{Error, UndoRejection};
use shared_types::{UndoRequest, UndoStep};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::{OpenRepositories, RepositoryState, RepositoryView};
use crate::copy;
use crate::messages::{MessageSeverity, push_note, push_severity};
use crate::model::{Listing, UndoConfirmation, WriteAction, undo_request};

impl RepositoryView {
    pub(super) fn load_undo_steps(&mut self, cx: &mut Context<Self>) {
        if self.kind().history_only() || !self.undo.read.request() {
            return;
        }
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.read_undo_steps(cx));
            }
        });
    }

    fn read_undo_steps(&mut self, cx: &mut Context<Self>) {
        self.undo.read.start();
        let reading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::ListUndoSteps {},
            ReadResult::into_list_undo_steps,
        );
        self.spawn_restore(reading, cx, move |view, result, cx| {
            let overtaken = view.undo.read.finish();
            if !view.undo.busy && !(overtaken && result.is_err()) {
                view.undo.listing = Some(result);
                cx.notify();
            }
            if overtaken {
                view.load_undo_steps(cx);
            }
        });
    }

    pub(super) fn start_undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        self.note_undo_waits(cx);
        if !self.undo_available() || self.undo.confirmation.is_some() {
            return;
        }
        match self.undo.step(redo).cloned() {
            Ok(step) => {
                let request = undo_request(&step);
                self.request_undo(step, request, redo, cx);
            }
            Err(reason) => {
                let line = ::texts::Label::sentence(move || copy::undo_rejection(&reason));
                self.warn(line, None, cx);
            }
        }
    }

    pub(super) fn undo_unavailable_reason(&self) -> Option<::texts::Text> {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            Some(copy::UNDO_UNAVAILABLE)
        } else if let Some(reason) = self.kind().refusal(WriteAction::Rebase) {
            Some(reason)
        } else if matches!(&self.state, RepositoryState::Ready(data) if data.operation().is_some())
        {
            Some(copy::UNDO_OPERATION_IN_PROGRESS)
        } else if self.commit_stop.is_some() {
            Some(copy::UNDO_WAITS_FOR_COMMIT)
        } else if self.undo.busy || self.ref_actions_pending() {
            Some(copy::UNDO_BUSY)
        } else {
            None
        }
    }

    fn commit_running_here(&self, cx: &App) -> bool {
        if self.commit_stop.is_some() {
            return true;
        }
        let RepositoryState::Ready(data) = &self.state else {
            return false;
        };
        let Listing::Listed(worktrees) = &data.worktrees else {
            return false;
        };
        cx.try_global::<OpenRepositories>().is_some_and(|open| {
            worktrees
                .iter()
                .map(|worktree| Path::new(&worktree.path))
                .filter(|path| *path != self.path)
                .filter_map(|path| open.0.get(path).and_then(WeakEntity::upgrade))
                .any(|view| view.read(cx).commit_stop.is_some())
        })
    }

    fn note_undo_waits(&self, cx: &mut Context<Self>) {
        if self.commit_running_here(cx) {
            push_note(&self.messages, copy::UNDO_WAITS_FOR_COMMIT, None, cx);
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
        if confirmation.step.moves_files {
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
        self.note_undo_waits(cx);
        let redo = confirmation.redo;
        let operation = if redo {
            MutationOperation::Redo { request: confirmation.request.clone() }
        } else {
            MutationOperation::Undo { request: confirmation.request.clone() }
        };
        let converting = if redo { MutationResult::into_redo } else { MutationResult::into_undo };
        self.undo.busy = true;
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
                        let opposite = UndoRequest { entry_id: None, ..outcome.opposite.clone() };
                        let step = outcome.step.clone();
                        let action = match outcome.discard_id.clone() {
                            Some(id) => super::discard::restore_discard_action(
                                view.messages.clone(),
                                view.jobs.clone(),
                                id,
                                view.path.clone(),
                                Self::restore_discard,
                                cx,
                            ),
                            None => view.retry_action(
                                if redo { copy::COMMON_UNDO } else { copy::COMMON_REDO },
                                cx,
                                move |view, cx| {
                                    view.request_undo(step.clone(), opposite.clone(), !redo, cx)
                                },
                            ),
                        };
                        let severity = if outcome.warnings.is_empty() {
                            MessageSeverity::Info
                        } else {
                            MessageSeverity::Warning
                        };
                        push_severity(
                            &view.messages,
                            severity,
                            ::texts::Label::sentence(move || copy::undo_result(&outcome, redo)),
                            None,
                            Some(action),
                            cx,
                        );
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
                        let line = ::texts::Label::sentence(move || copy::undo_rejection(&reason));
                        view.warn(line, None, cx);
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
