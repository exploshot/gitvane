use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::feedback;
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Entity, FocusHandle, KeyDownEvent, MouseDownEvent, Render, ScrollEvent,
    ScrollHandle, WeakEntity, Window, div,
};
use providers::feedback::validate_attachments;
use shared_errors::Error;
use shared_types::{
    AppSettings, FeedbackAttachment, FeedbackKind, FeedbackLogPreview, FeedbackReceipt,
};
use store::SqlStore;
use tokio::runtime::Handle;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::operational_settings::{
    app_settings, remember_feedback_email, remember_feedback_identified,
};

use crate::atoms::{ActionHandler, FocusRing};
use crate::copy;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageSeverity, deliver_from_task, failure_detail};
use crate::model::{AttachedImage, FeedbackAction, FeedbackForm, FeedbackPending};
use crate::molecules::{FocusTrap, dismissable_overlay, window_layer};
use crate::organisms::{FeedbackDialogProps, feedback_dialog};
use crate::picker::{file_options, picked_paths};
use crate::runtime::jira_media::decode_image_within;
use crate::runtime::run_on;
use crate::theme;

const THUMBNAIL_OPERATION: &str = "feedback_thumbnail";

fn attached_image(attachment: FeedbackAttachment) -> Result<AttachedImage, Error> {
    let thumbnail = validate_attachments(std::slice::from_ref(&attachment))?
        .pop()
        .and_then(|bytes| decode_image_within(bytes, theme::FEEDBACK_THUMBNAIL_SIDE).ok());
    Ok(AttachedImage { attachment, thumbnail })
}

struct ViewCapture {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    scale_factor: f32,
}

pub struct FeedbackView {
    form: FeedbackForm,
    open: bool,
    focus: FocusHandle,
    focus_pending: bool,
    capture_pending: bool,
    capture_wanted: bool,
    focus_ring: FocusRing,
    log_scroll: ScrollHandle,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    handle: Handle,
    store: Option<Arc<SqlStore>>,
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
            capture_pending: false,
            capture_wanted: false,
            focus_ring: FocusRing::default(),
            log_scroll: ScrollHandle::new(),
            messages,
            jobs,
            handle,
            store: None,
        }
    }

    pub fn attach_store(&mut self, store: Arc<SqlStore>, cx: &mut Context<Self>) {
        match app_settings(&store) {
            Ok(settings) => {
                let remembered = self.form.remember_email(settings.feedback.last_email);
                self.form.set_anonymous(!settings.feedback.identified);
                if let Err(error) = remembered {
                    self.push(
                        MessageSeverity::Error,
                        copy::FEEDBACK_SETTINGS_LOAD_FAILED,
                        Some(failure_detail(&error)),
                        cx,
                    );
                }
            }
            Err(error) => self.push(
                MessageSeverity::Error,
                copy::FEEDBACK_SETTINGS_LOAD_FAILED,
                Some(failure_detail(&error)),
                cx,
            ),
        }
        self.store = Some(store);
    }

    fn remember_email(&mut self, email: String, cx: &mut Context<Self>) {
        if let Err(error) = self.form.remember_email(email.clone()) {
            return self.push(
                MessageSeverity::Error,
                copy::FEEDBACK_EMAIL_SAVE_FAILED,
                Some(failure_detail(&error)),
                cx,
            );
        }
        self.save_email(email, cx);
    }

    pub fn forget_email(&mut self, cx: &mut Context<Self>) {
        self.form.forget_email();
        self.save_email(String::new(), cx);
    }

    fn save_email(&mut self, email: String, cx: &mut Context<Self>) {
        self.persist(
            move |store| remember_feedback_email(store, &email),
            copy::FEEDBACK_EMAIL_SAVE_FAILED,
            cx,
        );
    }

    fn toggle_anonymous(&mut self, cx: &mut Context<Self>) {
        self.form.toggle_anonymous();
        let identified = !self.form.anonymous();
        self.persist(
            move |store| remember_feedback_identified(store, identified),
            copy::FEEDBACK_ANONYMOUS_SAVE_FAILED,
            cx,
        );
    }

    fn persist(
        &mut self,
        write: impl FnOnce(&SqlStore) -> shared_errors::Result<AppSettings> + Send + 'static,
        failure: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.store.clone() else {
            return self.push(
                MessageSeverity::Error,
                failure,
                Some(copy::FEEDBACK_STORE_UNAVAILABLE.to_owned()),
                cx,
            );
        };
        let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let saved = cx.background_spawn(async move { write(&store) });
            if let Err(error) = track(&jobs, &messages, copy::JOB_SAVING_SETTING, saved, cx).await {
                deliver_from_task(&messages, failure, Some(failure_detail(&error)), cx);
            }
        })
        .detach();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        let capture =
            !self.open && self.form.pending() == FeedbackPending::Idle && !self.form.has_view();
        self.open = true;
        self.focus_pending = true;
        self.capture_pending = false;
        self.capture_wanted = capture;
        if !capture && self.form.kinds().is_empty() {
            self.load_kinds(cx);
        }
        cx.notify();
    }

    pub(crate) fn take_capture_wanted(&mut self) -> bool {
        std::mem::take(&mut self.capture_wanted)
    }

    pub(crate) fn arm_capture(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.capture_pending = true;
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.form.locked() {
            return;
        }
        self.open = false;
        self.capture_pending = false;
        self.capture_wanted = false;
        self.form.remove_view();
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
                    Some(failure_detail(error)),
                    cx,
                );
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.kinds_loaded(outcome, cx));
            }
        })
        .detach();
    }

    fn attach_view(&mut self, capture: Result<ViewCapture, Error>, cx: &mut Context<Self>) {
        self.form.set_pending(FeedbackPending::Attaching);
        let (messages, jobs, handle) =
            (self.messages.clone(), self.jobs.clone(), self.handle.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let loaded = match capture {
                Ok(capture) => {
                    let work = run_on(&handle, async move {
                        let view = feedback::view_from_rgba(
                            capture.width,
                            capture.height,
                            capture.pixels,
                            capture.scale_factor,
                        )
                        .await?;
                        run_blocking(THUMBNAIL_OPERATION, move || attached_image(view)).await
                    });
                    track(&jobs, &messages, copy::FEEDBACK_JOB_VIEW, work, cx).await
                }
                Err(error) => Err(error),
            };
            if let Err(error) = &loaded {
                deliver_from_task(
                    &messages,
                    copy::FEEDBACK_VIEW_FAILED,
                    Some(failure_detail(error)),
                    cx,
                );
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.view_attached(loaded, cx));
            }
        })
        .detach();
    }

    fn view_attached(&mut self, loaded: Result<AttachedImage, Error>, cx: &mut Context<Self>) {
        self.form.set_pending(FeedbackPending::Idle);
        if let Ok(image) = loaded
            && let Err(error) = self.form.add_image(image)
        {
            self.push(
                MessageSeverity::Error,
                copy::FEEDBACK_VIEW_FAILED,
                Some(failure_detail(&error)),
                cx,
            );
        }
        if self.form.kinds().is_empty() {
            self.load_kinds(cx);
        }
        cx.notify();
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
                if let Some(email) = self.form.sent_email().map(str::to_owned) {
                    self.remember_email(email, cx);
                }
                self.form.clear_draft();
                self.open = false;
                let summary = format!("{} {}", copy::FEEDBACK_RECEIVED_WITH_ID, receipt.issue_id);
                self.push(MessageSeverity::Info, summary, None, cx);
            }
            Err(error) => {
                let detail = failure_detail(&error);
                let (severity, summary) = if self.form.mark_uncertain(&error) {
                    (MessageSeverity::Warning, copy::FEEDBACK_UNCERTAIN)
                } else {
                    (MessageSeverity::Error, copy::FEEDBACK_SUBMIT_FAILED)
                };
                self.push(severity, summary, Some(detail), cx);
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
        let picked = cx.prompt_for_paths(file_options(copy::FEEDBACK_IMAGE_PROMPT, true));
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
                let work = run_on(
                    &handle,
                    run_blocking(THUMBNAIL_OPERATION, move || {
                        paths
                            .iter()
                            .map(|path| feedback::image_from_file(path).and_then(attached_image))
                            .collect::<shared_errors::Result<Vec<_>>>()
                    }),
                );
                track(&jobs, &messages, copy::FEEDBACK_JOB_IMAGES, work, cx).await
            };
            if let Err(error) = &loaded {
                deliver_from_task(
                    &messages,
                    copy::FEEDBACK_IMAGES_FAILED,
                    Some(failure_detail(error)),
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

    fn images_loaded(&mut self, loaded: Result<Vec<AttachedImage>, Error>, cx: &mut Context<Self>) {
        self.form.set_pending(FeedbackPending::Idle);
        for image in loaded.into_iter().flatten() {
            if let Err(error) = self.form.add_image(image) {
                self.push(
                    MessageSeverity::Error,
                    copy::FEEDBACK_IMAGES_FAILED,
                    Some(failure_detail(&error)),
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
                    Some(failure_detail(error)),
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
                Some(failure_detail(&error)),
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
            FeedbackAction::ToggleAnonymous if !self.form.locked() => self.toggle_anonymous(cx),
            FeedbackAction::ForgetEmail if !self.form.locked() => self.forget_email(cx),
            FeedbackAction::Edit(field, text) if !self.form.locked() => {
                self.form.set_text(field, text)
            }
            FeedbackAction::SelectKind(index) if !self.form.locked() => {
                self.form.select_kind(index)
            }
            FeedbackAction::Remove(index) if !self.form.locked() => {
                self.form.remove_attachment(index)
            }
            FeedbackAction::ToggleAnonymous
            | FeedbackAction::ForgetEmail
            | FeedbackAction::Edit(..)
            | FeedbackAction::SelectKind(_)
            | FeedbackAction::Remove(_) => {}
        }
        cx.notify();
    }
}

impl Render for FeedbackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.form.take_retired_thumbnails() {
            cx.drop_image(image, Some(&mut *window));
        }
        if !self.open {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
        if std::mem::take(&mut self.capture_pending) {
            if window.supports_view_capture() {
                let capture = window
                    .render_to_image()
                    .map(|image| ViewCapture {
                        width: image.width(),
                        height: image.height(),
                        pixels: image.into_raw(),
                        scale_factor: window.scale_factor(),
                    })
                    .map_err(|error| {
                        tracing::warn!(%error, "{}", copy::FEEDBACK_VIEW_CAPTURE_LOG);
                        Error::FeedbackSnapshotFailed { reason: copy::FEEDBACK_VIEW_CAPTURE_REASON }
                    });
                self.attach_view(capture, cx);
            } else {
                self.load_kinds(cx);
            }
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
        window_layer(
            dismissable_overlay(
                dialog,
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.close(cx)),
            )
            .trap_focus(&self.focus)
            .on_escape(cx.listener(|this, _: &KeyDownEvent, _, cx| this.close(cx)))
            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify())),
            0,
        )
    }
}
