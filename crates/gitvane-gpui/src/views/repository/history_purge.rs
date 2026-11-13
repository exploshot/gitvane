use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, KeyDownEvent, MouseButton, MouseDownEvent, Stateful, WeakEntity, Window,
};
use shared_errors::Error;
use shared_types::history_purge::{PurgeReport, PurgeRequest, RefScope};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::{JobOutcome, track};
use crate::messages::deliver_from_task;
use crate::model::{
    PurgeAction, PurgeRefusal, PurgeTarget, literal_path, purge_job_id, repository_name,
};
use crate::organisms::{PurgeHandler, history_purge_panel, purge_typed_text};
use crate::runtime::RuntimeFuture;

const PURGE_POLL_INTERVAL: Duration = Duration::from_millis(500);

impl RepositoryView {
    pub(super) fn purge_action(&mut self, action: PurgeAction, cx: &mut Context<Self>) {
        match action {
            PurgeAction::Open => self.open_history_purge(None, cx),
            PurgeAction::Close => self.history_purge.close(),
            PurgeAction::Focus(field) => self.history_purge.focus(Some(field)),
            PurgeAction::ToggleAllRefs => self.history_purge.toggle_all_refs(),
            PurgeAction::ToggleKeepEmpty => self.history_purge.toggle_keep_empty(),
            PurgeAction::ToggleGitignore => self.history_purge.toggle_gitignore(),
            PurgeAction::ToggleFinalizeConfirmed => self.history_purge.toggle_finalize_confirmed(),
            PurgeAction::Back => self.history_purge.back(),
            PurgeAction::ToggleBlob(index) => self.history_purge.toggle_blob(index),
            PurgeAction::ApplyBlobs => self.history_purge.apply_blobs(),
            PurgeAction::Preview => match self.history_purge.start_preview() {
                Ok(request) => self.spawn_purge(request, cx),
                Err(refusal) => self.refuse_purge(refusal, cx),
            },
            PurgeAction::Run => match self.history_purge.start_run(&self.path) {
                Ok(request) => self.spawn_purge(request, cx),
                Err(refusal) => self.refuse_purge(refusal, cx),
            },
            PurgeAction::AuditSize => match self.history_purge.start_size_audit() {
                Ok(scope) => self.spawn_purge_size_audit(scope, cx),
                Err(refusal) => self.refuse_purge(refusal, cx),
            },
            PurgeAction::LoadPrevious => self.spawn_purge_previous(cx),
            PurgeAction::Undo(target) => self.undo_purge(target, cx),
            PurgeAction::Finalize(target) => self.finalize_purge(target, cx),
        }
        cx.notify();
    }

    pub(super) fn open_history_purge(&mut self, path: Option<&str>, cx: &mut Context<Self>) {
        if repository_name(&self.path).is_none() {
            self.refuse_purge(PurgeRefusal::NoName, cx);
            return;
        }
        let literal = match path.map(literal_path).transpose() {
            Ok(literal) => literal,
            Err(refusal) => {
                self.refuse_purge(refusal, cx);
                return;
            }
        };
        self.close_panels();
        match literal {
            None => self.history_purge.open(),
            Some(path) => self.history_purge.open_literal(path),
        }
    }

    fn refuse_purge(&mut self, refusal: PurgeRefusal, cx: &mut Context<Self>) {
        self.refuse_management(refusal.line(), cx);
    }

    fn spawn_purge(&mut self, request: PurgeRequest, cx: &mut Context<Self>) {
        let dry_run = request.dry_run;
        let label = if dry_run { copy::JOB_PREVIEWING_PURGE } else { copy::JOB_PURGING_HISTORY };
        let job = self.jobs.update(cx, |jobs, cx| jobs.start(label, cx));
        let running = self.runtime.purge_history(self.path.clone(), request, purge_job_id(job));
        let settled = Rc::new(Cell::new(false));
        self.spawn_purge_progress(job, Rc::clone(&settled), cx);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = running.await;
            settled.set(true);
            let finished = if outcome.is_ok() { JobOutcome::Finished } else { JobOutcome::Failed };
            if let Err(error) = jobs.update(cx, |jobs, cx| jobs.finish(job, finished, cx)) {
                deliver_from_task(&messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.settle_purge(dry_run, outcome, cx));
            }
        })
        .detach();
    }

    fn spawn_purge_progress(&mut self, job: u64, settled: Rc<Cell<bool>>, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            while !settled.get() {
                cx.background_executor().timer(PURGE_POLL_INTERVAL).await;
                match runtime.job_progress(purge_job_id(job)).await {
                    Ok(progress) => {
                        let reported = jobs.update(cx, |jobs, cx| {
                            if settled.get() {
                                return Ok(());
                            }
                            jobs.report(job, progress.completed_units, progress.total_units, cx)
                        });
                        if let Err(error) = reported {
                            deliver_from_task(
                                &messages,
                                copy::JOB_UNTRACKED,
                                Some(error.to_string()),
                                cx,
                            );
                            return;
                        }
                    }
                    Err(Error::JobNotFound { .. }) => {}
                    Err(error) => {
                        deliver_from_task(
                            &messages,
                            copy::HISTORY_PURGE_PROGRESS_FAILED,
                            Some(error.to_string()),
                            cx,
                        );
                        return;
                    }
                }
            }
        })
        .detach();
    }

    fn settle_purge(
        &mut self,
        dry_run: bool,
        outcome: shared_errors::Result<PurgeReport>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(report) if dry_run => self.history_purge.finish_preview(report),
            Ok(report) => {
                self.history_purge.finish_run(report);
                self.announce(copy::HISTORY_PURGE_DONE, cx);
                self.reload(cx);
            }
            Err(error) => {
                self.history_purge.fail();
                let summary = if dry_run {
                    copy::HISTORY_PURGE_PREVIEW_FAILED
                } else {
                    copy::HISTORY_PURGE_FAILED
                };
                self.report_operation_error(summary, &error, cx);
            }
        }
        cx.notify();
    }

    fn spawn_purge_size_audit(&mut self, scope: RefScope, cx: &mut Context<Self>) {
        let reading = self.runtime.history_size(self.path.clone(), scope);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_AUDITING_HISTORY_SIZE, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(size) => view.history_purge.set_size(size),
                        Err(error) => {
                            view.history_purge.fail_size_audit();
                            view.report_operation_error(
                                copy::HISTORY_PURGE_SIZE_FAILED,
                                &error,
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn spawn_purge_previous(&mut self, cx: &mut Context<Self>) {
        let reading = self.runtime.history_purges(self.path.clone());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LISTING_PURGES, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(manifests) => view.history_purge.set_previous(manifests),
                        Err(error) => {
                            view.report_operation_error(copy::HISTORY_PURGE_LIST_FAILED, &error, cx)
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn undo_purge(&mut self, target: PurgeTarget, cx: &mut Context<Self>) {
        match self.history_purge.start_undo(target) {
            Ok(purge_id) => {
                let working = self.runtime.undo_history_purge(self.path.clone(), purge_id);
                self.spawn_purge_housekeeping(
                    copy::JOB_UNDOING_PURGE,
                    copy::HISTORY_PURGE_UNDO_FAILED,
                    copy::HISTORY_PURGE_UNDONE,
                    working,
                    cx,
                );
            }
            Err(refusal) => self.refuse_purge(refusal, cx),
        }
    }

    fn finalize_purge(&mut self, target: PurgeTarget, cx: &mut Context<Self>) {
        match self.history_purge.start_finalize(target) {
            Ok(purge_id) => {
                let working = self.runtime.finalize_history_purge(self.path.clone(), purge_id);
                self.spawn_purge_housekeeping(
                    copy::JOB_FINALIZING_PURGE,
                    copy::HISTORY_PURGE_FINALIZE_FAILED,
                    copy::HISTORY_PURGE_FINALIZED,
                    working,
                    cx,
                );
            }
            Err(refusal) => self.refuse_purge(refusal, cx),
        }
    }

    fn spawn_purge_housekeeping<T: Send + 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        done: &'static str,
        working: RuntimeFuture<T>,
        cx: &mut Context<Self>,
    ) {
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, working, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(_) => {
                            view.history_purge.finish_housekeeping();
                            view.announce(done, cx);
                            view.reload(cx);
                        }
                        Err(error) => {
                            view.history_purge.fail();
                            view.report_operation_error(failure, &error, cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn history_purge_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<gpui::Div>> {
        if !self.history_purge.is_open() || !matches!(self.state, RepositoryState::Ready(_)) {
            return None;
        }
        let name = repository_name(&self.path)?;
        let entity = cx.entity();
        let handler: PurgeHandler = Rc::new(move |action: PurgeAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.purge_action(action, cx))
        });
        let can_run = self.history_purge.can_run(&self.path);
        Some(
            history_purge_panel(&self.history_purge, name, can_run, &handler)
                .track_focus(&self.history_purge_focus)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window: &mut Window, cx| {
                        window.focus(&this.history_purge_focus, cx)
                    }),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    let typed = purge_typed_text(&this.history_purge, &event.keystroke);
                    if let (Some(field), Some(text)) = (this.history_purge.focused(), typed) {
                        this.history_purge.set_text(field, text);
                        cx.notify();
                    }
                })),
        )
    }
}
