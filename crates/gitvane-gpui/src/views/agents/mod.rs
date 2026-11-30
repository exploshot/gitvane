use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime};

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClickEvent, Context, Div, Entity, FocusHandle, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, ScrollHandle, Stateful, WeakEntity,
    Window, div,
};

use super::settings::report_to;
use crate::atoms::{ActionHandler, SearchInput, split_gutter, split_pane_handle};
use gpui_component::input::InputState;
use workspace_runtime::flows;

use crate::agent_run_backend::AgentRunBackend;
use crate::copy;
use crate::element_ids::{
    AGENTS_VIEW_SELECTOR, INSPECTOR_SPLIT_HANDLE_ID, KEY_ENTER, KEY_ESCAPE, KEY_TAB,
    SPLIT_HANDLE_ID,
};
use crate::flow_backend::FlowBackend;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageKey, MessageKind, MessageSeverity, failure_detail};
use crate::model::times::epoch_seconds;
use crate::model::{
    AgentChannelsModel, AgentEnvironmentModel, AgentMapSession, AgentRunAction, AgentRunsModel,
    AgentTaskDraft, AgentsMode, CanvasBounds, DecisionRequest, DragOutcome, FlowAction,
    FlowCanvasSession, FlowField, FlowLibraryModel, FlowListing, FlowTab, Rect, ReplayOutcome,
    RepositoryChoice, RunControl, RunDraft, RunFlowLink, RunRow, Selection, SourceState, SplitSide,
    canvas_centre, step_target,
};
use crate::organisms::{
    CanvasAction, CanvasHandler, FlowDesigner, agent_mode_header, agent_run_confirmation,
    agent_run_inspector, agent_run_list, agent_task_dialog, flow_decision_confirmation, flow_rail,
    flow_run_dialog, flow_side_panel, flow_workspace,
};
use crate::picker::{file_options, picked_paths};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::{TEXT_FIELD_CONTEXT, TEXT_FIELD_TAB_OWNER_CONTEXT};
use crate::theme;
use channels::ChannelsState;
use reload_state::{ReloadState, RunsJob};
use shared_types::AgentRunId;
use shared_types::flow::FlowRecord;

mod channels;
mod dispatch;
mod environment;
mod reload_state;
mod surfaces;

pub struct AgentsView {
    backend: FlowBackend,
    runs_backend: AgentRunBackend,
    runs: AgentRunsModel,
    task: Option<AgentTaskDraft>,
    task_focus: FocusHandle,
    published_attention: Option<String>,
    console_scroll: ScrollHandle,
    repository: Option<PathBuf>,
    shown: bool,
    poll_in_flight: bool,
    rerun_pending: bool,
    reload: ReloadState,
    reload_generation: u64,
    epoch: u64,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    focus: FocusHandle,
    model: FlowLibraryModel,
    canvas: FlowCanvasSession,
    canvas_bounds: CanvasBounds,
    canvas_focus: FocusHandle,
    flow_search: Option<SearchInput>,
    run_search: Option<SearchInput>,
    channels: ChannelsState,
    environment: AgentEnvironmentModel,
    map: AgentMapSession,
}

impl AgentsView {
    pub fn new(
        backend: FlowBackend,
        runs_backend: AgentRunBackend,
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut runs = AgentRunsModel::default();
        runs.set_unavailable(true);
        Self::start_polling(cx);
        Self {
            backend,
            runs_backend,
            runs,
            task: None,
            task_focus: cx.focus_handle(),
            published_attention: None,
            console_scroll: ScrollHandle::new(),
            repository: None,
            shown: false,
            poll_in_flight: false,
            rerun_pending: false,
            reload: ReloadState::default(),
            reload_generation: 0,
            epoch: 0,
            messages,
            jobs,
            focus: cx.focus_handle(),
            model: FlowLibraryModel::default(),
            canvas: FlowCanvasSession::default(),
            canvas_bounds: Rc::new(Cell::new(Rect::default())),
            canvas_focus: cx.focus_handle(),
            flow_search: None,
            run_search: None,
            channels: ChannelsState::default(),
            environment: AgentEnvironmentModel::default(),
            map: AgentMapSession::default(),
        }
    }

    pub fn run_rows(&self) -> SourceState<Vec<RunRow>> {
        if !self.runs.loaded() {
            if self.runs.unavailable() { SourceState::Failed } else { SourceState::Idle }
        } else {
            SourceState::Ready(
                self.runs
                    .groups(epoch_seconds(SystemTime::now()))
                    .into_iter()
                    .flat_map(|group| group.rows)
                    .collect(),
            )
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
        if self.repository.as_deref() != active {
            self.repository = active.map(Path::to_path_buf);
            self.task = None;
            self.messages
                .update(cx, |messages, cx| messages.dismiss_group(copy::AGENT_RUNS_LOAD_GROUP, cx));
            self.epoch += 1;
            self.poll_in_flight = false;
            self.rerun_pending = false;
            self.reload = ReloadState::default();
            self.runs.reset();
            self.runs.set_unavailable(self.repository_key().is_none());
            self.environment = AgentEnvironmentModel::default();
            self.channels.model = AgentChannelsModel::default();
            self.map = AgentMapSession::default();
            self.reload_runs(cx);
            if self.runs.mode() == AgentsMode::Map {
                self.reload_map(cx);
            }
        }
        cx.notify();
    }

    fn start_polling(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(theme::AGENT_RUN_POLL_INTERVAL).await;
                if this.update(cx, |view, cx| view.poll(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn repository_key(&self) -> Option<String> {
        self.repository.as_deref().and_then(Path::to_str).map(str::to_owned)
    }

    fn selected_run_id(&self) -> Option<AgentRunId> {
        match self.runs.selection() {
            Selection::Run(run_id) => Some(run_id),
            Selection::Nothing | Selection::Missing(_) => None,
        }
    }

    fn runs_job<T: 'static>(
        &mut self,
        job: RunsJob,
        work: RuntimeFuture<T>,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if job.reload {
            self.reload.begin();
        }
        let (jobs, messages, epoch) = (self.jobs.clone(), self.messages.clone(), self.epoch);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = match job.label {
                Some(label) => track(&jobs, &messages, label, work, cx).await,
                None => work.await,
            };
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                if view.epoch == epoch {
                    match outcome {
                        Ok(value) => {
                            if job.reload {
                                view.reload.succeeded();
                            }
                            view.messages
                                .update(cx, |messages, cx| messages.dismiss_group(job.group, cx));
                            apply(view, value, cx);
                        }
                        Err(error) => {
                            if job.reload {
                                view.reload.failed(Instant::now());
                            }
                            if let Some(failed) = job.failed {
                                failed(view);
                            }
                            report_to(
                                &view.messages,
                                job.group,
                                MessageKind::AgentRunFailed,
                                None,
                                job.failure,
                                failure_detail(&error),
                                cx,
                            );
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_runs(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.repository.clone() else {
            return;
        };
        if self.reload.in_flight() {
            return;
        }
        self.reload_generation += 1;
        let backend = self.runs_backend.clone();
        let work: RuntimeFuture<_> = Box::pin(async move {
            let key = path.to_str().map(str::to_owned).ok_or_else(|| {
                shared_errors::Error::invalid_agent_run(
                    shared_errors::InvalidRequestSite::PathNotUtf8,
                )
            })?;
            let page = backend.list(key.clone()).await?;
            let run_ids = page.rows().iter().map(|run| run.run_id).collect();
            let metrics = backend.metrics(key.clone(), run_ids).await?;
            let leases = backend.leases(path).await?;
            let stats = backend.stats(key).await?;
            Ok((page, metrics, leases, stats))
        });
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_AGENT_RUNS)).reloading(),
            work,
            |view, (page, metrics, leases, stats), cx| {
                view.runs.apply_page(page);
                view.runs.apply_metrics(metrics);
                view.runs.apply_leases(leases);
                view.runs.apply_stats(stats);
                view.publish_attention(cx);
                if let Some(run_id) = view.selected_run_id() {
                    view.load_detail(run_id, false, cx);
                }
            },
            cx,
        );
    }

    fn refresh_metrics(&mut self, run_ids: Vec<AgentRunId>, cx: &mut Context<Self>) {
        let Some(key) = self.repository_key() else {
            return;
        };
        if run_ids.is_empty() {
            return;
        }
        let work = self.runs_backend.metrics(key, run_ids);
        let generation = self.reload_generation;
        self.runs_job(
            RunsJob::refreshing(None),
            work,
            move |view, metrics, _| {
                if view.reload_generation == generation {
                    view.runs.merge_metrics(metrics);
                }
            },
            cx,
        );
    }

    fn publish_attention(&mut self, cx: &mut Context<Self>) {
        let attention = self.runs.attention();
        if attention == self.published_attention {
            return;
        }
        self.published_attention = attention.clone();
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(copy::AGENT_RUN_ATTENTION_GROUP, cx);
            if let Some(text) = attention {
                let key = MessageKey {
                    group: copy::AGENT_RUN_ATTENTION_GROUP.to_owned(),
                    kind: MessageKind::AgentRunFailed,
                    code: Some(text.clone()),
                };
                messages.push_keyed_severity(key, MessageSeverity::Warning, text, None, cx);
            }
        });
    }

    fn load_detail(&mut self, run_id: AgentRunId, tracked: bool, cx: &mut Context<Self>) {
        self.load_flow_link(run_id, cx);
        let work = self.runs_backend.detail(run_id);
        let label = tracked.then_some(copy::JOB_LOADING_AGENT_RUN_DETAIL);
        self.runs_job(
            RunsJob::load(label),
            work,
            |view, detail, cx| {
                view.runs.apply_detail(detail);
                view.publish_attention(cx);
                view.load_output_if_wanted(cx);
                view.follow_console();
            },
            cx,
        );
    }

    fn load_output_if_wanted(&mut self, cx: &mut Context<Self>) {
        let Some(run_id) = self.runs.output_wanted() else {
            return;
        };
        let work = self.runs_backend.output(run_id);
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_AGENT_RUN_OUTPUT)),
            work,
            move |view, output, _| {
                view.runs.apply_output(run_id, &output);
                view.follow_console();
            },
            cx,
        );
    }

    fn load_artifact_chunk(&mut self, cx: &mut Context<Self>) {
        let (Some(run_id), Some((artifact_id, offset))) =
            (self.selected_run_id(), self.runs.next_artifact_request())
        else {
            return;
        };
        let work = self.runs_backend.artifact_chunk(run_id, artifact_id, offset);
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_AGENT_RUN_ARTIFACT)),
            work,
            |view, chunk, cx| {
                if let Err(error) = view.runs.apply_artifact_chunk(&chunk) {
                    report_to(
                        &view.messages,
                        copy::AGENT_RUNS_LOAD_GROUP,
                        MessageKind::AgentRunFailed,
                        None,
                        copy::AGENT_RUNS_LOAD_FAILED,
                        error.to_string(),
                        cx,
                    );
                }
                view.follow_console();
            },
            cx,
        );
    }

    fn follow_console(&self) {
        if self.runs.console().follow {
            self.console_scroll.scroll_to_bottom();
        }
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.repository_key() else {
            return;
        };
        if self.poll_in_flight || !self.reload.due(Instant::now()) {
            return;
        }
        if !self.runs.loaded() {
            self.reload_runs(cx);
            return;
        }
        if (!self.shown && self.runs.active_count() == 0)
            || (self.shown && !self.runs.mode().needs_runs())
        {
            return;
        }
        self.poll_in_flight = true;
        let work = self.runs_backend.replay(key, self.runs.last_sequence());
        let epoch = self.epoch;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = work.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                if view.epoch != epoch {
                    return;
                }
                view.poll_in_flight = false;
                match outcome {
                    Ok(replay) => {
                        view.messages.update(cx, |messages, cx| {
                            messages.dismiss_group(copy::AGENT_RUNS_POLL_GROUP, cx)
                        });
                        match view.runs.apply_replay(&replay) {
                            ReplayOutcome::Reload => view.reload_runs(cx),
                            ReplayOutcome::Refresh(ids) => {
                                let selected =
                                    view.selected_run_id().filter(|run_id| ids.contains(run_id));
                                view.refresh_metrics(ids, cx);
                                if let Some(run_id) = selected {
                                    view.load_detail(run_id, false, cx);
                                }
                            }
                        }
                        if view.shown {
                            view.channel_tab_opened(cx);
                        }
                    }
                    Err(error) => report_to(
                        &view.messages,
                        copy::AGENT_RUNS_POLL_GROUP,
                        MessageKind::AgentRunFailed,
                        None,
                        copy::AGENT_RUNS_LOAD_FAILED,
                        error.to_string(),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_control(
        &mut self,
        run_id: AgentRunId,
        revision: u64,
        control: RunControl,
        cx: &mut Context<Self>,
    ) {
        let work = match control {
            RunControl::Pause => self.runs_backend.pause(run_id, revision),
            RunControl::Resume | RunControl::CheckInbox => {
                self.runs_backend.resume(run_id, revision)
            }
            RunControl::Cancel => self.runs_backend.cancel(run_id, revision),
            RunControl::RunAgain => return self.rerun(run_id, cx),
        };
        self.runs_job(
            RunsJob::new(
                Some(control.job_label()),
                copy::AGENT_RUNS_CONTROL_FAILED,
                copy::AGENT_RUNS_CONTROL_GROUP,
            ),
            work,
            |view, run, cx| {
                let run_id = run.run_id;
                view.runs.apply_run(run);
                if view.selected_run_id() == Some(run_id) {
                    view.load_detail(run_id, false, cx);
                }
            },
            cx,
        );
    }

    fn decide(&mut self, request: DecisionRequest, cx: &mut Context<Self>) {
        let work = self.backend.decide(request.execution_id, request.revision, request.decision);
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_DECIDING_FLOW),
                copy::AGENT_RUNS_FLOW_DECISION_FAILED,
                copy::AGENT_RUNS_DECIDE_GROUP,
            ),
            work,
            |view, execution, _| view.model.apply_execution(execution),
            cx,
        );
    }

    fn load_flow_link(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        let work = self.runs_backend.flow_of(run_id);
        self.runs_job(
            RunsJob::new(None, copy::AGENT_RUNS_FLOW_LINK_FAILED, copy::AGENT_RUNS_FLOW_LINK_GROUP),
            work,
            move |view, execution, _| {
                view.runs.apply_flow(run_id, execution.map(|execution| RunFlowLink { execution }))
            },
            cx,
        );
    }

    fn run_action(&mut self, action: AgentRunAction, cx: &mut Context<Self>) {
        match action {
            AgentRunAction::SetMode(mode) => {
                self.runs.set_mode(mode);
                if mode.needs_runs() && !self.runs.loaded() {
                    self.reload_runs(cx);
                }
                if mode == AgentsMode::Map {
                    self.reload_map(cx);
                }
            }
            AgentRunAction::Select(run_id) => {
                self.runs.select(run_id);
                self.load_detail(run_id, true, cx);
                self.channel_tab_opened(cx);
            }
            AgentRunAction::ToggleGroup(group) => self.runs.toggle_group(group),
            AgentRunAction::SetDetailTab(tab) => {
                self.runs.set_detail_tab(tab);
                self.channel_tab_opened(cx);
                self.sync_environment(cx);
            }
            AgentRunAction::OpenFlowRun => {
                if let Some(link) = self.runs.flow_link().cloned() {
                    self.open_flow_execution(link.execution, cx);
                }
            }
            AgentRunAction::Control(run_id, control) => {
                if let Some(request) = self.runs.request(run_id, control) {
                    self.run_control(request.run_id, request.revision, request.control, cx);
                }
            }
            AgentRunAction::ConfirmControl => {
                if let Some(request) = self.runs.confirm() {
                    self.run_control(request.run_id, request.revision, request.control, cx);
                }
            }
            AgentRunAction::DismissConfirm => self.runs.cancel_confirm(),
            AgentRunAction::SetTab(tab) => {
                self.runs.set_tab(tab);
                self.load_output_if_wanted(cx);
            }
            AgentRunAction::ToggleFollow => {
                self.runs.toggle_follow();
                self.follow_console();
            }
            AgentRunAction::OpenArtifact(artifact_id) => {
                self.runs.begin_artifact(artifact_id);
                self.load_artifact_chunk(cx);
            }
            AgentRunAction::LoadMoreArtifact => self.load_artifact_chunk(cx),
            AgentRunAction::NewTask => {
                if !self.task_pending() {
                    self.task = Some(AgentTaskDraft::blank());
                }
            }
            AgentRunAction::EditTask(field, text) => self.edit_task(field, text),
            AgentRunAction::SetTaskKind(kind) => self.set_task_kind(kind),
            AgentRunAction::SetReviewTargetKind(mode) => self.set_review_target_kind(mode),
            AgentRunAction::SubmitTask => self.submit_task(cx),
            AgentRunAction::CloseTask => {
                if !self.task_pending() {
                    self.task = None;
                }
            }
        }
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

    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        if !shown {
            return;
        }
        self.reload(cx);
        if self.runs.mode().needs_runs() && !self.runs.loaded() {
            self.reload_runs(cx);
        }
        if self.runs.mode() == AgentsMode::Map {
            self.reload_map(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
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
        let picked = cx.prompt_for_paths(file_options(copy::FLOWS_IMPORT_PROMPT, false));
        let (backend, jobs, messages) =
            (self.backend.clone(), self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = match picked_paths(picked, &messages, cx).await.into_iter().next() {
                Some(path) => Some(
                    track(
                        &jobs,
                        &messages,
                        copy::JOB_READING_FLOW_FILE,
                        backend.read_file(path),
                        cx,
                    )
                    .await
                    .map_err(|error| (copy::FLOWS_IMPORT_FAILED, error.to_string())),
                ),
                None => None,
            };
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                view.model.set_pending(false);
                match outcome {
                    Some(Ok(text)) if view.model.importing() => {
                        view.model.set_text(FlowField::ImportText, text);
                    }
                    Some(Ok(_)) | None => {}
                    Some(Err((failure, reason))) => report_to(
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

    fn edit_flow_text(&mut self, field: FlowField, text: String, cx: &mut Context<Self>) {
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
    }

    fn flow_action(&mut self, action: FlowAction, cx: &mut Context<Self>) {
        if !matches!(action, FlowAction::ToggleMore) {
            self.model.close_more();
        }
        if !matches!(action, FlowAction::Focus(_) | FlowAction::Edit(..)) {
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
            FlowAction::Edit(field, text) => self.edit_flow_text(field, text, cx),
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
                let centre = self.canvas.viewport().to_world(canvas_centre(&self.canvas_bounds));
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
            FlowAction::Decide(decision) => {
                if let Some(request) = self.model.request_decision(decision) {
                    self.decide(request, cx);
                }
            }
            FlowAction::ConfirmDecision => {
                if let Some(request) = self.model.confirm_decision() {
                    self.decide(request, cx);
                }
            }
            FlowAction::DismissDecision => self.model.cancel_decision(),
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

    fn canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        let Some(count) = self.model.working().map(|definition| definition.nodes.len()) else {
            return;
        };
        let mut picked = None;
        let mut edit = Ok(());
        match action {
            CanvasAction::Wheel { delta_x, delta_y, .. } => {
                self.canvas.pan_zoom().wheel(delta_x, delta_y)
            }
            CanvasAction::Pinch { delta, at } => self.canvas.pan_zoom().pinch(delta, at),
            CanvasAction::Zoom { direction, at } => self.canvas.pan_zoom().zoom_step(direction, at),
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
            CanvasAction::Jump(world) => self.canvas.pan_zoom().jump_to(world),
            CanvasAction::Fit => self.canvas.pan_zoom().fit(),
            CanvasAction::Step(delta) => {
                let order: Vec<usize> = (0..count).collect();
                picked = step_target(&order, self.model.step_slot(), delta);
                if let Some(index) = picked {
                    self.canvas.reveal(index);
                }
            }
            CanvasAction::Delete => {
                if self.model.focused().is_none() {
                    edit = self.model.delete_selected();
                }
            }
            CanvasAction::Analyse
            | CanvasAction::OpenRepository
            | CanvasAction::ToggleFold(_)
            | CanvasAction::ToggleHunk(_)
            | CanvasAction::ToggleReviewed(_)
            | CanvasAction::RevealNotes(_)
            | CanvasAction::Comment { .. }
            | CanvasAction::FitWidth => {}
        }
        self.report_edit(edit, cx);
        let step = picked.and_then(|slot| self.model.node_id(slot));
        if let Some(id) = step {
            self.model.select_step(id);
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.key == KEY_ESCAPE {
            if self.runs.pending_confirmation().is_some() {
                self.runs.cancel_confirm();
                cx.notify();
                return;
            }
            if self.model.runs().pending_decision().is_some() {
                self.model.cancel_decision();
                cx.notify();
                return;
            }
        }
        let Some(field) = self.model.focused().filter(|field| *field != FlowField::Search) else {
            return;
        };
        let node_field = matches!(field, FlowField::NodeLabel | FlowField::NodeRole);
        match event.keystroke.key.as_str() {
            KEY_ENTER | KEY_TAB | KEY_ESCAPE if node_field => {
                let committed = self.model.blur_step_text();
                self.report_edit(committed, cx);
            }
            KEY_ESCAPE if self.model.run().is_open() => self.model.close_run(),
            KEY_ESCAPE if self.model.creating() => self.model.close_new(),
            KEY_ESCAPE if self.model.importing() => self.model.close_import(),
            _ => return,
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

fn search_state(
    slot: &mut Option<SearchInput>,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<AgentsView>,
    apply: fn(&mut AgentsView, String),
) -> Entity<InputState> {
    slot.get_or_insert_with(|| {
        SearchInput::new(placeholder, window, cx, move |view, query, _, cx| {
            apply(view, query);
            cx.notify();
        })
    })
    .state()
    .clone()
}

impl Render for AgentsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let flow_search = search_state(
            &mut self.flow_search,
            copy::FLOWS_SEARCH_PLACEHOLDER,
            window,
            cx,
            |view, query| view.model.set_text(FlowField::Search, query),
        );
        if let Some(search) = &self.flow_search {
            search.sync(self.model.query(), window, cx);
        }
        let run_search = search_state(
            &mut self.run_search,
            copy::AGENT_RUNS_SEARCH_PLACEHOLDER,
            window,
            cx,
            |view, query| view.runs.set_query(query),
        );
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
        let runs_entity = cx.entity();
        let on_run_action: ActionHandler<AgentRunAction> = Rc::new(move |action, cx| {
            runs_entity.update(cx, |view, cx| view.run_action(action, cx))
        });
        let rail_handle = self.split(SPLIT_HANDLE_ID, SplitSide::Sidebar, cx);
        let layout = div()
            .flex()
            .size_full()
            .debug_selector(|| AGENTS_VIEW_SELECTOR.to_owned())
            .track_focus(&self.focus)
            .when_some(self.model.focused(), |view, field| {
                view.key_context(if matches!(field, FlowField::NodeLabel | FlowField::NodeRole) {
                    TEXT_FIELD_TAB_OWNER_CONTEXT
                } else {
                    TEXT_FIELD_CONTEXT
                })
            })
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
            );
        match self.runs.mode() {
            AgentsMode::Runs => {
                let width = self.model.panes().rail().rendered_width();
                let mut panels = self.channel_panels(window, cx);
                panels.extend(self.environment_panels(cx));
                div()
                    .size_full()
                    .child(
                        layout
                            .child(agent_run_list(
                                &self.runs,
                                now,
                                &on_run_action,
                                &run_search,
                                width,
                            ))
                            .child(split_gutter(Some(rail_handle)))
                            .child(agent_run_inspector(
                                &self.runs,
                                now,
                                &self.console_scroll,
                                &on_run_action,
                                panels,
                            )),
                    )
                    .children(agent_run_confirmation(&self.runs, &on_run_action))
                    .children(agent_task_dialog(
                        self.task.as_ref().zip(self.repository.as_deref()),
                        &self.task_focus,
                        &on_run_action,
                    ))
                    .children(self.environment_confirmation(cx))
            }
            AgentsMode::Map => self.map_surface(layout, &on_run_action, cx),
            AgentsMode::Metrics => self.metrics_surface(layout, &on_run_action),
            AgentsMode::Flows => {
                let header = agent_mode_header(&self.runs, &on_run_action);
                let panel = flow_side_panel(&self.model, now, &on_action);
                let panel_handle = (panel.is_some()
                    && !self.model.panes().inspector().is_collapsed())
                .then(|| self.split(INSPECTOR_SPLIT_HANDLE_ID, SplitSide::Inspector, cx));
                div()
                    .size_full()
                    .child(
                        layout
                            .child(flow_rail(&self.model, now, header, &flow_search, &on_action))
                            .child(split_gutter(Some(rail_handle)))
                            .child(flow_workspace(&self.model, now, &designer, &on_action))
                            .children(
                                panel
                                    .map(|panel| {
                                        [split_gutter(panel_handle), panel.into_any_element()]
                                    })
                                    .into_iter()
                                    .flatten(),
                            ),
                    )
                    .children(flow_run_dialog(&self.model, &on_action))
                    .children(flow_decision_confirmation(&self.model, &on_action))
            }
        }
    }
}
