use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Entity, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, PathPromptOptions, Render, WeakEntity, Window,
};

use super::settings::report_to;
use crate::atoms::{
    ActionHandler, FieldKey, SurfaceVariant, field_key, heading, muted_text, surface,
};
use crate::copy;
use crate::element_ids::{AGENTS_TAB_FLOWS_ID, AGENTS_VIEW_SELECTOR};
use crate::flow_backend::FlowBackend;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageKind};
use crate::model::{FlowAction, FlowField, FlowLibraryModel, FlowListing};
use crate::molecules::{CentreTabView, centre_bar, centre_tab, tab_track, untitled_panel_header};
use crate::organisms::flow_library;
use crate::runtime::RuntimeFuture;
use crate::shortcuts::TEXT_FIELD_CONTEXT;

pub struct AgentsView {
    backend: FlowBackend,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    focus: FocusHandle,
    model: FlowLibraryModel,
    loaded: bool,
}

impl AgentsView {
    pub fn new(
        backend: FlowBackend,
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            messages,
            jobs,
            focus: cx.focus_handle(),
            model: FlowLibraryModel::default(),
            loaded: false,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.loaded || self.model.pending() {
            return;
        }
        let work = self.backend.load();
        self.run(
            copy::JOB_LOADING_FLOWS,
            copy::FLOWS_LOAD_FAILED,
            copy::FLOWS_LOAD_GROUP,
            work,
            cx,
        );
    }

    fn run(
        &mut self,
        label: &'static str,
        failure: &'static str,
        group: &'static str,
        work: RuntimeFuture<FlowListing>,
        cx: &mut Context<Self>,
    ) {
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        self.model.set_pending(true);
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, work, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                view.model.set_pending(false);
                match outcome {
                    Ok(listing) => {
                        view.loaded = true;
                        view.messages.update(cx, |messages, cx| messages.dismiss_group(group, cx));
                        view.model.apply(listing);
                    }
                    Err(error) => report_to(
                        &view.messages,
                        group,
                        MessageKind::FlowLibraryFailed,
                        None,
                        failure,
                        error.to_string(),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_create() {
            return;
        }
        let work = self.backend.create(self.model.text(FlowField::NewName).to_owned());
        self.run(
            copy::JOB_CREATING_FLOW,
            copy::FLOWS_CREATE_FAILED,
            copy::FLOWS_ACTION_GROUP,
            work,
            cx,
        );
    }

    fn pick_import(&mut self, cx: &mut Context<Self>) {
        self.model.set_pending(true);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(copy::FLOWS_IMPORT_PROMPT.into()),
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = match picked.await {
                Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(Some(path)) => {
                    let work = view.backend.import(path);
                    view.run(
                        copy::JOB_IMPORTING_FLOW,
                        copy::FLOWS_IMPORT_FAILED,
                        copy::FLOWS_ACTION_GROUP,
                        work,
                        cx,
                    );
                }
                Ok(None) => {
                    view.model.set_pending(false);
                    cx.notify();
                }
                Err(reason) => {
                    view.model.set_pending(false);
                    report_to(
                        &view.messages,
                        copy::FLOWS_ACTION_GROUP,
                        MessageKind::FlowLibraryFailed,
                        None,
                        copy::FLOWS_PICK_FAILED,
                        reason,
                        cx,
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn flow_action(&mut self, action: FlowAction, cx: &mut Context<Self>) {
        match action {
            FlowAction::Import | FlowAction::Duplicate { .. } | FlowAction::SetArchived { .. }
                if self.model.pending() => {}
            FlowAction::Focus(field) => self.model.focus(Some(field)),
            FlowAction::OpenNew => self.model.open_new(),
            FlowAction::CloseNew => self.model.close_new(),
            FlowAction::Create => self.submit(cx),
            FlowAction::Import => self.pick_import(cx),
            FlowAction::Open(id) => self.model.select(id),
            FlowAction::Duplicate { id, name } => {
                let work = self.backend.duplicate(id, name);
                self.run(
                    copy::JOB_DUPLICATING_FLOW,
                    copy::FLOWS_DUPLICATE_FAILED,
                    copy::FLOWS_ACTION_GROUP,
                    work,
                    cx,
                );
            }
            FlowAction::SetArchived { id, archived } => {
                let (label, failure) = if archived {
                    (copy::JOB_ARCHIVING_FLOW, copy::FLOWS_ARCHIVE_FAILED)
                } else {
                    (copy::JOB_RESTORING_FLOW, copy::FLOWS_RESTORE_FAILED)
                };
                let work = self.backend.set_archived(id, archived);
                self.run(label, failure, copy::FLOWS_ACTION_GROUP, work, cx);
            }
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(field) = self.model.focused() else {
            return;
        };
        match field_key(self.model.text(field), &event.keystroke, false) {
            FieldKey::Edit(text) => self.model.set_text(field, text),
            FieldKey::Submit if field == FlowField::NewName => self.submit(cx),
            FieldKey::Leave if self.model.creating() => self.model.close_new(),
            FieldKey::Submit | FieldKey::Next | FieldKey::Leave | FieldKey::Idle => return,
        }
        cx.notify();
    }

    fn flows_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = CentreTabView {
            id: AGENTS_TAB_FLOWS_ID,
            label: copy::AGENTS_SURFACE_FLOWS,
            count: Some(self.model.count()),
            selected: true,
        };
        centre_tab(
            &tab,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.model.deselect();
                cx.notify();
            }),
        )
        .into_any_element()
    }

    fn header(&self) -> Div {
        untitled_panel_header()
            .child(heading(copy::AGENTS_TITLE))
            .child(muted_text(copy::FLOWS_SUBTITLE))
    }
}

impl Render for AgentsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let on_action: ActionHandler<FlowAction> =
            Rc::new(move |action, cx| entity.update(cx, |view, cx| view.flow_action(action, cx)));
        let bar = centre_bar(vec![tab_track(vec![self.flows_tab(cx)]).into_any_element()], vec![]);
        surface(SurfaceVariant::Island)
            .flex_1()
            .debug_selector(|| AGENTS_VIEW_SELECTOR.to_owned())
            .track_focus(&self.focus)
            .when(self.model.focused().is_some(), |view| view.key_context(TEXT_FIELD_CONTEXT))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| window.focus(&this.focus, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key_down(event, cx)))
            .child(self.header())
            .child(bar)
            .child(flow_library(&self.model, &on_action))
    }
}
