use std::rc::Rc;

use gitvane_core::pull_request_text::{PullRequestText, TextWrite};
use gpui::{AnyElement, App, Context, Entity, FocusHandle, Window};
use shared_errors::{Error, Result};

use super::repository::modal_focus::ModalFocus;
use crate::atoms::{ActionHandler, SharedClickHandler};
use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with};
use crate::messages::MessageCentre;
use crate::model::{PullRequestTextAction, PullRequestTextForm, TextTarget};
use crate::organisms::pull_request_text_modal;
use crate::runtime::PullRequestTextAccess;

pub struct PullRequestTextEditor {
    form: PullRequestTextForm,
    modal: ModalFocus,
    previous_focus: Option<FocusHandle>,
    access: Option<PullRequestTextAccess>,
}

impl PullRequestTextEditor {
    pub fn new(cx: &mut App) -> Self {
        Self {
            form: PullRequestTextForm::default(),
            modal: ModalFocus::new(cx),
            previous_focus: None,
            access: None,
        }
    }

    pub fn shown(&self) -> bool {
        self.form.shown().is_some()
    }

    pub fn holds_text(&self) -> bool {
        self.form.holds_text()
    }

    pub fn typed_texts(&self) -> impl Iterator<Item = &str> {
        self.form.typed_texts()
    }

    pub fn discard(&mut self) {
        self.form.discard();
    }

    fn follow_focus(&mut self, window: &mut Window, cx: &mut App) {
        if self.shown() {
            if !self.modal.focus.contains_focused(window, cx) && self.previous_focus.is_none() {
                self.previous_focus = window.focused(cx);
            }
            self.modal.take_focus(window, cx);
        } else if let Some(previous) = self.previous_focus.take() {
            window.focus(&previous, cx);
        }
    }
}

pub trait PullRequestTextHost: Sized + 'static {
    fn text_editor(&mut self) -> &mut PullRequestTextEditor;
    fn text_jobs(&self) -> (Entity<BackgroundJobs>, Entity<MessageCentre>);
    fn text_saved(&mut self, cx: &mut Context<Self>);
}

pub fn edit_text_click<H: PullRequestTextHost>(
    access: impl Fn(&H) -> Result<PullRequestTextAccess> + 'static,
    target: TextTarget,
    cx: &Context<H>,
) -> SharedClickHandler {
    let host = cx.entity().downgrade();
    Rc::new(move |_, _, cx| {
        if let Some(host) = host.upgrade() {
            host.update(cx, |host, cx| {
                let access = access(host);
                edit_pull_request_text(host, access, target.clone(), cx);
            });
        }
    })
}

fn report<H: PullRequestTextHost>(
    host: &H,
    summary: &'static str,
    error: &Error,
    cx: &mut Context<H>,
) {
    let (_, messages) = host.text_jobs();
    messages.update(cx, |messages, cx| messages.push_error(summary, error, cx));
}

fn edit_pull_request_text<H: PullRequestTextHost>(
    host: &mut H,
    access: Result<PullRequestTextAccess>,
    target: TextTarget,
    cx: &mut Context<H>,
) {
    let access = match access {
        Ok(access) => access,
        Err(error) => return report(host, copy::PR_TEXT_LOAD_FAILED, &error, cx),
    };
    host.text_editor().modal.open();
    if host.text_editor().form.reopen(&target) {
        cx.notify();
        return;
    }
    host.text_editor().access = Some(access.clone());
    let reading = access.read(target.clone());
    let (jobs, messages) = host.text_jobs();
    spawn_tracked_with(
        jobs,
        messages,
        Some(copy::JOB_LOADING_PR_TEXT),
        JobTracking::finished(),
        reading,
        cx,
        move |host: &mut H, outcome: Result<PullRequestText>, cx| {
            match outcome {
                Ok(text) => host.text_editor().form.receive(target, text),
                Err(error) => report(host, copy::PR_TEXT_LOAD_FAILED, &error, cx),
            }
            cx.notify();
        },
    );
}

fn save_pull_request_text<H: PullRequestTextHost>(host: &mut H, cx: &mut Context<H>) {
    let Some(access) = host.text_editor().access.clone() else {
        return;
    };
    let (target, seen, new) = match host.text_editor().form.begin_save() {
        Ok(Some(begun)) => begun,
        Ok(None) => return,
        Err(error) => return report(host, copy::PR_TEXT_FAILED, &error, cx),
    };
    let writing = access.write(target, seen, new);
    let (jobs, messages) = host.text_jobs();
    spawn_tracked_with(
        jobs,
        messages,
        Some(copy::JOB_PR_TEXT),
        JobTracking::finished(),
        writing,
        cx,
        |host: &mut H, outcome: Result<TextWrite>, cx| {
            match outcome {
                Ok(written) => {
                    if written == TextWrite::Unsure {
                        let (_, messages) = host.text_jobs();
                        messages.update(cx, |messages, cx| {
                            messages.push(copy::PR_TEXT_UNSURE, None, cx)
                        });
                    }
                    host.text_editor().form.finish_save(Some(written));
                    host.text_saved(cx);
                }
                Err(error) => {
                    host.text_editor().form.finish_save(None);
                    report(host, copy::PR_TEXT_FAILED, &error, cx);
                }
            }
            cx.notify();
        },
    );
}

pub fn pull_request_text_view<H: PullRequestTextHost>(
    host: &mut H,
    window: &mut Window,
    cx: &mut Context<H>,
) -> Option<AnyElement> {
    host.text_editor().follow_focus(window, cx);
    let view = cx.entity().downgrade();
    let handler: ActionHandler<PullRequestTextAction> = Rc::new(move |action, cx| {
        if let Some(view) = view.upgrade() {
            view.update(cx, |host, cx| {
                match action {
                    PullRequestTextAction::Save => save_pull_request_text(host, cx),
                    action => host.text_editor().form.apply(&action),
                }
                cx.notify();
            });
        }
    });
    let editor = host.text_editor();
    pull_request_text_modal(&editor.form, &editor.modal.focus, &editor.modal.scroll, &handler)
}
