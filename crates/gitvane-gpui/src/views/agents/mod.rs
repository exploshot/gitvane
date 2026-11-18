use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClickEvent, Context, Div, Entity, FocusHandle, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Render, Stateful, WeakEntity,
    Window, div,
};

use super::settings::report_to;
use crate::atoms::{
    ActionHandler, FieldKey, field_key, pasted_text, split_gutter, split_pane_handle,
};
use workspace_runtime::flows;

use crate::copy;
use crate::element_ids::{AGENTS_VIEW_SELECTOR, INSPECTOR_SPLIT_HANDLE_ID, SPLIT_HANDLE_ID};
use crate::flow_backend::FlowBackend;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageKind, MessageSeverity};
use crate::model::times::epoch_seconds;
use crate::model::{
    CanvasBounds, DragOutcome, FlowAction, FlowCanvasSession, FlowField, FlowLibraryModel,
    FlowListing, FlowTab, HALF, Rect, RepositoryChoice, RunDraft, SplitSide, step_node,
};
use crate::organisms::{
    CanvasAction, CanvasHandler, FlowDesigner, flow_rail, flow_run_dialog, flow_side_panel,
    flow_workspace,
};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use shared_types::flow::FlowRecord;

pub struct AgentsView {
    backend: FlowBackend,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    focus: FocusHandle,
    model: FlowLibraryModel,
    canvas: FlowCanvasSession,
    canvas_bounds: CanvasBounds,
    canvas_focus: FocusHandle,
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
            canvas: FlowCanvasSession::default(),
            canvas_bounds: Rc::new(Cell::new(Rect::default())),
            canvas_focus: cx.focus_handle(),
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
        let prepared = self.model.prepare_run(draft);
        self.report_edit(prepared, cx);
        if let Some(name) = self.model.held_run() {
            let summary = copy::flow_unsaved_blocks(name);
            self.warn(summary, cx);
        }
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
                        if let Some(id) = view.model.apply(listing) {
                            view.open_flow(id, cx);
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

    fn open_flow(&mut self, id: String, cx: &mut Context<Self>) {
        self.load_runs(id.clone(), cx);
        self.load_record(id, cx);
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
                        let reconciled = view.model.set_record(record);
                        view.report_edit(reconciled, cx);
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

    fn warn(&self, summary: String, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(MessageSeverity::Warning, summary, None, None, cx)
        });
    }

    fn report_edit(&self, result: shared_errors::Result<()>, cx: &mut Context<Self>) {
        if let Err(error) = result {
            report_to(
                &self.messages,
                copy::FLOW_EDIT_GROUP,
                MessageKind::FlowEditRejected,
                None,
                copy::FLOW_EDIT_REJECTED,
                error.to_string(),
                cx,
            );
        }
    }

    fn validate(&mut self, cx: &mut Context<Self>) {
        match self.model.validate() {
            Ok(()) => self
                .messages
                .update(cx, |messages, cx| messages.dismiss_group(copy::FLOW_EDIT_GROUP, cx)),
            Err(error) => report_to(
                &self.messages,
                copy::FLOW_EDIT_GROUP,
                MessageKind::FlowEditRejected,
                None,
                copy::FLOW_VALIDATE_REJECTED,
                error.to_string(),
                cx,
            ),
        }
    }

    fn persist(
        &mut self,
        label: &'static str,
        failure: &'static str,
        work: RuntimeFuture<FlowRecord>,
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
                    Ok(_) => {
                        view.messages.update(cx, |messages, cx| {
                            messages.dismiss_group(copy::FLOW_SAVE_GROUP, cx)
                        });
                        view.reload(cx);
                    }
                    Err(error) => report_to(
                        &view.messages,
                        copy::FLOW_SAVE_GROUP,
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

    fn save_draft(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_save_draft() {
            return;
        }
        if let Some(definition) = self.model.draft_request() {
            let work = self.backend.save_draft(definition);
            self.persist(copy::JOB_SAVING_DRAFT, copy::FLOW_SAVE_DRAFT_FAILED, work, cx);
        }
    }

    fn save_version(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_save_version() {
            return;
        }
        if let Some(id) = self.model.selected_id().map(str::to_owned) {
            let work = self.backend.save_version(id);
            self.persist(copy::JOB_SAVING_VERSION, copy::FLOW_SAVE_VERSION_FAILED, work, cx);
        }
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
        if !matches!(action, FlowAction::ToggleMore) {
            self.model.close_more();
        }
        if !matches!(action, FlowAction::Focus(_)) {
            let committed = self.model.blur_step_text();
            self.report_edit(committed, cx);
        }
        if action.needs_saved_draft()
            && let Some(name) = self.model.unsaved_name()
        {
            let summary = copy::flow_unsaved_blocks(name);
            self.warn(summary, cx);
            cx.notify();
            return;
        }
        match action {
            FlowAction::OpenImport
            | FlowAction::PickImportFile
            | FlowAction::SubmitImport
            | FlowAction::Duplicate(_)
            | FlowAction::SetArchived { .. }
                if self.model.pending() => {}
            FlowAction::Focus(field) => {
                let committed = self.model.focus(Some(field));
                self.report_edit(committed, cx);
            }
            FlowAction::OpenNew => self.model.open_new(),
            FlowAction::CloseNew => self.model.close_new(),
            FlowAction::Create => self.submit(cx),
            FlowAction::OpenImport => self.model.open_import(),
            FlowAction::CloseImport => self.model.close_import(),
            FlowAction::SubmitImport => self.submit_import(cx),
            FlowAction::PickImportFile => self.pick_import(cx),
            FlowAction::Open(id) => {
                self.model.select(id.clone());
                self.open_flow(id, cx);
            }
            FlowAction::SelectStep(id) => self.model.select_step(id),
            FlowAction::AddNode(kind) => {
                let centre = self.canvas.viewport().to_world(self.canvas_centre());
                let result = self.model.add_node(kind, centre);
                self.report_edit(result, cx);
            }
            FlowAction::DeleteSelected => {
                let result = self.model.delete_selected();
                self.report_edit(result, cx);
            }
            FlowAction::SaveDraft => self.save_draft(cx),
            FlowAction::SaveVersion => self.save_version(cx),
            FlowAction::Validate => self.validate(cx),
            FlowAction::Discard => {
                let discarded = self.model.discard();
                self.report_edit(discarded, cx);
            }
            FlowAction::CycleProvider => {
                let result = self.model.cycle_provider();
                self.report_edit(result, cx);
            }
            FlowAction::Adjust { stepper, increase } => {
                let result = self.model.adjust(stepper, increase);
                self.report_edit(result, cx);
            }
            FlowAction::Disconnect { from, outcome } => {
                let result = self.model.disconnect(&from, &outcome);
                self.report_edit(result, cx);
            }
            FlowAction::ShowRun(id) => self.model.show_run(&id),
            FlowAction::ToggleInspector => self.model.panes_mut().toggle_inspector(),
            FlowAction::ToggleMore => self.model.toggle_more(),
            FlowAction::CloseMore => self.model.close_more(),
            FlowAction::ToggleSection(section) => self.model.toggle_section(section),
            FlowAction::OpenRun => {
                let opened = self.model.open_run();
                self.report_edit(opened, cx);
            }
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

    fn canvas_centre(&self) -> (f32, f32) {
        let area = self.canvas_bounds.get();
        (area.width * HALF, area.height * HALF)
    }

    fn canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        let Some(count) = self.model.working().map(|definition| definition.nodes.len()) else {
            return;
        };
        let mut picked = None;
        let mut edit = Ok(());
        match action {
            CanvasAction::Wheel { delta_y, .. } => self.canvas.wheel(delta_y),
            CanvasAction::DragBegin(point) => {
                edit = self.model.focus(None);
                self.canvas.begin_drag(point);
            }
            CanvasAction::DragMove(point) => self.canvas.drag_to(point),
            CanvasAction::DragEnd => match self.canvas.end_drag() {
                DragOutcome::Idle => {}
                DragOutcome::Selected(slot) => picked = Some(slot),
                DragOutcome::Moved { slot, position } => {
                    edit = self.model.move_node(slot, position)
                }
                DragOutcome::Connected { from, outcome, to } => {
                    edit = self.model.connect(from, outcome, to)
                }
            },
            CanvasAction::Jump(world) => self.canvas.jump_to(world),
            CanvasAction::Fit => self.canvas.fit(),
            CanvasAction::Step(delta) => {
                picked = step_node(count, self.model.step_slot(), delta);
                if let Some(index) = picked {
                    self.canvas.reveal(index);
                }
            }
            CanvasAction::Delete => {
                if self.model.focused().is_none() {
                    edit = self.model.delete_selected();
                }
            }
            CanvasAction::Pinch { .. }
            | CanvasAction::Zoom { .. }
            | CanvasAction::Analyse
            | CanvasAction::OpenRepository
            | CanvasAction::ToggleFold(_)
            | CanvasAction::ToggleHunk(_)
            | CanvasAction::ShowMoreStacks => {}
        }
        self.report_edit(edit, cx);
        let step = picked.and_then(|slot| self.model.node_id(slot));
        if let Some(id) = step {
            self.model.select_step(id);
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
            FieldKey::Submit if field == FlowField::NewName => {
                self.flow_action(FlowAction::Create, cx)
            }
            FieldKey::Submit | FieldKey::Next | FieldKey::Leave
                if matches!(field, FlowField::NodeLabel | FlowField::NodeRole) =>
            {
                let committed = self.model.blur_step_text();
                self.report_edit(committed, cx);
            }
            FieldKey::Leave if self.model.run().is_open() => self.model.close_run(),
            FieldKey::Leave if self.model.creating() => self.model.close_new(),
            FieldKey::Leave if self.model.importing() => self.model.close_import(),
            FieldKey::Submit | FieldKey::Next | FieldKey::Leave | FieldKey::Idle => return,
        }
        cx.notify();
    }

    fn split(&self, id: &'static str, side: SplitSide, cx: &mut Context<Self>) -> Stateful<Div> {
        split_pane_handle(
            id,
            self.model.panes().dragging(side),
            side.axis(),
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.model.panes_mut().begin(side, side.pointer(event.position));
                cx.notify();
            }),
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.model.panes_mut().reset(side);
                cx.notify();
            }),
        )
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.model.panes().is_dragging() {
            return;
        }
        if event.pressed_button == Some(MouseButton::Left) {
            self.model.panes_mut().drag_to(f32::from(event.position.x));
        } else {
            self.model.panes_mut().end();
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.model.panes_mut().end() {
            cx.notify();
        }
    }
}

impl Render for AgentsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let (Some(record), Some(definition)) = (self.model.record(), self.model.working()) {
            let area = self.canvas_bounds.get();
            self.canvas.settle(&record.summary.id, (area.width, area.height), definition);
        }
        let canvas_entity = cx.entity();
        let on_canvas: CanvasHandler = Rc::new(move |action, cx: &mut App| {
            canvas_entity.update(cx, |view, cx| view.canvas_action(action, cx))
        });
        let designer = FlowDesigner {
            session: &self.canvas,
            bounds: &self.canvas_bounds,
            focus: &self.canvas_focus,
            on_canvas: &on_canvas,
        };
        let entity = cx.entity();
        let on_action: ActionHandler<FlowAction> =
            Rc::new(move |action, cx| entity.update(cx, |view, cx| view.flow_action(action, cx)));
        let now = epoch_seconds(SystemTime::now());
        let panel = flow_side_panel(&self.model, now, &on_action);
        let rail_handle = self.split(SPLIT_HANDLE_ID, SplitSide::Sidebar, cx);
        let panel_handle = (panel.is_some() && !self.model.panes().inspector().is_collapsed())
            .then(|| self.split(INSPECTOR_SPLIT_HANDLE_ID, SplitSide::Inspector, cx));
        let layout = div()
            .flex()
            .size_full()
            .debug_selector(|| AGENTS_VIEW_SELECTOR.to_owned())
            .track_focus(&self.focus)
            .when(self.model.focused().is_some(), |view| view.key_context(TEXT_FIELD_CONTEXT))
            .capture_any_mouse_down(
                cx.listener(|this, _: &MouseDownEvent, window, cx| window.focus(&this.focus, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key_down(event, cx)))
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)),
            )
            .child(flow_rail(&self.model, now, &on_action))
            .child(split_gutter(Some(rail_handle)))
            .child(flow_workspace(&self.model, now, &designer, &on_action))
            .children(
                panel
                    .map(|panel| [split_gutter(panel_handle), panel.into_any_element()])
                    .into_iter()
                    .flatten(),
            );
        div().size_full().child(layout).children(flow_run_dialog(&self.model, &on_action))
    }
}
