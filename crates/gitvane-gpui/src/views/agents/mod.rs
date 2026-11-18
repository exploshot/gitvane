use std::path::Path;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Entity, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, PathPromptOptions, Render, WeakEntity, Window, div,
};

use super::settings::report_to;
use crate::atoms::{
    ActionHandler, FieldKey, SurfaceVariant, field_key, heading, muted_text, pasted_text, surface,
};
use workspace_runtime::flows;

use crate::copy;
use crate::element_ids::{AGENTS_TAB_FLOWS_ID, AGENTS_VIEW_SELECTOR};
use crate::flow_backend::FlowBackend;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageKind};
use crate::model::times::epoch_seconds;
use crate::model::{
    FlowAction, FlowField, FlowLibraryModel, FlowListing, FlowTab, RepositoryChoice, RunDraft,
};
use crate::molecules::{CentreTabView, centre_bar, centre_tab, tab_track, untitled_panel_header};
use crate::organisms::{flow_header_actions, flow_library, flow_run_dialog};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::TEXT_FIELD_CONTEXT;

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

    pub fn set_repositories(
        &mut self,
        choices: Vec<RepositoryChoice>,
        active: Option<&Path>,
        cx: &mut Context<Self>,
    ) {
        self.model.set_repositories(choices, active);
        cx.notify();
    }

    pub fn prepare_run(&mut self, draft: RunDraft, cx: &mut Context<Self>) {
        self.model.prepare_run(draft);
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.model.pending() {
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
                        view.messages.update(cx, |messages, cx| messages.dismiss_group(group, cx));
                        let opened = listing.opened.clone();
                        view.model.apply(listing);
                        if let Some(id) = opened {
                            view.load_record(id, cx);
                        }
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

    fn load_runs(&mut self, flow_id: String, cx: &mut Context<Self>) {
        let work = self.backend.executions(flow_id.clone());
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_RUNS, work, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                match outcome {
                    Ok(executions) => {
                        view.messages.update(cx, |messages, cx| {
                            messages.dismiss_group(copy::FLOW_RUNS_GROUP, cx)
                        });
                        view.model.apply_executions(&flow_id, executions);
                    }
                    Err(error) => report_to(
                        &view.messages,
                        copy::FLOW_RUNS_GROUP,
                        MessageKind::FlowLibraryFailed,
                        None,
                        copy::FLOW_RUNS_FAILED,
                        error.to_string(),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_runs(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.model.selected_id().map(str::to_owned) {
            self.load_runs(id, cx);
        }
    }

    fn load_record(&mut self, id: String, cx: &mut Context<Self>) {
        let work = self.backend.record(id);
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_OPENING_FLOW, work, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                match outcome {
                    Ok(record) => {
                        view.messages.update(cx, |messages, cx| {
                            messages.dismiss_group(copy::FLOWS_OPEN_GROUP, cx)
                        });
                        view.model.set_record(record);
                    }
                    Err(error) => report_to(
                        &view.messages,
                        copy::FLOWS_OPEN_GROUP,
                        MessageKind::FlowLibraryFailed,
                        None,
                        copy::FLOWS_OPEN_FAILED,
                        error.to_string(),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_run(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_start() {
            return;
        }
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let work = match self.model.start_request() {
            Ok((flow_id, version, package)) => self.backend.start(flow_id, version, package),
            Err(error) => {
                report_to(
                    &messages,
                    copy::FLOWS_START_GROUP,
                    MessageKind::FlowLibraryFailed,
                    None,
                    copy::FLOWS_START_FAILED,
                    error.to_string(),
                    cx,
                );
                return;
            }
        };
        self.model.set_pending(true);
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_STARTING_FLOW, work, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                view.model.set_pending(false);
                match outcome {
                    Ok(execution) => {
                        view.messages.update(cx, |messages, cx| {
                            messages.dismiss_group(copy::FLOWS_START_GROUP, cx)
                        });
                        view.model.close_run();
                        let flow_id = execution.flow_id.clone();
                        view.model.show_started(execution);
                        view.load_runs(flow_id, cx);
                    }
                    Err(error) => report_to(
                        &view.messages,
                        copy::FLOWS_START_GROUP,
                        MessageKind::FlowLibraryFailed,
                        None,
                        copy::FLOWS_START_FAILED,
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

    fn submit_import(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_import() {
            return;
        }
        let work = self.backend.import_yaml(self.model.text(FlowField::ImportText).to_owned());
        self.run(
            copy::JOB_IMPORTING_FLOW,
            copy::FLOWS_IMPORT_FAILED,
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
        let (backend, jobs, messages) =
            (self.backend.clone(), self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome: Result<Option<String>, (&'static str, String)> = async {
                let paths = picked
                    .await
                    .map_err(|error| (copy::FLOWS_PICK_FAILED, error.to_string()))?
                    .map_err(|error| (copy::FLOWS_PICK_FAILED, error.to_string()))?;
                let Some(path) = paths.and_then(|paths| paths.into_iter().next()) else {
                    return Ok(None);
                };
                track(&jobs, &messages, copy::JOB_READING_FLOW_FILE, backend.read_file(path), cx)
                    .await
                    .map(Some)
                    .map_err(|error| (copy::FLOWS_IMPORT_FAILED, error.to_string()))
            }
            .await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                view.model.set_pending(false);
                match outcome {
                    Ok(Some(text)) if view.model.importing() => {
                        view.model.set_text(FlowField::ImportText, text);
                    }
                    Ok(Some(_) | None) => {}
                    Err((failure, reason)) => report_to(
                        &view.messages,
                        copy::FLOWS_ACTION_GROUP,
                        MessageKind::FlowLibraryFailed,
                        None,
                        failure,
                        reason,
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn flow_action(&mut self, action: FlowAction, cx: &mut Context<Self>) {
        match action {
            FlowAction::OpenImport
            | FlowAction::PickImportFile
            | FlowAction::SubmitImport
            | FlowAction::Duplicate(_)
            | FlowAction::SetArchived { .. }
                if self.model.pending() => {}
            FlowAction::Focus(field) => self.model.focus(Some(field)),
            FlowAction::OpenNew => self.model.open_new(),
            FlowAction::CloseNew => self.model.close_new(),
            FlowAction::Create => self.submit(cx),
            FlowAction::OpenImport => self.model.open_import(),
            FlowAction::CloseImport => self.model.close_import(),
            FlowAction::SubmitImport => self.submit_import(cx),
            FlowAction::PickImportFile => self.pick_import(cx),
            FlowAction::Open(id) => {
                self.model.select(id.clone());
                self.load_record(id, cx);
            }
            FlowAction::Back => self.model.deselect(),
            FlowAction::OpenRun => self.model.open_run(),
            FlowAction::CloseRun => self.model.close_run(),
            FlowAction::TogglePlan => self.model.toggle_plan(),
            FlowAction::SelectRepository(index) => self.model.select_repository(index),
            FlowAction::StartRun => self.start_run(cx),
            FlowAction::SelectTab(tab) => {
                self.model.select_tab(tab);
                if tab == FlowTab::Runs {
                    self.refresh_runs(cx);
                }
            }
            FlowAction::SelectExecution(id) => self.model.select_execution(&id),
            FlowAction::SetRunFilter(filter) => self.model.set_run_filter(filter),
            FlowAction::RefreshRuns => self.refresh_runs(cx),
            FlowAction::Duplicate(id) => {
                let work = self.backend.duplicate(id);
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
        let multiline = field.multiline();
        if let Some(text) = pasted_text(self.model.text(field), &event.keystroke, multiline, cx) {
            let admitted = if field == FlowField::ImportText {
                flows::ensure_yaml_within_limit(&text)
            } else {
                Ok(())
            };
            match admitted {
                Ok(()) => self.model.set_text(field, text),
                Err(error) => report_to(
                    &self.messages,
                    copy::FLOWS_ACTION_GROUP,
                    MessageKind::FlowLibraryFailed,
                    None,
                    copy::FLOWS_IMPORT_FAILED,
                    error.to_string(),
                    cx,
                ),
            }
            cx.notify();
            return;
        }
        match field_key(self.model.text(field), &event.keystroke, multiline) {
            FieldKey::Edit(text) => self.model.set_text(field, text),
            FieldKey::Submit if field == FlowField::NewName => self.submit(cx),
            FieldKey::Leave if self.model.run().is_open() => self.model.close_run(),
            FieldKey::Leave if self.model.creating() => self.model.close_new(),
            FieldKey::Leave if self.model.importing() => self.model.close_import(),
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

    fn header(&self, on_action: &ActionHandler<FlowAction>) -> Div {
        untitled_panel_header()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(heading(copy::AGENTS_TITLE))
                    .child(muted_text(copy::FLOWS_SUBTITLE)),
            )
            .children(flow_header_actions(&self.model, on_action))
    }
}

impl Render for AgentsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let on_action: ActionHandler<FlowAction> =
            Rc::new(move |action, cx| entity.update(cx, |view, cx| view.flow_action(action, cx)));
        let bar = centre_bar(vec![tab_track(vec![self.flows_tab(cx)]).into_any_element()], vec![]);
        let island = surface(SurfaceVariant::Island)
            .size_full()
            .debug_selector(|| AGENTS_VIEW_SELECTOR.to_owned())
            .track_focus(&self.focus)
            .when(self.model.focused().is_some(), |view| view.key_context(TEXT_FIELD_CONTEXT))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| window.focus(&this.focus, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key_down(event, cx)))
            .child(self.header(&on_action))
            .child(bar)
            .child(flow_library(&self.model, epoch_seconds(SystemTime::now()), &on_action));
        div().size_full().child(island).children(flow_run_dialog(&self.model, &on_action))
    }
}
