use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Entity, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, Render, WeakEntity, Window, div,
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
use crate::model::{FlowAction, FlowDialog, FlowField, FlowLibraryModel, FlowListing};
use crate::molecules::{CentreTabView, centre_bar, centre_tab, tab_track, untitled_panel_header};
use crate::organisms::flow_library;
use crate::runtime::RuntimeFuture;

pub struct AgentsView {
    backend: FlowBackend,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    focus: FocusHandle,
    model: FlowLibraryModel,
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
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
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
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, work, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(listing) => {
                    view.messages.update(cx, |messages, cx| messages.dismiss_group(group, cx));
                    view.model.apply(listing);
                    cx.notify();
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
            });
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.model.dialog() {
            Some(FlowDialog::New) => {
                let work = self.backend.create(self.model.text(FlowField::NewName).to_owned());
                self.run(
                    copy::JOB_CREATING_FLOW,
                    copy::FLOWS_CREATE_FAILED,
                    copy::FLOWS_ACTION_GROUP,
                    work,
                    cx,
                );
            }
            Some(FlowDialog::Import) => {
                let work = self.backend.import(self.model.text(FlowField::ImportText).to_owned());
                self.run(
                    copy::JOB_IMPORTING_FLOW,
                    copy::FLOWS_IMPORT_FAILED,
                    copy::FLOWS_ACTION_GROUP,
                    work,
                    cx,
                );
            }
            None => {}
        }
    }

    fn flow_action(&mut self, action: FlowAction, cx: &mut Context<Self>) {
        match action {
            FlowAction::Focus(field) => self.model.focus(Some(field)),
            FlowAction::OpenDialog(dialog) => self.model.open_dialog(dialog),
            FlowAction::CloseDialog => self.model.close_dialog(),
            FlowAction::SubmitDialog => self.submit(cx),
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
        let multiline = field == FlowField::ImportText;
        match field_key(self.model.text(field), &event.keystroke, multiline) {
            FieldKey::Edit(text) => self.model.set_text(field, text),
            FieldKey::Submit if field == FlowField::NewName => self.submit(cx),
            FieldKey::Leave if self.model.dialog().is_some() => self.model.close_dialog(),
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
