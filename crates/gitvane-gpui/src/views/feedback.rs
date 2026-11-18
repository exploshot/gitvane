use std::path::PathBuf;
use std::rc::Rc;

use gitvane_core::feedback;
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, Render, ScrollEvent,
    ScrollHandle, WeakEntity, Window, deferred, div,
};
use shared_errors::Error;
use shared_types::{FeedbackAttachment, FeedbackKind, FeedbackLogPreview, FeedbackReceipt};
use tokio::runtime::Handle;

use crate::atoms::{ActionHandler, FieldKey, FocusRing, field_key, pasted_text};
use crate::copy;
use crate::element_ids::KEY_ESCAPE;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageSeverity, deliver_from_task};
use crate::model::{FeedbackAction, FeedbackForm, FeedbackPending};
use crate::organisms::{FeedbackDialogProps, feedback_dialog};
use crate::picker::{file_options, picked_paths};
use crate::runtime::run_on;
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

pub struct FeedbackView {
    form: FeedbackForm,
    open: bool,
    focus: FocusHandle,
    focus_pending: bool,
    focus_ring: FocusRing,
    log_scroll: ScrollHandle,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    handle: Handle,
}

impl FeedbackView {
    pub fn new(
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        handle: Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            form: FeedbackForm::default(),
            open: false,
            focus: cx.focus_handle(),
            focus_pending: false,
            focus_ring: FocusRing::default(),
            log_scroll: ScrollHandle::new(),
            messages,
            jobs,
            handle,
        }
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.focus_pending = true;
        if self.form.kinds().is_empty() {
            self.load_kinds(cx);
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.form.locked() {
            return;
        }
        self.open = false;
        cx.notify();
    }

    fn load_kinds(&mut self, cx: &mut Context<Self>) {
        if self.form.pending() != FeedbackPending::Idle {
            return;
        }
        self.form.set_pending(FeedbackPending::Loading);
        let work = run_on(&self.handle, feedback::kinds());
        let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::FEEDBACK_JOB_LOAD, work, cx).await;
            if let Err(error) = &outcome {
                deliver_from_task(
                    &messages,
                    copy::FEEDBACK_LOAD_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.kinds_loaded(outcome, cx));
            }
        })
        .detach();
    }

    fn kinds_loaded(&mut self, outcome: Result<Vec<FeedbackKind>, Error>, cx: &mut Context<Self>) {
        self.form.set_pending(FeedbackPending::Idle);
        if let Ok(kinds) = outcome {
            self.form.set_kinds(kinds);
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.form.can_send() {
            return;
        }
        let Some(draft) = self.form.draft() else {
            return;
        };
        self.form.set_pending(FeedbackPending::Sending);
        let work = run_on(&self.handle, feedback::submit(draft));
        let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::FEEDBACK_JOB_SUBMIT, work, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.submitted(outcome, cx));
            }
        })
        .detach();
        cx.notify();
    }

    fn submitted(&mut self, outcome: Result<FeedbackReceipt, Error>, cx: &mut Context<Self>) {
        self.form.set_pending(FeedbackPending::Idle);
        match outcome {
            Ok(receipt) => {
                self.form.clear_draft();
                self.open = false;
                let summary = format!("{} {}", copy::FEEDBACK_RECEIVED_WITH_ID, receipt.issue_id);
                self.push(MessageSeverity::Info, summary, None, cx);
            }
            Err(error) => {
                let detail = error.to_string();
                if detail.contains(copy::FEEDBACK_UNCERTAIN_MARKER) {
                    self.form.mark_uncertain(true);
                    self.push(MessageSeverity::Warning, copy::FEEDBACK_UNCERTAIN, Some(detail), cx);
                } else {
                    self.push(
                        MessageSeverity::Error,
                        copy::FEEDBACK_SUBMIT_FAILED,
                        Some(detail),
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    fn push(
        &self,
        severity: MessageSeverity,
        summary: impl Into<gpui::SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.messages
            .update(cx, |messages, cx| messages.push_severity(severity, summary, detail, None, cx));
    }

    fn add_images(&mut self, cx: &mut Context<Self>) {
        if self.form.pending() != FeedbackPending::Idle || self.form.attachment_slots() == 0 {
            return;
        }
        let picked = cx.prompt_for_paths(file_options(copy::FEEDBACK_IMAGE_PROMPT));
        let slots = self.form.attachment_slots();
        let (messages, jobs, handle) =
            (self.messages.clone(), self.jobs.clone(), self.handle.clone());
        self.form.set_pending(FeedbackPending::Attaching);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let paths: Vec<PathBuf> =
                picked_paths(picked, &messages, cx).await.into_iter().take(slots).collect();
            let loaded = if paths.is_empty() {
                Ok(Vec::new())
            } else {
                let work = run_on(&handle, async move {
                    paths
                        .iter()
                        .map(|path| feedback::image_from_file(path))
                        .collect::<shared_errors::Result<Vec<_>>>()
                });
                track(&jobs, &messages, copy::FEEDBACK_JOB_IMAGES, work, cx).await
            };
            if let Err(error) = &loaded {
                deliver_from_task(
                    &messages,
                    copy::FEEDBACK_IMAGES_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.images_loaded(loaded, cx));
            }
        })
        .detach();
        cx.notify();
    }

    fn images_loaded(
        &mut self,
        loaded: Result<Vec<FeedbackAttachment>, Error>,
        cx: &mut Context<Self>,
    ) {
        self.form.set_pending(FeedbackPending::Idle);
        for attachment in loaded.into_iter().flatten() {
            if let Err(error) = self.form.add_attachment(attachment) {
                self.push(
                    MessageSeverity::Error,
                    copy::FEEDBACK_IMAGES_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn toggle_logs(&mut self, cx: &mut Context<Self>) {
        if self.form.has_logs() {
            self.form.remove_logs();
            cx.notify();
            return;
        }
        if self.form.pending() != FeedbackPending::Idle {
            return;
        }
        self.form.set_pending(FeedbackPending::Attaching);
        let work = run_on(&self.handle, async { feedback::log_preview() });
        let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let loaded = track(&jobs, &messages, copy::FEEDBACK_JOB_LOGS, work, cx).await;
            if let Err(error) = &loaded {
                deliver_from_task(
                    &messages,
                    copy::FEEDBACK_LOGS_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.logs_loaded(loaded, cx));
            }
        })
        .detach();
        cx.notify();
    }

    fn logs_loaded(&mut self, loaded: Result<FeedbackLogPreview, Error>, cx: &mut Context<Self>) {
        self.form.set_pending(FeedbackPending::Idle);
        if let Ok(preview) = loaded
            && let Err(error) = self.form.add_logs(preview.text, preview.attachment)
        {
            self.push(
                MessageSeverity::Error,
                copy::FEEDBACK_LOGS_FAILED,
                Some(error.to_string()),
                cx,
            );
        }
        cx.notify();
    }

    fn action(&mut self, action: FeedbackAction, cx: &mut Context<Self>) {
        match action {
            FeedbackAction::Close => self.close(cx),
            FeedbackAction::Submit => self.submit(cx),
            FeedbackAction::Reload => self.load_kinds(cx),
            FeedbackAction::AddImages => self.add_images(cx),
            FeedbackAction::ToggleLogs => self.toggle_logs(cx),
            FeedbackAction::ToggleAnonymous if !self.form.locked() => self.form.toggle_anonymous(),
            FeedbackAction::Focus(field) if !self.form.locked() => self.form.set_focus(Some(field)),
            FeedbackAction::SelectKind(index) if !self.form.locked() => {
                self.form.select_kind(index)
            }
            FeedbackAction::Remove(index) if !self.form.locked() => {
                self.form.remove_attachment(index)
            }
            FeedbackAction::ToggleAnonymous
            | FeedbackAction::Focus(_)
            | FeedbackAction::SelectKind(_)
            | FeedbackAction::Remove(_) => {}
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.key == KEY_ESCAPE {
            self.close(cx);
            return;
        }
        let Some(field) = self.form.focused().filter(|_| !self.form.locked()) else {
            return;
        };
        let multiline = field.multiline();
        let current = self.form.text(field).to_owned();
        if let Some(pasted) = pasted_text(&current, &event.keystroke, multiline, cx) {
            self.form.set_text(field, pasted);
            cx.notify();
            return;
        }
        match field_key(&current, &event.keystroke, multiline) {
            FieldKey::Submit => self.submit(cx),
            FieldKey::Next => self.form.focus_next(),
            FieldKey::Leave | FieldKey::Idle => {}
            FieldKey::Edit(edited) => self.form.set_text(field, edited),
        }
        cx.notify();
    }
}

impl Render for FeedbackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
        let view = cx.entity();
        let on_action: ActionHandler<FeedbackAction> = Rc::new(move |action, cx: &mut App| {
            view.update(cx, |view, cx| view.action(action, cx))
        });
        let dialog = feedback_dialog(
            FeedbackDialogProps {
                form: &self.form,
                log_scroll: &self.log_scroll,
                focus: &self.focus_ring,
                on_action: &on_action,
            },
            cx,
        );
        deferred(
            div()
                .absolute()
                .size_full()
                .occlude()
                .bg(theme::MODAL_SCRIM.rgba())
                .flex()
                .items_center()
                .justify_center()
                .key_context(TEXT_FIELD_CONTEXT)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close(cx);
                        window.prevent_default();
                    }),
                )
                .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                .child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(dialog),
                ),
        )
        .into_any_element()
    }
}
