use crate::element_ids;
use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, ToastAction, deliver_from_task,
    dismiss_group, escape_control, guest_image_refused, live_detail, live_note, push_note,
    push_severity,
};
use crate::views::{LocalPullRequestRequested, bind};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime};
use texts::Label;

use gitvane_terminal::{GridSize, Session};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, ScrollHandle,
    SharedString, Stateful, WeakEntity, Window, div,
};
use gpui_base::v_flex;

use super::external_browser::open_external;
use super::settings::report_to;
use crate::atoms::{ActionHandler, SearchInput, search_state, split_gutter, split_pane_handle};
use gitvane_core::agent_run_choice_copy::AGENTS_DOCS_URL;
use workspace_runtime::agent_author::{AuthorPublishOutcome, AuthorPublishRefusal};
use workspace_runtime::agent_runs::{RunOutputRead, repository_unavailable_reason};
use workspace_runtime::flows;

use crate::agent_run_backend::{AgentRunBackend, RunOwnerSet};
use crate::copy;
use crate::element_ids::{
    AGENTS_VIEW_SELECTOR, KEY_ESCAPE, SPLIT_HANDLE_ID, agent_new_run_repository_id,
};
use crate::flow_backend::FlowBackend;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with, track};
use crate::model::times::epoch_seconds;
use crate::model::{
    AgentChannelsModel, AgentEnvironmentModel, AgentFolder, AgentRunAction, AgentRunsModel,
    AgentSetupModel, AgentStartQuestionModel, AgentTaskDraft, AgentWindow, AgentsMode, AgentsScope,
    CanvasBounds, ChangesTarget, ChecksForm, ControlRequest, DecisionGate, DecisionRequest,
    DragOutcome, FlowAction, FlowCanvasSession, FlowField, FlowLibraryModel, FlowListing, FlowTab,
    FlowWindow, IssueTarget, IssueTicket, ManagedPage, ModelSignIn, PendingAgentStart, Rect,
    ReplayOutcome, RepositoryChoice, RepositoryKind, RunControl, RunRow, Selection, SourceState,
    SplitSide, TaskBase, TaskDrafts, TerminalTabKind, TerminalWriters, Worktrees, WriteAction,
    canvas_centre, is_included_flow, needs_agent_choice, output_note, publish_notice, run_title,
    step_target,
};
use crate::molecules::{DialogFocus, PickerRow};
use crate::organisms::{
    CanvasAction, CanvasHandler, FlowDesigner, FlowPage, RunLogView, RunPage, agent_changed_files,
    agent_details_body, agent_log_body, agent_mode_header, agent_refused_body,
    agent_run_confirmation, agent_run_list, agent_run_page, agent_setup_body, agent_task_dialog,
    agent_usage_body, agent_window, flow_decision_confirmation, flow_discard_confirmation,
    flow_page, flow_window, release_start_modal,
};
use crate::picker::{file_options, picked_paths};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;
use channels::ChannelsState;
use reload_state::{ReloadState, RunsJob};
use run_log::RunLogPane;
use shared_errors::{Error, FlowRejection};
use shared_types::AgentRunId;
use shared_types::agent_tooling::WaitingToolCall;
use shared_types::flow::{FlowPackage, FlowRecord};
use sign_ins::Attention;
use workspace_runtime::agent_runs::IsolationPreflight;

mod channels;
mod checks;
mod dispatch;
mod environment;
mod release;
mod reload_state;
mod run_log;
mod setup;
mod sign_ins;
mod start_question;
mod surfaces;

pub struct AgentSetupSettingsRequested(pub ManagedPage);

impl EventEmitter<AgentSetupSettingsRequested> for AgentsView {}

pub use release::ReleaseFollowUp;
pub use sign_ins::{ModelSignInRequested, RunStoppedAtLimit};

pub struct AgentWorktreeRequested(pub PathBuf);

impl EventEmitter<AgentWorktreeRequested> for AgentsView {}

pub struct AgentTicketRequested {
    pub repository: PathBuf,
    pub key: String,
    pub describe: Option<IssueTarget>,
}

impl EventEmitter<AgentTicketRequested> for AgentsView {}

pub struct AgentChangesRequested {
    pub repository: PathBuf,
    pub target: ChangesTarget,
}

impl EventEmitter<AgentChangesRequested> for AgentsView {}

pub struct AgentTerminalRequested {
    pub repository: PathBuf,
    pub directory: PathBuf,
    pub name: String,
}

impl EventEmitter<AgentTerminalRequested> for AgentsView {}

pub struct AgentAttachedTerminalOpened {
    pub session: Session,
    pub name: String,
    pub kind: TerminalTabKind,
}

impl EventEmitter<AgentAttachedTerminalOpened> for AgentsView {}

fn open_pull_request_action(
    repository: PathBuf,
    id: String,
    cx: &mut Context<AgentsView>,
) -> ToastAction {
    let view = cx.entity();
    ToastAction::new(copy::COMMON_OPEN_PULL_REQUEST, move |_, cx| {
        let (path, id) = (repository.clone(), id.clone());
        view.update(cx, |_, cx| cx.emit(LocalPullRequestRequested { path, id }));
    })
}

impl EventEmitter<LocalPullRequestRequested> for AgentsView {}

enum LoadedOutput {
    Read(RunOutputRead),
    Stored(String),
    Note(&'static str),
}

pub struct AgentsView {
    backend: FlowBackend,
    runs_backend: AgentRunBackend,
    runs: AgentRunsModel,
    task: Option<AgentTaskDraft>,
    task_drafts: TaskDrafts,
    task_focus: FocusHandle,
    start_question: AgentStartQuestionModel,
    question_focus: DialogFocus,
    release_focus: DialogFocus,
    checks: Option<ChecksForm>,
    checks_focus: DialogFocus,
    published_attention: Option<(String, Option<String>)>,
    limit_offered: bool,
    run_owners: RunOwnerSet,
    calls_in_flight: bool,
    run_log: RunLogPane,
    terminal_writers: TerminalWriters,
    held_runs: Vec<(AgentRunId, PathBuf)>,
    flow_runs_scroll: ScrollHandle,
    runs_scroll: ScrollHandle,
    repository: Option<PathBuf>,
    task_repository: Option<PathBuf>,
    open_repositories: Vec<RepositoryChoice>,
    recent_repositories: Vec<RepositoryChoice>,
    jujutsu_repositories: HashSet<PathBuf>,
    repository_picker: bool,
    shown: bool,
    poll_in_flight: bool,
    flow_runs_changed: bool,
    flow_runs_in_flight: bool,
    changes_read: Option<AgentRunId>,
    changes_again: bool,
    output_in_flight: bool,
    store_changed: bool,
    rerun_pending: bool,
    reload: ReloadState,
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
    setup: AgentSetupModel,
    worktrees: Worktrees,
    window_focus: DialogFocus,
}

impl AgentsView {
    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        if let Some(search) = &self.run_search {
            search.focus(window, cx);
        }
    }

    pub fn new(
        backend: FlowBackend,
        runs_backend: AgentRunBackend,
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut runs = AgentRunsModel::default();
        runs.set_repository(None);
        Self::watch_store(cx);
        let mut view = Self {
            backend,
            runs_backend,
            runs,
            task: None,
            task_drafts: TaskDrafts::default(),
            task_focus: cx.focus_handle(),
            start_question: AgentStartQuestionModel::default(),
            question_focus: DialogFocus::new(cx),
            release_focus: DialogFocus::new(cx),
            checks: None,
            checks_focus: DialogFocus::new(cx),
            published_attention: None,
            limit_offered: false,
            run_owners: RunOwnerSet::new(),
            calls_in_flight: false,
            run_log: RunLogPane::new(),
            terminal_writers: TerminalWriters::default(),
            held_runs: Vec::new(),
            flow_runs_scroll: ScrollHandle::new(),
            runs_scroll: ScrollHandle::new(),
            repository: None,
            task_repository: None,
            open_repositories: Vec::new(),
            recent_repositories: Vec::new(),
            jujutsu_repositories: HashSet::new(),
            repository_picker: false,
            shown: false,
            poll_in_flight: false,
            flow_runs_changed: false,
            flow_runs_in_flight: false,
            changes_read: None,
            changes_again: false,
            output_in_flight: false,
            store_changed: false,
            rerun_pending: false,
            reload: ReloadState::default(),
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
            setup: AgentSetupModel::default(),
            worktrees: Worktrees::default(),
            window_focus: DialogFocus::new(cx),
        };
        view.reload_runs(cx);
        view
    }

    pub fn set_scope(&mut self, scope: AgentsScope, cx: &mut Context<Self>) {
        if self.runs.scope() == scope {
            return;
        }
        let before = self.selected_run_id();
        self.repository_picker = false;
        self.runs.set_scope(scope);
        self.follow_selection(before, cx);
        cx.notify();
    }

    fn follow_selection(&mut self, before: Option<AgentRunId>, cx: &mut Context<Self>) {
        if let Some(run_id) = self.selected_run_id().filter(|run_id| before != Some(*run_id)) {
            self.load_detail(run_id, false, cx);
        }
    }

    pub fn set_recent_repositories(
        &mut self,
        recent: Vec<RepositoryChoice>,
        cx: &mut Context<Self>,
    ) {
        if self.recent_repositories != recent {
            self.recent_repositories = recent;
            let active = self.repository.clone();
            self.offer_flow_repositories(active.as_deref());
            cx.notify();
        }
    }

    pub fn set_jujutsu_repositories(&mut self, paths: HashSet<PathBuf>, cx: &mut Context<Self>) {
        if self.jujutsu_repositories != paths {
            self.jujutsu_repositories = paths;
            cx.notify();
        }
    }

    fn task_refusal(&self, repository: &Path) -> Option<::texts::Text> {
        let jujutsu = self.jujutsu_repositories.contains(repository);
        let kind = if jujutsu { RepositoryKind::Jujutsu } else { RepositoryKind::Git };
        kind.refusal(WriteAction::Agent)
    }

    pub fn ticket_runs<'a>(
        &'a self,
        key: &'a str,
    ) -> impl Iterator<Item = (&'a shared_types::AgentRun, String)> {
        self.runs.ticket_runs(key).map(|run| (run, self.runs.row_detail(run)))
    }

    pub fn needs_you_count(&self) -> usize {
        self.runs.needs_you_count()
    }

    pub fn repository_needs_you_count(&self) -> usize {
        self.runs.home_needs_you_count()
    }

    fn pickable_repositories(&self) -> Vec<&RepositoryChoice> {
        let mut seen = HashSet::new();
        self.open_repositories
            .iter()
            .chain(&self.recent_repositories)
            .filter(|choice| seen.insert(choice.path.as_path()))
            .collect()
    }

    fn offer_flow_repositories(&mut self, active: Option<&Path>) {
        let choices = self.pickable_repositories().into_iter().cloned().collect();
        self.model.set_repositories(choices, active);
    }

    fn open_task(&mut self, repository: PathBuf, cx: &mut Context<Self>) {
        self.repository_picker = false;
        self.runs.mode = AgentsMode::Runs;
        self.runs.close_window();
        self.task = self.task_drafts.resume(Some(&repository));
        self.task_repository = Some(repository);
        self.load_task_branches(cx);
        self.load_accounts(cx);
    }

    fn home_path(&self) -> Option<String> {
        let path = self.repository.as_deref()?;
        repository_unavailable_reason(Some(path))
            .is_none()
            .then(|| path.to_str().map(str::to_owned))
            .flatten()
    }

    fn selected_folder(&self) -> Option<PathBuf> {
        self.runs.folder_of(self.selected_run_id()?)
    }

    pub fn active_run_ids(&self) -> HashSet<AgentRunId> {
        self.runs.active_ids()
    }

    pub fn running_agents(&self) -> Option<(PathBuf, usize)> {
        let running = self.runs.home_running_count();
        self.repository.clone().filter(|_| running > 0).map(|path| (path, running))
    }

    pub fn host_run_active(&self) -> Option<PathBuf> {
        self.repository.clone().filter(|_| self.runs.host_running())
    }

    pub fn run_folders(&self) -> impl Iterator<Item = AgentFolder> {
        self.runs.folders()
    }

    pub fn run_titles(&self) -> HashMap<String, String> {
        let runs = self.runs.runs().iter();
        runs.map(|run| (run.run_id.to_hex(), run_title(run))).collect()
    }

    pub fn run_rows(&self) -> SourceState<Vec<RunRow>> {
        if self.runs.loaded() {
            SourceState::Ready(self.runs.rows(epoch_seconds(SystemTime::now())))
        } else if !self.runs_backend.has_engine() {
            SourceState::Idle
        } else if self.reload.in_flight() {
            SourceState::Loading
        } else {
            SourceState::Failed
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
        self.open_repositories = choices;
        self.offer_flow_repositories(active);
        self.sync_preflight(cx);
        if self.repository.as_deref() != active {
            self.task_drafts.keep(self.task_repository.as_deref(), self.task.take());
            self.repository_picker = false;
            self.repository = active.map(Path::to_path_buf);
            self.start_question.cancel();
            self.dismiss_run_load_failures(cx);
            self.epoch += 1;
            self.calls_in_flight = false;
            self.poll_in_flight = false;
            self.rerun_pending = false;
            self.reload = ReloadState::default();
            let before = self.selected_run_id();
            self.runs.set_repository(self.repository.as_deref());
            self.environment = AgentEnvironmentModel::default();
            self.channels.model = AgentChannelsModel::default();
            self.setup = AgentSetupModel::default();
            self.worktrees = Worktrees::default();
            self.reload_runs(cx);
            self.reload_repository_choice(cx);
            self.follow_selection(before, cx);
        }
        cx.notify();
    }

    fn reload_repository_choice(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.repository.clone() else {
            if self.runs.set_repository_choice(None) {
                self.repository_choice_changed(cx);
            }
            return;
        };
        self.runs.repository_choice_requested();
        let work = self.runs_backend.repository_choice(path);
        self.runs_job(
            RunsJob::load(None).failing(|view| view.runs.repository_choice_failed()),
            work,
            |view, choice, cx| {
                if view.runs.set_repository_choice(choice) {
                    view.repository_choice_changed(cx);
                }
            },
            cx,
        );
    }

    fn watch_store(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(mut changes) = this.update(cx, |view, _| view.runs_backend.changes()) else {
                return;
            };
            loop {
                let Ok(wait) = this.update(cx, |view, _| {
                    view.runs_backend.changed_within(changes, theme::AGENT_RUN_CLOCK_INTERVAL)
                }) else {
                    return;
                };
                let changed = match wait.await {
                    Ok((held, changed)) => {
                        changes = held;
                        changed
                    }
                    Err(error) => {
                        let reported = this.update(cx, |view, cx| {
                            report_to(
                                &view.messages,
                                element_ids::AGENT_RUNS_WATCH_GROUP,
                                MessageKind::AgentRunFailed,
                                None,
                                copy::AGENT_RUNS_WATCH_FAILED,
                                live_detail(&error),
                                cx,
                            );
                        });
                        drop(reported);
                        return;
                    }
                };
                if changed {
                    cx.background_executor().timer(theme::AGENT_RUN_CHANGE_SETTLE).await;
                }
                if this.update(cx, |view, cx| view.store_checked(changed, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn store_checked(&mut self, changed: bool, cx: &mut Context<Self>) {
        self.store_changed |= changed;
        self.flow_runs_changed |= changed;
        self.follow_flow_runs(cx);
        if changed {
            self.reload_repository_choice(cx);
        }
        if self.store_changed || !self.runs.loaded() {
            self.refresh_changed_runs(cx);
        }
        self.refresh_waiting_calls(cx);
        self.release_unused_holds(cx);
        if self.shown && self.runs.active_count() > 0 {
            self.load_latest_output(cx);
            cx.notify();
        }
    }

    pub fn shown_run(&self) -> Option<AgentRunId> {
        self.selected_run_id()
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
        self.runs_job_cancellable(job, JobTracking::finished(), work, apply, cx);
    }

    fn runs_job_cancellable<T: 'static>(
        &mut self,
        job: RunsJob,
        tracking: JobTracking<T>,
        work: RuntimeFuture<T>,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.runs_job_settling(job, tracking, work, |_| {}, apply, cx);
    }

    fn runs_job_settling<T: 'static>(
        &mut self,
        job: RunsJob,
        tracking: JobTracking<T>,
        work: RuntimeFuture<T>,
        settle: impl FnOnce(&mut Self) + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if job.reload {
            self.reload.begin();
        }
        if job.pending {
            self.model.pending = true;
            cx.notify();
        }
        let (jobs, messages, epoch) = (self.jobs.clone(), self.messages.clone(), self.epoch);
        spawn_tracked_with(
            jobs,
            messages,
            job.label,
            tracking,
            work,
            cx,
            move |view, outcome, cx| {
                if job.pending {
                    view.model.pending = false;
                }
                settle(view);
                if !job.flow && view.epoch != epoch {
                    return;
                }
                match outcome {
                    Ok(value) => {
                        if job.reload {
                            view.reload.succeeded();
                        }
                        dismiss_group(&view.messages, job.group, cx);
                        apply(view, value, cx);
                    }
                    Err(error) => {
                        if job.reload {
                            view.reload.failed(Instant::now());
                            view.store_changed = true;
                        }
                        if let Some(failed) = job.failed {
                            failed(view);
                        }
                        if job.of_listed_run
                            && matches!(error, Error::RepositoryNotInSession { .. })
                        {
                            cx.notify();
                            return;
                        }
                        if let Some(start) = job.start.clone()
                            && view.start_question.offer(start, &error)
                        {
                            cx.notify();
                            return;
                        }
                        let sign_in = ModelSignIn::refused(&error).map(|request| {
                            let label = copy::COMMON_SIGN_IN;
                            Self::sign_in_action(label, Some(request), cx)
                        });
                        if sign_in.is_some() || guest_image_refused(&error) {
                            view.messages.update(cx, |messages, cx| {
                                messages.push_error_with_action(job.failure, &error, sign_in, cx)
                            });
                            return;
                        }
                        let (kind, detail) = if job.flow {
                            (MessageKind::FlowLibraryFailed, Label::from(error.to_string()))
                        } else {
                            (MessageKind::AgentRunFailed, live_detail(&error))
                        };
                        let key = MessageKey { group: job.group.to_owned(), kind, code: None };
                        let note = live_note(&error);
                        view.messages.update(cx, |messages, cx| {
                            messages.push_keyed_noted(key, job.failure, note, detail, None, cx)
                        });
                    }
                }
            },
        );
    }

    fn dismiss_run_load_failures(&self, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(element_ids::AGENT_RUNS_LOAD_GROUP, cx);
            messages.dismiss_group(element_ids::AGENT_RUNS_METRICS_GROUP, cx);
        });
    }

    fn reload_runs(&mut self, cx: &mut Context<Self>) {
        if self.reload.in_flight() || !self.runs_backend.has_engine() {
            return;
        }
        let ticket = self.runs.next_metrics_ticket();
        let backend = self.runs_backend.clone();
        let home = self.home_path();
        let work: RuntimeFuture<_> = Box::pin(async move {
            let overview = backend.overview(home).await?;
            let run_ids = overview.runs.iter().map(|run| run.run_id).collect();
            let metrics = backend.metrics(run_ids).await?;
            Ok((overview, metrics))
        });
        self.runs_job(
            RunsJob { reload: true, ..RunsJob::load(Some(copy::JOB_LOADING_AGENT_RUNS)) },
            work,
            move |view, (overview, metrics), cx| {
                view.dismiss_run_load_failures(cx);
                view.runs.apply_overview(overview);
                view.runs.apply_metrics(ticket, metrics);
                view.publish_attention(cx);
                view.follow_waiting_runs(cx);
                view.load_stats(cx);
                if view.runs.window() == Some(AgentWindow::Setup) {
                    view.load_worktrees(None, cx);
                }
                if let Some(run_id) = view.selected_run_id() {
                    view.load_detail(run_id, false, cx);
                }
            },
            cx,
        );
    }

    fn load_stats(&mut self, cx: &mut Context<Self>) {
        let work = self.runs_backend.stats(self.runs.run_folders_of_repositories());
        self.runs_job(
            RunsJob::new(None, copy::AGENT_RUNS_LOAD_FAILED, element_ids::AGENT_RUNS_METRICS_GROUP),
            work,
            |view, stats, _| view.runs.apply_stats(stats),
            cx,
        );
    }

    fn load_leases(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        let Some(folder) = self.runs.folder_of(run_id) else {
            return;
        };
        let work = self.runs_backend.leases(folder);
        self.runs_job(
            RunsJob::load(None),
            work,
            move |view, leases, _| {
                if view.selected_run_id() == Some(run_id) {
                    view.runs.apply_leases(leases);
                }
            },
            cx,
        );
    }

    fn refresh_metrics(&mut self, run_ids: Vec<AgentRunId>, cx: &mut Context<Self>) {
        if run_ids.is_empty() {
            return;
        }
        let work = self.runs_backend.metrics(run_ids);
        let ticket = self.runs.next_metrics_ticket();
        self.runs_job(
            RunsJob::new(None, copy::AGENT_RUNS_LOAD_FAILED, element_ids::AGENT_RUNS_METRICS_GROUP),
            work,
            move |view, metrics, _| view.runs.merge_metrics(ticket, metrics),
            cx,
        );
    }

    fn publish_attention(&mut self, cx: &mut Context<Self>) {
        let attention = match self.runs.attention() {
            Some(notice) => {
                let need = match self.runs.refused_sign_in_run() {
                    Some(run_id) => Attention::SignIn(Some(run_id)),
                    None => Attention::Plain,
                };
                Some((notice, need))
            }
            None => self.model.waiting_for_sign_in().map(|(text, run)| {
                let run = run.and_then(|run| match AgentRunId::try_from(run) {
                    Ok(run_id) => Some(run_id),
                    Err(error) => {
                        tracing::warn!(%error, "a flow names no usable run");
                        None
                    }
                });
                ((text, None), Attention::SignIn(run))
            }),
        };
        let notice = attention.as_ref().map(|(notice, _)| notice);
        if notice == self.published_attention.as_ref() {
            return;
        }
        self.published_attention = notice.cloned();
        dismiss_group(&self.messages, element_ids::AGENT_RUN_ATTENTION_GROUP, cx);
        if let Some((notice, need)) = attention {
            self.publish_attention_message(notice, need, cx);
        }
    }

    fn refresh_waiting_calls(&mut self, cx: &mut Context<Self>) {
        let asked = self.runs.running_count() > 0 || !self.runs.waiting_calls().is_empty();
        if self.calls_in_flight || !asked {
            return;
        }
        self.calls_in_flight = true;
        let work = self
            .runs_backend
            .waiting_tool_calls(self.runs.live_repositories(), self.run_owners.clone());
        self.runs_job(
            RunsJob::new(
                None,
                copy::AGENT_TOOL_CALLS_LOAD_FAILED,
                element_ids::AGENT_TOOL_CALLS_LOAD_GROUP,
            )
            .failing(|view| view.calls_in_flight = false),
            work,
            |view, (owners, waiting), cx| {
                view.calls_in_flight = false;
                view.run_owners = owners;
                view.show_waiting_calls(waiting.into_iter().map(|held| held.call).collect(), cx);
            },
            cx,
        );
    }

    fn show_waiting_calls(&mut self, calls: Vec<WaitingToolCall>, cx: &mut Context<Self>) {
        let known = self.runs.waiting_calls().to_vec();
        if !self.runs.apply_waiting_calls(calls) {
            return;
        }
        let runs = &self.runs;
        let waiting = runs.waiting_calls();
        self.messages.update(cx, |messages, cx| {
            let codes = waiting.iter().map(|call| call.call_id.as_str()).collect::<Vec<_>>();
            messages.dismiss_group_except(element_ids::AGENT_TOOL_CALLS_GROUP, &codes, cx);
            for call in waiting.iter().filter(|call| !known.contains(call)) {
                let Some(run) = runs.run(call.run_id) else {
                    continue;
                };
                let text = copy::agent_tool_call_notice(run_title(run), call.tool.wire_name());
                let key = MessageKey {
                    group: element_ids::AGENT_TOOL_CALLS_GROUP.to_owned(),
                    kind: MessageKind::AgentRunFailed,
                    code: Some(call.call_id.clone()),
                };
                messages.push_keyed_severity(key, MessageSeverity::Warning, text, None, cx);
            }
        });
        cx.notify();
    }

    fn answer_tool_call(&mut self, call_id: &str, approve: bool, cx: &mut Context<Self>) {
        let Some(call) = self.runs.take_waiting_call(call_id) else {
            return;
        };
        let Some(run) = self.runs.run(call.run_id) else {
            return;
        };
        let common = PathBuf::from(&run.repository_id);
        let waiting = self.runs.waiting_calls().iter().map(|call| call.call_id.as_str());
        let codes = waiting.collect::<Vec<_>>();
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group_except(element_ids::AGENT_TOOL_CALLS_GROUP, &codes, cx);
        });
        let work =
            self.runs_backend.answer_tool_call(common, self.run_owners.clone(), call, approve);
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_ANSWERING_TOOL_CALL),
                copy::AGENT_TOOL_CALL_ANSWER_FAILED,
                element_ids::AGENT_TOOL_CALL_ANSWER_GROUP,
            ),
            work,
            |_, (), _| {},
            cx,
        );
    }

    fn load_detail(&mut self, run_id: AgentRunId, tracked: bool, cx: &mut Context<Self>) {
        if self.runs.run(run_id).is_some_and(|run| self.runs.folder_missing(run)) {
            return;
        }
        self.load_flow_link(run_id, cx);
        self.load_model_pool(run_id, cx);
        self.load_changes(run_id, cx);
        self.load_leases(run_id, cx);
        if self.channels.model.run != Some(run_id) {
            self.channel_tab_opened(cx);
        }
        let work = self.runs_backend.detail(run_id, None, None);
        let label = tracked.then_some(copy::JOB_LOADING_AGENT_RUN_DETAIL);
        self.runs_job(
            RunsJob::load(label).of_listed_run(),
            work,
            |view, detail, cx| {
                view.runs.apply_detail(detail);
                view.publish_attention(cx);
                view.load_output_if_wanted(cx);
                view.load_first_result(cx);
            },
            cx,
        );
    }

    fn load_history(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.runs.history_request() else {
            return;
        };
        let (run_id, after_step, after_artifact) = request.clone();
        let work = self.runs_backend.detail(run_id, after_step, after_artifact);
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_AGENT_RUN_DETAIL)).of_listed_run(),
            work,
            move |view, page, _| view.runs.apply_history(&request, page),
            cx,
        );
    }

    fn publish(&mut self, run_id: AgentRunId, replace: bool, cx: &mut Context<Self>) {
        let Some(folder) = self.runs.folder_of(run_id) else {
            return;
        };
        let work = self.runs_backend.publish(folder.clone(), run_id, replace);
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_PUBLISHING_AGENT_RUN),
                copy::AGENT_RUNS_PUBLISH_FAILED,
                element_ids::AGENT_RUNS_PUBLISH_GROUP,
            ),
            work,
            move |view, outcome, cx| {
                if let AuthorPublishOutcome::Refused {
                    reason: AuthorPublishRefusal::EarlierIdentity,
                } = outcome
                {
                    view.runs.ask_replace(run_id);
                    cx.notify();
                } else {
                    let (severity, summary) = publish_notice(&outcome);
                    let open = match outcome {
                        AuthorPublishOutcome::Published { record } => Some(
                            open_pull_request_action(folder, record.id.as_str().to_owned(), cx),
                        ),
                        _ => None,
                    };
                    push_severity(&view.messages, severity, summary, None, open, cx);
                }
                if view.selected_run_id() == Some(run_id) {
                    view.load_detail(run_id, false, cx);
                }
            },
            cx,
        );
    }

    fn load_output_if_wanted(&mut self, cx: &mut Context<Self>) {
        let Some(run_id) = self.runs.output_wanted() else {
            return;
        };
        let backend = self.runs_backend.clone();
        let read = self.runs_backend.current_output(run_id);
        let work: RuntimeFuture<_> = Box::pin(async move {
            match read.await {
                Ok(read) => Ok(LoadedOutput::Read(read)),
                Err(error) => {
                    let note = output_note(&error).ok_or(error)?;
                    let stored = backend.stored_output(run_id).await?;
                    Ok(stored.map_or(LoadedOutput::Note(note), LoadedOutput::Stored))
                }
            }
        });
        self.runs_job_settling(
            RunsJob::new(
                Some(copy::JOB_LOADING_AGENT_RUN_OUTPUT),
                copy::AGENT_OUTPUT_LOAD_FAILED,
                element_ids::AGENT_OUTPUT_LOAD_GROUP,
            ),
            JobTracking::finished(),
            work,
            move |view| view.runs.settle_output(run_id),
            move |view, loaded, _| match loaded {
                LoadedOutput::Read(read) => view.runs.apply_current_output(run_id, &read),
                LoadedOutput::Stored(text) => view.runs.apply_output_text(run_id, &text),
                LoadedOutput::Note(note) => view.runs.apply_output_note(run_id, note),
            },
            cx,
        );
    }

    fn load_first_result(&mut self, cx: &mut Context<Self>) {
        let Some((run_id, artifact_id)) = self.runs.request_first_result() else {
            return;
        };
        let work = self.runs_backend.artifact_text(run_id, artifact_id);
        self.runs_job_settling(
            RunsJob::new(
                Some(copy::JOB_LOADING_AGENT_RUN_OUTPUT),
                copy::AGENT_OUTPUT_LOAD_FAILED,
                element_ids::AGENT_OUTPUT_LOAD_GROUP,
            )
            .of_listed_run(),
            JobTracking::finished(),
            work,
            move |view| view.runs.release_first_result(run_id),
            move |view, text, _| view.runs.apply_first_result(run_id, &text),
            cx,
        );
    }

    fn load_latest_output(&mut self, cx: &mut Context<Self>) {
        let Some(run_id) = self.runs.live_output_run().filter(|_| !self.output_in_flight) else {
            return;
        };
        self.output_in_flight = true;
        let work = self.runs_backend.current_output(run_id);
        self.runs_job_settling(
            RunsJob::new(
                None,
                copy::AGENT_OUTPUT_LOAD_FAILED,
                element_ids::AGENT_OUTPUT_LOAD_GROUP,
            )
            .of_listed_run(),
            JobTracking::finished(),
            work,
            |view| view.output_in_flight = false,
            move |view, read, _| view.runs.apply_current_output(run_id, &read),
            cx,
        );
    }

    fn load_changes(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        if self.changes_read == Some(run_id) {
            self.changes_again = true;
            return;
        }
        self.changes_read = Some(run_id);
        self.changes_again = false;
        let work = self.runs_backend.run_changes(run_id);
        self.runs_job_settling(
            RunsJob::new(
                None,
                copy::AGENT_CHANGES_LOAD_FAILED,
                element_ids::AGENT_CHANGES_LOAD_GROUP,
            )
            .of_listed_run(),
            JobTracking::finished(),
            work,
            |view| view.changes_read = None,
            move |view, changes, cx| {
                view.runs.apply_changes(run_id, changes);
                if view.changes_again && view.selected_run_id() == Some(run_id) {
                    view.load_changes(run_id, cx);
                }
            },
            cx,
        );
    }

    fn open_changes(&mut self, cx: &mut Context<Self>) {
        let (Some(repository), Some(target)) = (self.selected_folder(), self.runs.changes_target())
        else {
            return self.warn(copy::AGENT_CHANGES_CANNOT_OPEN, cx);
        };
        self.runs.close_window();
        cx.emit(AgentChangesRequested { repository, target });
    }

    fn open_attached_terminal(
        &mut self,
        run_id: AgentRunId,
        name: String,
        kind: TerminalTabKind,
        cx: &mut Context<Self>,
    ) {
        let size = GridSize {
            columns: theme::TERMINAL_INITIAL_COLUMNS,
            rows: theme::TERMINAL_INITIAL_ROWS,
            cell_width: theme::TERMINAL_INITIAL_CELL_WIDTH_PX,
            cell_height: theme::TERMINAL_INITIAL_CELL_HEIGHT_PX,
        };
        let (work, job, failed) = match kind {
            TerminalTabKind::Watch => (
                self.runs_backend.watch_output(run_id, size),
                copy::JOB_OPENING_RUN_WATCH,
                copy::AGENT_RUN_OUTPUT_FAILED,
            ),
            TerminalTabKind::Machine | TerminalTabKind::Shell => (
                self.runs_backend.open_machine_terminal(run_id, size),
                copy::JOB_OPENING_MACHINE_TERMINAL,
                copy::AGENT_RUNS_MACHINE_TERMINAL_FAILED,
            ),
        };
        self.runs_job(
            RunsJob::new(Some(job), failed, element_ids::AGENT_RUNS_CONTROL_GROUP),
            work,
            move |_, session, cx| cx.emit(AgentAttachedTerminalOpened { session, name, kind }),
            cx,
        );
    }

    fn take_over(&mut self, cx: &mut Context<Self>) {
        let (Some(repository), Some((run_id, revision, directory, name))) =
            (self.selected_folder(), self.runs.takeover())
        else {
            return;
        };
        self.runs.close_window();
        self.channels.model.drop_grant(run_id);
        let work = self.runs_backend.take_over(run_id, revision);
        let held = (run_id, directory.clone());
        self.runs_job_settling(
            RunsJob::new(
                Some(copy::JOB_TAKING_OVER_RUN),
                copy::AGENT_RUNS_TAKE_OVER_FAILED,
                element_ids::AGENT_RUNS_CONTROL_GROUP,
            ),
            JobTracking::finished(),
            work,
            move |view| view.held_runs.push(held),
            move |view, run, cx| {
                view.runs.apply_run(run);
                if view.selected_run_id() == Some(run_id) {
                    view.load_detail(run_id, false, cx);
                }
                cx.emit(AgentTerminalRequested { repository, directory, name });
            },
            cx,
        );
    }

    pub(crate) fn set_terminal_writers(
        &mut self,
        writers: TerminalWriters,
        cx: &mut Context<Self>,
    ) {
        self.terminal_writers = writers;
        self.release_unused_holds(cx);
    }

    fn release_unused_holds(&mut self, cx: &mut Context<Self>) {
        let writers = &self.terminal_writers;
        let (kept, ended): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held_runs)
            .into_iter()
            .partition(|(_, folder)| writers.write_in(folder));
        self.held_runs = kept;
        for (run_id, _) in ended {
            let work = self.runs_backend.give_back(run_id);
            let messages = self.messages.clone();
            cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
                if let Err(error) = work.await {
                    let detail = Some(error.to_string());
                    deliver_from_task(&messages, copy::AGENT_RUNS_CONTROL_FAILED, detail, cx);
                }
            })
            .detach();
        }
    }

    fn person_writes_in_run(&self, run_id: AgentRunId) -> bool {
        self.runs
            .run(run_id)
            .and_then(|run| run.worktree_path.as_deref())
            .is_some_and(|folder| self.terminal_writers.write_in(Path::new(folder)))
    }

    fn load_artifact_chunk(&mut self, cx: &mut Context<Self>) {
        let (Some(run_id), Some((artifact_id, offset))) =
            (self.selected_run_id(), self.runs.next_artifact_request())
        else {
            return;
        };
        let work = self.runs_backend.artifact_chunk(run_id, artifact_id, offset);
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_AGENT_RUN_ARTIFACT)).of_listed_run(),
            work,
            |view, chunk, cx| {
                if let Err(error) = view.runs.apply_artifact_chunk(&chunk) {
                    report_to(
                        &view.messages,
                        element_ids::AGENT_RUNS_LOAD_GROUP,
                        MessageKind::AgentRunFailed,
                        None,
                        copy::AGENT_RUNS_LOAD_FAILED,
                        error.to_string(),
                        cx,
                    );
                }
            },
            cx,
        );
    }

    fn refresh_changed_runs(&mut self, cx: &mut Context<Self>) {
        if self.poll_in_flight || !self.reload.due(Instant::now()) {
            return;
        }
        if !self.runs.loaded() {
            self.reload_runs(cx);
            return;
        }
        self.poll_in_flight = true;
        self.store_changed = false;
        let work = self.runs_backend.replay(self.runs.last_sequence());
        self.runs_job(
            RunsJob::new(None, copy::AGENT_RUNS_LOAD_FAILED, element_ids::AGENT_RUNS_POLL_GROUP)
                .failing(|view| {
                    view.poll_in_flight = false;
                    view.store_changed = true;
                }),
            work,
            |view, replay, cx| {
                view.poll_in_flight = false;
                view.channels.model.retire_grants(&replay);
                match view.runs.apply_replay(&replay) {
                    ReplayOutcome::Reload => view.reload_runs(cx),
                    ReplayOutcome::Refresh(ids) => {
                        let selected = view.selected_run_id().filter(|run_id| ids.contains(run_id));
                        if !ids.is_empty() && view.runs.window() == Some(AgentWindow::Setup) {
                            view.load_worktrees(None, cx);
                        }
                        if !ids.is_empty() && view.runs.window() == Some(AgentWindow::Usage) {
                            view.load_stats(cx);
                        }
                        view.refresh_metrics(ids, cx);
                        if let Some(run_id) = selected {
                            view.load_detail(run_id, false, cx);
                        }
                    }
                }
                if view.shown {
                    view.channel_tab_opened(cx);
                }
            },
            cx,
        );
    }

    fn run_control(&mut self, (run_id, revision, control): ControlRequest, cx: &mut Context<Self>) {
        if matches!(
            control,
            RunControl::Resume | RunControl::CheckInbox | RunControl::Finish | RunControl::Cancel
        ) && self.person_writes_in_run(run_id)
        {
            return self.warn(copy::TERMINAL_CLOSE_BEFORE_GIVING_BACK, cx);
        }
        self.channels.model.drop_grant(run_id);
        let work = match control {
            RunControl::Pause => self.runs_backend.pause(run_id, revision),
            RunControl::Resume | RunControl::CheckInbox => {
                self.runs_backend.resume(run_id, revision)
            }
            RunControl::Finish => self.runs_backend.finish(run_id, revision),
            RunControl::Cancel => self.runs_backend.cancel(run_id, revision),
            RunControl::RunAgain => return self.rerun(run_id, cx),
            RunControl::Publish => return self.publish(run_id, false, cx),
        };
        self.runs_job(
            RunsJob::new(
                Some(control.job_label()),
                copy::AGENT_RUNS_CONTROL_FAILED,
                element_ids::AGENT_RUNS_CONTROL_GROUP,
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

    fn pass_decision(&mut self, gate: DecisionGate, cx: &mut Context<Self>) {
        match gate {
            DecisionGate::Send(request) => self.decide(request, cx),
            DecisionGate::Stale => self.warn(copy::FLOW_DECISION_STALE, cx),
            DecisionGate::Ignored => {}
        }
    }

    fn decide(&mut self, request: DecisionRequest, cx: &mut Context<Self>) {
        let decided = request.execution_id.clone();
        let work = self.backend.decide(request.execution_id, request.revision, request.decision);
        self.runs_job_settling(
            RunsJob::new(
                Some(copy::JOB_DECIDING_FLOW),
                copy::AGENT_RUNS_FLOW_DECISION_FAILED,
                element_ids::AGENT_RUNS_DECIDE_GROUP,
            ),
            JobTracking::finished(),
            work,
            move |view| view.model.settle_decision(&decided),
            |view, execution, cx| {
                view.model.apply_execution(execution);
                view.publish_attention(cx);
            },
            cx,
        );
    }

    fn load_model_pool(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        if self.model.accounts.is_empty() {
            self.load_accounts(cx);
        }
        let work = self.runs_backend.model_pool(run_id);
        self.runs_job(
            RunsJob::new(
                None,
                copy::AGENT_MODEL_POOL_FAILED,
                copy::AGENT_MODEL_POOL_GROUP.as_str(),
            ),
            work,
            move |view, pool, _| view.runs.apply_model_pool(run_id, pool),
            cx,
        );
    }

    fn load_flow_link(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        let work = self.runs_backend.flow_of(run_id);
        self.runs_job(
            RunsJob::new(
                None,
                copy::AGENT_RUNS_FLOW_LINK_FAILED,
                element_ids::AGENT_RUNS_FLOW_LINK_GROUP,
            ),
            work,
            move |view, execution, _| view.runs.apply_flow(run_id, execution),
            cx,
        );
    }

    fn run_action(&mut self, action: AgentRunAction, cx: &mut Context<Self>) {
        match action {
            AgentRunAction::SetMode(mode) => {
                self.runs.mode = mode;
                if mode.needs_runs() && !self.runs.loaded() {
                    self.reload_runs(cx);
                }
            }
            AgentRunAction::Select(run_id) => {
                self.runs.close_window();
                self.select_run_with_thread(run_id, None, cx);
            }
            AgentRunAction::ToggleGroup(group) => self.runs.toggle_group(group),
            AgentRunAction::AddSignIn => self.request_added_sign_in(cx),
            AgentRunAction::OpenWindow(window) => self.open_window(window, cx),
            AgentRunAction::CloseWindow => self.runs.close_window(),
            AgentRunAction::OpenFlowRun => {
                self.runs.close_window();
                if let Some(execution) = self.runs.flow_link().cloned() {
                    self.open_flow_execution(execution, cx);
                }
            }
            AgentRunAction::Control(run_id, control) => {
                if let Some(request) = self.runs.request(run_id, control) {
                    self.run_control(request, cx);
                }
            }
            AgentRunAction::ConfirmControl => match self.runs.confirm() {
                Some((run_id, _, RunControl::Publish)) => self.publish(run_id, true, cx),
                Some(request) => self.run_control(request, cx),
                None => {}
            },
            AgentRunAction::DismissConfirm => self.runs.cancel_confirm(),
            AgentRunAction::AnswerToolCall { call_id, approve } => {
                self.answer_tool_call(&call_id, approve, cx);
            }
            AgentRunAction::SetTab(tab) => {
                self.runs.set_tab(tab);
                self.load_output_if_wanted(cx);
            }
            AgentRunAction::ToggleFollow => {
                self.runs.toggle_follow();
                self.run_log.refresh();
            }
            AgentRunAction::CopyLog => {
                if let Err(error) = self.run_log.copy(cx) {
                    self.report_run_log(&error, copy::AGENT_RUNS_LOG_COPY_FAILED, cx);
                }
            }
            AgentRunAction::ToggleLogWrap => self.run_log.toggle_wrap(),
            AgentRunAction::FoldLog(fold) => self.run_log.fold(fold),
            AgentRunAction::OpenArtifact(artifact_id) => {
                self.runs.begin_artifact(artifact_id);
                self.load_artifact_chunk(cx);
                self.runs.open_window(AgentWindow::Log);
            }
            AgentRunAction::LoadMoreArtifact => self.load_artifact_chunk(cx),
            AgentRunAction::LoadMoreHistory => self.load_history(cx),
            AgentRunAction::OpenChanges => self.open_changes(cx),
            AgentRunAction::ReadChangesAgain => {
                if let Some(run_id) = self.selected_run_id() {
                    self.load_changes(run_id, cx);
                }
            }
            AgentRunAction::OpenWorktree => {
                if let Some(path) = self.runs.openable_worktree() {
                    self.runs.close_window();
                    cx.emit(AgentWorktreeRequested(path));
                }
            }
            AgentRunAction::OpenTerminal => {
                self.runs.close_window();
                if let Some((run_id, name)) = self.runs.machine_terminal() {
                    self.open_attached_terminal(run_id, name, TerminalTabKind::Machine, cx);
                } else if let Some(repository) = self.selected_folder()
                    && let Some((directory, name)) = self.runs.terminal_place()
                {
                    cx.emit(AgentTerminalRequested { repository, directory, name });
                }
            }
            AgentRunAction::WatchOutput => {
                self.runs.close_window();
                if let Some((run_id, name)) = self.runs.watchable() {
                    self.open_attached_terminal(run_id, name, TerminalTabKind::Watch, cx);
                }
            }
            AgentRunAction::TakeOver => self.take_over(cx),
            AgentRunAction::NewTask => {
                if !self.runs.unavailable()
                    && !self.task_pending()
                    && let Some(repository) = self.repository.clone()
                {
                    self.open_task(repository, cx);
                }
            }
            AgentRunAction::SetRepositoryPicker(open) => self.repository_picker = open,
            AgentRunAction::PickTaskRepository(index) => {
                let picked = self.pickable_repositories().get(index).map(|pick| pick.path.clone());
                if let Some(repository) = picked.filter(|_| !self.task_pending()) {
                    self.open_task(repository, cx);
                }
            }
            AgentRunAction::EditTask(field, text) => {
                self.update_task(|draft| draft.set(field, text))
            }
            AgentRunAction::SetTaskKind(kind) => self.update_task(|draft| draft.kind = kind),
            AgentRunAction::ClearTaskBase => {
                self.update_task(AgentTaskDraft::clear_base);
                self.load_task_branches(cx);
            }
            AgentRunAction::SetTaskBranchMenu(slot, open) => {
                self.update_task(|draft| draft.set_branch_menu(slot, open))
            }
            AgentRunAction::PickTaskBranch(slot, name) => {
                self.update_task(|draft| draft.pick_branch(slot, name))
            }
            AgentRunAction::OpenTicket(key) => {
                if let Some(repository) = self.selected_folder() {
                    cx.emit(AgentTicketRequested { repository, key, describe: None });
                }
            }
            AgentRunAction::RetryTicketDescription => {
                let issue = self.task.as_mut().and_then(AgentTaskDraft::retry_description);
                if let Some((repository, issue)) = self.task_repository.clone().zip(issue) {
                    let key = issue.issue_id.clone();
                    cx.emit(AgentTicketRequested { repository, key, describe: Some(issue) });
                }
            }
            AgentRunAction::SetTaskFlowMenu(open) => {
                self.update_task(|draft| draft.flow_menu = open)
            }
            AgentRunAction::PickTaskFlow(flow) => self.update_task(|draft| draft.pick_flow(flow)),
            AgentRunAction::SetTaskAccountMenu(open) => {
                self.update_task(|draft| draft.account_menu = open)
            }
            AgentRunAction::PickTaskAccount(account) => {
                self.update_task(|draft| draft.pick_account(account))
            }
            AgentRunAction::SubmitTask => self.submit_task(cx),
            AgentRunAction::CloseTask => {
                if !self.task_pending() {
                    self.task_drafts.keep(self.task_repository.as_deref(), self.task.take());
                }
            }
            AgentRunAction::PickStartAnswer(answer) => self.start_question.pick(answer),
            AgentRunAction::ConfirmStartAnswer => self.confirm_start_answer(cx),
            AgentRunAction::CancelStartQuestion => self.start_question.cancel(),
            AgentRunAction::OpenAgentsDocs => open_external(
                Ok(Some(AGENTS_DOCS_URL.to_owned())),
                copy::AGENT_ACCESS_DOCS_OPEN_FAILED,
                &self.messages,
                None,
                cx,
            ),
            AgentRunAction::OpenChecks => {
                if let Some(repository) = self.home_path() {
                    self.open_checks(repository, cx);
                }
            }
            AgentRunAction::ApproveEnvironment => self.review_run_environment(cx),
            AgentRunAction::OpenAgentAccessQuestion => {
                if let Some(path) = self.selected_folder() {
                    self.start_question.open_choice(path);
                }
            }
        }
        cx.notify();
    }

    fn open_window(&mut self, window: AgentWindow, cx: &mut Context<Self>) {
        self.runs.open_window(window);
        match window {
            AgentWindow::Setup => self.open_setup(cx),
            AgentWindow::Log => {
                self.load_output_if_wanted(cx);
                self.run_log.refresh();
            }
            AgentWindow::Details | AgentWindow::Messages => self.channel_tab_opened(cx),
            AgentWindow::Usage => self.load_stats(cx),
            AgentWindow::Refused => {}
        }
    }

    fn window_layer(
        &mut self,
        now_seconds: i64,
        on_action: &ActionHandler<AgentRunAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self.runs.window()?;
        let body = match shown {
            AgentWindow::Details => {
                let tooling = self.tooling_panel(cx);
                agent_details_body(&self.runs, now_seconds, tooling, on_action)
            }
            AgentWindow::Log => {
                let find = self.prepare_run_log(window, cx);
                let pane = &self.run_log;
                let view = RunLogView { log: &pane.log, find: &find, scroll: &pane.scroll };
                agent_log_body(&self.runs, &view, on_action)
            }
            AgentWindow::Refused => agent_refused_body(&self.runs),
            AgentWindow::Messages => self.bus_panel(window, cx),
            AgentWindow::Setup => {
                let guide = self.setup_guide(cx).into_any_element();
                let [environment, pool] = self.environment_panels(cx);
                let checks = self.checks_row(cx);
                let panels = [guide, checks, environment, pool];
                agent_setup_body(&self.runs, &self.worktrees, panels, on_action)
            }
            AgentWindow::Usage => agent_usage_body(&self.runs),
        };
        Some(agent_window(shown, body, &self.window_focus.trap, on_action))
    }

    pub fn holds_flow_text(&self) -> bool {
        self.model.holds_text()
    }

    pub fn holds_task_text(&self) -> bool {
        let open = self.task.as_ref().is_some_and(|task| !task.is_pending() && task.written());
        open || self.task_drafts.holds_text()
    }

    pub fn discard_task_text(&mut self) {
        if !self.task_pending() {
            self.task = None;
        }
        self.task_drafts = TaskDrafts::default();
        self.model.discard_text();
    }

    pub fn prepare_task(&mut self, base: TaskBase, cx: &mut Context<Self>) {
        if !self.task_pending() {
            if self.task.is_none() {
                self.task_repository = self.repository.clone();
                self.task = self.task_drafts.resume(self.task_repository.as_deref());
            }
            self.update_task(|draft| draft.set_base(base));
            self.load_task_branches(cx);
            self.load_accounts(cx);
        }
        cx.notify();
    }

    pub fn describe_ticket(
        &mut self,
        repository: &Path,
        key: &str,
        description: Option<Option<String>>,
        cx: &mut Context<Self>,
    ) {
        if self.task_repository.as_deref() == Some(repository) {
            self.update_task(|draft| draft.described(key, description));
        }
        cx.notify();
    }

    pub fn prepare_ticket(&mut self, ticket: &IssueTicket, cx: &mut Context<Self>) {
        if let Some(reason) = self.task_refusal(&ticket.repository) {
            push_note(&self.messages, reason, None, cx);
        } else if !self.task_pending() {
            self.open_task(ticket.repository.clone(), cx);
            let resumed = self.task.replace(AgentTaskDraft::for_ticket(ticket));
            self.task_drafts.keep(Some(&ticket.repository), resumed);
        }
        cx.notify();
    }

    pub fn open_mode(&mut self, mode: AgentsMode, cx: &mut Context<Self>) {
        self.runs.mode = mode;
        cx.notify();
    }

    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        if !shown {
            return;
        }
        self.reload(cx);
        self.sync_setup(cx);
        self.model.reset_preflight();
        self.sync_preflight(cx);
        if self.runs.mode.needs_runs() && !self.runs.loaded() {
            self.reload_runs(cx);
        } else if self.store_changed {
            self.refresh_changed_runs(cx);
        }
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        if self.model.pending {
            return;
        }
        let work = self.backend.load();
        let job = RunsJob::pending(
            copy::JOB_LOADING_FLOWS,
            copy::FLOWS_LOAD_FAILED,
            element_ids::FLOWS_LOAD_GROUP,
        );
        self.run(job, work, None, cx);
        self.load_accounts(cx);
    }

    fn run(
        &mut self,
        job: RunsJob,
        work: RuntimeFuture<FlowListing>,
        sent: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.runs_job(
            job,
            work,
            move |view, listing, cx| {
                if let Some(sent) = &sent {
                    view.model.clear_sent(sent);
                }
                if listing.opened.is_some() && view.model.holds_edits() {
                    view.warn(copy::FLOW_CREATED_NOT_OPENED, cx);
                }
                if let Some(id) = view.model.apply(listing) {
                    view.open_flow(id, cx);
                }
            },
            cx,
        );
    }

    fn load_runs(&mut self, flow_id: String, cx: &mut Context<Self>) {
        self.load_runs_as(flow_id, Some(copy::JOB_LOADING_RUNS), cx);
    }

    fn follow_flow_runs(&mut self, cx: &mut Context<Self>) {
        if !self.shown || !self.flow_runs_changed || self.flow_runs_in_flight {
            return;
        }
        if let Some(id) = self.model.selected_id().map(str::to_owned) {
            self.flow_runs_changed = false;
            self.flow_runs_in_flight = true;
            self.load_runs_as(id, None, cx);
        }
    }

    fn load_runs_as(
        &mut self,
        flow_id: String,
        label: Option<::texts::Text>,
        cx: &mut Context<Self>,
    ) {
        let work = self.backend.executions(flow_id.clone());
        let job = RunsJob::flow(
            copy::JOB_LOADING_RUNS,
            copy::FLOW_RUNS_FAILED,
            element_ids::FLOW_RUNS_GROUP,
        );
        self.runs_job_settling(
            RunsJob { label, ..job },
            JobTracking::finished(),
            work,
            |view| view.flow_runs_in_flight = false,
            move |view, (executions, starters), cx| {
                view.model.apply_starters(starters);
                view.model.apply_executions(&flow_id, executions);
                view.publish_attention(cx);
                cx.notify();
            },
            cx,
        );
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
        self.runs_job(
            RunsJob::flow(
                copy::JOB_OPENING_FLOW,
                copy::FLOWS_OPEN_FAILED,
                element_ids::FLOWS_OPEN_GROUP,
            ),
            work,
            |view, record, cx| {
                let reconciled = view.model.set_record(record);
                view.report_edit(reconciled, cx);
                view.sync_preflight(cx);
            },
            cx,
        );
    }

    fn load_run_branches(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.model.run_branches_wanted() else {
            return;
        };
        let work = self.runs_backend.branches(repository.clone());
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_TASK_BRANCHES)),
            work,
            move |view, branches, _| view.model.set_run_branches(&repository, &branches),
            cx,
        );
    }

    fn sync_preflight(&mut self, cx: &mut Context<Self>) {
        self.load_run_branches(cx);
        let Some((path, definition)) = self.model.preflight_request() else {
            return;
        };
        let checking = self.backend.isolation(path.clone(), definition);
        let work: RuntimeFuture<Option<IsolationPreflight>> = Box::pin(async move {
            match checking.await {
                Ok(preflight) => Ok(Some(preflight)),
                Err(error) if needs_agent_choice(&error) => Ok(None),
                Err(error) => Err(error),
            }
        });
        let job = RunsJob::flow(
            copy::COMMON_CHECKING_AGENT_ISOLATION,
            copy::FLOW_ISOLATION_FAILED,
            element_ids::FLOWS_START_GROUP,
        )
        .failing(|view| view.model.fail_preflight());
        self.runs_job(
            job,
            work,
            move |view, preflight, _| match preflight {
                Some(preflight) => view.model.apply_preflight(&path, preflight),
                None => view.model.defer_preflight(&path),
            },
            cx,
        );
    }

    fn warn(&self, summary: impl Into<Label>, cx: &mut Context<Self>) {
        push_severity(&self.messages, MessageSeverity::Warning, summary, None, None, cx);
    }

    fn report_edit(&self, result: shared_errors::Result<()>, cx: &mut Context<Self>) {
        if let Err(error) = result {
            report_to(
                &self.messages,
                element_ids::FLOW_EDIT_GROUP,
                MessageKind::FlowEditRejected,
                None,
                copy::FLOW_EDIT_REJECTED,
                error.to_string(),
                cx,
            );
        }
    }

    fn edit(
        &mut self,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut FlowLibraryModel) -> shared_errors::Result<()>,
    ) {
        let result = op(&mut self.model);
        self.report_edit(result, cx);
    }

    fn validate(&mut self, cx: &mut Context<Self>) {
        match self.model.validate() {
            Ok(()) => {
                dismiss_group(&self.messages, element_ids::FLOW_EDIT_GROUP, cx);
                let summary = copy::FLOW_VALIDATE_PASSED.to_owned();
                push_severity(&self.messages, MessageSeverity::Info, summary, None, None, cx);
            }
            Err(error) => report_to(
                &self.messages,
                element_ids::FLOW_EDIT_GROUP,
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
        label: ::texts::Text,
        failure: ::texts::Text,
        work: RuntimeFuture<FlowRecord>,
        cx: &mut Context<Self>,
    ) {
        self.runs_job(
            RunsJob::pending(label, failure, element_ids::FLOW_SAVE_GROUP),
            work,
            |view, _, cx| view.reload(cx),
            cx,
        );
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
        if let Some(request) = self.model.version_request() {
            self.model.finish_editing();
            let work = self.backend.save_version(request);
            let job = RunsJob::pending(
                copy::JOB_SAVING_VERSION,
                copy::FLOW_SAVE_VERSION_FAILED,
                element_ids::FLOW_SAVE_GROUP,
            );
            self.runs_job(job, work, Self::settle_version, cx);
        }
    }

    fn settle_version(&mut self, saved: bool, cx: &mut Context<Self>) {
        if !saved {
            let reason = Error::Flow { reason: FlowRejection::DraftChanged };
            report_to(
                &self.messages,
                element_ids::FLOW_SAVE_GROUP,
                MessageKind::FlowLibraryFailed,
                None,
                copy::FLOW_SAVE_VERSION_FAILED,
                reason.to_string(),
                cx,
            );
        }
        self.reload(cx);
    }

    fn discard_draft(&mut self, cx: &mut Context<Self>) {
        match self.model.discard() {
            Ok(Some(definition)) => {
                let work = self.backend.save_draft(definition);
                self.persist(copy::JOB_SAVING_DRAFT, copy::FLOW_SAVE_DRAFT_FAILED, work, cx);
            }
            Ok(None) => {}
            Err(error) => self.report_edit(Err(error), cx),
        }
    }

    fn start_editing(&mut self, cx: &mut Context<Self>) {
        let included = self.model.selected_id().filter(|id| is_included_flow(id));
        match included.map(str::to_owned) {
            Some(id) => {
                self.model.edit_next_opened();
                self.flow_action(FlowAction::Duplicate(id), cx);
            }
            None if self.model.editing() && !self.model.unsaved() => self.model.finish_editing(),
            None => self.model.start_editing(),
        }
    }

    fn start_run(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_start() {
            return;
        }
        match self.model.start_request() {
            Ok((flow_id, version, package)) => {
                self.start_flow(flow_id, version, Box::new(package), cx)
            }
            Err(error) => self.report_flow_start(&error, cx),
        }
    }

    fn report_flow_start(&self, error: &Error, cx: &mut Context<Self>) {
        report_to(
            &self.messages,
            element_ids::FLOWS_START_GROUP,
            MessageKind::FlowLibraryFailed,
            None,
            copy::FLOWS_START_FAILED,
            error.to_string(),
            cx,
        );
    }

    fn start_flow(
        &mut self,
        flow_id: String,
        version: u32,
        package: Box<FlowPackage>,
        cx: &mut Context<Self>,
    ) {
        let work = self.backend.start(flow_id.clone(), version, (*package).clone());
        let path = PathBuf::from(&package.repository_path);
        let job = RunsJob::pending(
            copy::JOB_STARTING_FLOW,
            copy::FLOWS_START_FAILED,
            element_ids::FLOWS_START_GROUP,
        )
        .starting(PendingAgentStart::Flow { path, flow_id, version, package })
        .failing(Self::release_task);
        self.runs_job(
            job,
            work,
            |view, execution, cx| {
                view.task = None;
                view.model.discard_run();
                let flow_id = execution.flow_id.clone();
                view.runs.mode = AgentsMode::Flows;
                if view.model.selected_id() != Some(flow_id.as_str()) {
                    view.flow_action(FlowAction::Open(flow_id.clone()), cx);
                }
                view.model.show_started(execution);
                view.load_runs(flow_id, cx);
            },
            cx,
        );
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_create() {
            return;
        }
        let name = self.model.text(FlowField::NewName).to_owned();
        let work = self.backend.create(name.clone());
        let job = RunsJob::action(copy::JOB_CREATING_FLOW, copy::FLOWS_CREATE_FAILED);
        self.run(job, work, Some(name), cx);
    }

    fn submit_import(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_import() {
            return;
        }
        let text = self.model.text(FlowField::ImportText).to_owned();
        let work = self.backend.import_yaml(text.clone());
        let job = RunsJob::action(copy::JOB_IMPORTING_FLOW, copy::FLOWS_IMPORT_FAILED);
        self.run(job, work, Some(text), cx);
    }

    fn pick_import(&mut self, cx: &mut Context<Self>) {
        self.model.pending = true;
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
                view.model.pending = false;
                match outcome {
                    Some(Ok(text)) if view.model.importing() => {
                        view.model.set_text(FlowField::ImportText, text);
                    }
                    Some(Ok(_)) | None => {}
                    Some(Err((failure, reason))) => report_to(
                        &view.messages,
                        element_ids::FLOWS_ACTION_GROUP,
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
        let admitted = if matches!(field, FlowField::ImportText | FlowField::Yaml) {
            flows::ensure_yaml_within_limit(&text)
        } else {
            Ok(())
        };
        match admitted {
            Ok(()) => self.model.set_text(field, text),
            Err(error) if field == FlowField::Yaml => self.report_edit(Err(error), cx),
            Err(error) => report_to(
                &self.messages,
                element_ids::FLOWS_ACTION_GROUP,
                MessageKind::FlowLibraryFailed,
                None,
                copy::FLOWS_IMPORT_FAILED,
                error.to_string(),
                cx,
            ),
        }
    }

    fn flow_action(&mut self, action: FlowAction, cx: &mut Context<Self>) {
        if !matches!(action, FlowAction::Focus(_) | FlowAction::Edit(..)) {
            self.edit(cx, FlowLibraryModel::blur_step_text);
        }
        if self.model.holds_yaml(&action) {
            self.warn(copy::FLOW_YAML_UNAPPLIED, cx);
            cx.notify();
            return;
        }
        if action.needs_saved_draft()
            && let Some(name) = self.model.unsaved_name()
        {
            let name = name.to_owned();
            let summary = Label::sentence(move || copy::flow_unsaved_blocks(&name));
            self.warn(summary, cx);
            cx.notify();
            return;
        }
        match action {
            FlowAction::PickImportFile
            | FlowAction::SubmitImport
            | FlowAction::Duplicate(_)
            | FlowAction::SetArchived { .. }
                if self.model.pending => {}
            FlowAction::Focus(field) => {
                self.edit(cx, |model| model.focus(Some(field)));
            }
            FlowAction::Edit(field, text) => self.edit_flow_text(field, text, cx),
            FlowAction::ShowWindow(window) => {
                self.edit(cx, |model| model.show_window(window));
                if window == FlowWindow::Settings {
                    self.load_accounts(cx);
                }
            }
            FlowAction::CloseWindow => self.model.close_window(true),
            FlowAction::ApplyWindow => self.edit(cx, FlowLibraryModel::apply_window),
            FlowAction::Create => self.submit(cx),
            FlowAction::StartEditing => self.start_editing(cx),
            FlowAction::Unselect => self.model.unselect(),
            FlowAction::ShowArchived(archived) => {
                if let Some(id) = self.model.show_archived(archived) {
                    self.model.select(id.clone());
                    self.open_flow(id, cx);
                }
            }
            FlowAction::AllRuns => self.model.show_all_runs(),
            FlowAction::ConnectTo(to) => self.edit(cx, |model| model.connect_to(&to)),
            FlowAction::SubmitImport => self.submit_import(cx),
            FlowAction::PickImportFile => self.pick_import(cx),
            FlowAction::Open(id) => {
                self.model.select(id.clone());
                self.open_flow(id, cx);
            }
            FlowAction::SelectStep(id) => self.model.select_step(id),
            FlowAction::AddNode(kind) => {
                self.model.close_window(false);
                let centre = self.canvas.viewport().to_world(canvas_centre(&self.canvas_bounds));
                self.edit(cx, |model| model.add_node(kind, centre));
            }
            FlowAction::DeleteSelected => self.edit(cx, FlowLibraryModel::delete_selected),
            FlowAction::TogglePromotionMode => {
                self.edit(cx, FlowLibraryModel::toggle_promotion_mode)
            }
            FlowAction::SaveDraft => self.save_draft(cx),
            FlowAction::SaveVersion => self.save_version(cx),
            FlowAction::Validate => self.validate(cx),
            FlowAction::Discard => self.edit(cx, |model| model.show_window(FlowWindow::Discard)),
            FlowAction::ConfirmDiscard => {
                self.model.close_window(false);
                self.discard_draft(cx);
            }
            FlowAction::SetAgentMenu(open) => {
                self.model.agent_menu = open;
                if open {
                    self.load_accounts(cx);
                }
            }
            FlowAction::PickAgent(provider) => self.edit(cx, |model| model.pick_agent(provider)),
            FlowAction::Adjust { stepper, increase } => {
                self.edit(cx, |model| model.adjust(stepper, increase))
            }
            FlowAction::Disconnect { from, outcome } => {
                self.edit(cx, |model| model.disconnect(&from, &outcome))
            }
            FlowAction::Undo => self.edit(cx, FlowLibraryModel::undo),
            FlowAction::Redo => self.edit(cx, FlowLibraryModel::redo),
            FlowAction::AutoLayout => self.edit(cx, FlowLibraryModel::auto_layout),
            FlowAction::CopyStep => self.model.copy_step(),
            FlowAction::PasteStep => self.edit(cx, FlowLibraryModel::paste_step),
            FlowAction::DuplicateStep => self.edit(cx, FlowLibraryModel::duplicate_step),
            FlowAction::ToggleYaml => self.edit(cx, FlowLibraryModel::toggle_yaml),
            FlowAction::ApplyYaml => self.edit(cx, FlowLibraryModel::apply_yaml),
            FlowAction::ViewVersionYaml(number) => {
                self.edit(cx, |model| model.view_version_yaml(number))
            }
            FlowAction::UseVersion(number) => self.edit(cx, |model| model.use_version(number)),
            FlowAction::OpenAgentRun(id) => match AgentRunId::try_from(id) {
                Ok(run_id) => self.show_run(run_id, cx),
                Err(error) => report_to(
                    &self.messages,
                    element_ids::FLOW_RUNS_GROUP,
                    MessageKind::FlowLibraryFailed,
                    None,
                    copy::FLOW_RUN_OPEN_FAILED,
                    error.to_string(),
                    cx,
                ),
            },
            FlowAction::ShowRun(id) => self.model.show_run(&id),
            FlowAction::PrepareGuest => {
                cx.emit(AgentSetupSettingsRequested(ManagedPage::GuestImage));
            }
            FlowAction::ChooseOutcome { node, outcome } => self.model.choose_outcome(node, outcome),
            FlowAction::RunSimulation => self.edit(cx, FlowLibraryModel::run_simulation),
            FlowAction::SimulationStep(position) => self.model.show_simulation_step(position),
            FlowAction::SetUpChecks(repository) => self.open_checks(repository, cx),
            FlowAction::DecideRun(shown) => {
                let gate = self.model.request_decision(shown);
                self.pass_decision(gate, cx);
            }
            FlowAction::OpenRun => match self.model.release_version() {
                Some(subject) => {
                    self.model.open_release(subject);
                    self.preview_release(cx);
                }
                None => self.edit(cx, FlowLibraryModel::open_run),
            },
            FlowAction::Release(action) => self.release_action(action, cx),
            FlowAction::HideRun => self.model.close_run(),
            FlowAction::CloseRun => self.model.discard_run(),
            FlowAction::SelectRepository(index) => self.model.select_repository(index),
            FlowAction::SetRunRepositoryMenu(open) => self.model.set_run_repository_menu(open),
            FlowAction::SetRunBranchMenu(open) => self.model.set_run_branch_menu(open),
            FlowAction::PickRunBranch(branch) => self.model.pick_run_branch(branch),
            FlowAction::StartRun => self.start_run(cx),
            FlowAction::SelectTab(tab) => {
                self.model.select_tab(tab);
                if tab == FlowTab::Runs {
                    self.refresh_runs(cx);
                }
            }
            FlowAction::ConfirmDecision => {
                let gate = self.model.confirm_decision();
                self.pass_decision(gate, cx);
            }
            FlowAction::DismissDecision => self.model.cancel_decision(),
            FlowAction::SelectExecution(id) => self.model.select_execution(&id),
            FlowAction::SetRunFilter(filter) => self.model.set_run_filter(filter),
            FlowAction::RefreshRuns => self.refresh_runs(cx),
            FlowAction::Duplicate(id) => {
                let work = self.backend.duplicate(id);
                self.run(
                    RunsJob::action(copy::JOB_DUPLICATING_FLOW, copy::FLOWS_DUPLICATE_FAILED),
                    work,
                    None,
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
                self.run(RunsJob::action(label, failure), work, None, cx);
            }
        }
        self.sync_preflight(cx);
        cx.notify();
    }

    fn canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        let Some((count, read_only)) =
            self.model.canvas().map(|canvas| (canvas.definition.nodes.len(), canvas.read_only))
        else {
            return;
        };
        let mut picked = None;
        let mut edit = Ok(());
        match action {
            CanvasAction::Wheel { delta_x, delta_y } => {
                self.canvas.pan_zoom().wheel(delta_x, delta_y)
            }
            CanvasAction::Pinch { delta, at, .. } => self.canvas.pan_zoom().pinch(delta, at),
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
            CanvasAction::Delete if !read_only && self.model.focused().is_none() => {
                edit = self.model.delete_selected();
            }
            _ => {}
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
            } else if self.model.runs().pending_decision().is_some() {
                self.model.cancel_decision();
                cx.notify();
            } else if self.model.window() == Some(FlowWindow::Discard) {
                self.model.close_window(false);
                cx.notify();
            }
        }
    }

    fn split(&self, id: &'static str, side: SplitSide, cx: &mut Context<Self>) -> Stateful<Div> {
        split_pane_handle(
            id,
            self.model.panes.dragging(side),
            side.axis(),
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.model.panes.begin(side.pointer(event.position));
                cx.notify();
            }),
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.model.panes.reset();
                cx.notify();
            }),
        )
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.model.panes.is_dragging() {
            return;
        }
        if event.pressed_button == Some(MouseButton::Left) {
            self.model.panes.drag_to(f32::from(event.position.x));
        } else {
            self.model.panes.end();
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.model.panes.end() {
            cx.notify();
        }
    }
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
        if let Some(view) = self.model.canvas() {
            let area = self.canvas_bounds.get();
            self.canvas.settle(
                view.key,
                (area.width, area.height),
                view.definition,
                view.read_only,
            );
        }
        let path = self.model.simulated_path().into_iter().map(str::to_owned).collect();
        self.canvas.show_path(path);
        let on_canvas: CanvasHandler = bind(&cx.entity(), Self::canvas_action);
        let designer = FlowDesigner {
            session: &self.canvas,
            bounds: &self.canvas_bounds,
            focus: &self.canvas_focus,
            on_canvas: &on_canvas,
        };
        let entity = cx.entity();
        let on_action: ActionHandler<FlowAction> = bind(&entity, Self::flow_action);
        let now = epoch_seconds(SystemTime::now());
        let on_run_action: ActionHandler<AgentRunAction> = bind(&cx.entity(), Self::run_action);
        let rail_handle = self.split(SPLIT_HANDLE_ID, SplitSide::Sidebar, cx);
        let layout = v_flex()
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
            );
        let asking = self.runs.mode == AgentsMode::Runs && self.start_question.question().is_some();
        self.question_focus.follow_inside(asking, window, cx);
        let window_open = self.runs.mode == AgentsMode::Runs && self.runs.window().is_some();
        self.window_focus.follow_inside(window_open, window, cx);
        let modal_open = self.model.release.is_open()
            || self.model.run().is_open()
            || self.model.window().is_some_and(|window| window != FlowWindow::Discard);
        self.release_focus.follow_inside(modal_open, window, cx);
        self.checks_focus.follow_inside(self.checks.is_some(), window, cx);
        let row = || div().flex().size_full();
        let pane = |row: Div| div().flex_1().min_h_0().child(row);
        let repository = self
            .repository
            .as_deref()
            .filter(|_| self.runs.scope() == AgentsScope::Repository)
            .and_then(Path::file_name)
            .map(|name| SharedString::from(escape_control(&name.to_string_lossy())));
        let picker = self.repository_picker.then(|| {
            let rows = self.pickable_repositories().into_iter().enumerate();
            rows.map(|(index, choice)| PickerRow {
                id: agent_new_run_repository_id(index),
                label: escape_control(&choice.label).into(),
                refused: self.task_refusal(&choice.path).map(SharedString::from),
            })
            .collect()
        });
        let header = (self.runs.mode == AgentsMode::Runs).then(|| {
            let refused = self.repository.as_deref().and_then(|path| self.task_refusal(path));
            let refused = refused.map(SharedString::from);
            agent_mode_header(&self.runs, repository.clone(), picker, refused, &on_run_action)
        });
        let body = match self.runs.mode {
            AgentsMode::Runs => {
                let width = self.model.panes.rail().rendered_width();
                let workspace = {
                    let model = &self.channels.model;
                    let calls = model.tooling.ready().into_iter().flat_map(|tools| &tools.calls);
                    let messages = model
                        .bus_snapshot()
                        .into_iter()
                        .flat_map(|snapshot| &snapshot.conversation);
                    let activity = self.runs.activity(calls, messages);
                    let openable = self.runs.changes_target().is_some();
                    let changed_files = self.runs.selected_changes().map(|changes| {
                        agent_changed_files(changes, openable, &on_run_action).into_any_element()
                    });
                    let page = RunPage {
                        model: &self.runs,
                        now_seconds: now,
                        activity: &activity,
                        changed_files,
                        accounts: &self.model.accounts,
                    };
                    row()
                        .child(agent_run_list(
                            &self.runs,
                            &self.runs_scroll,
                            &run_search,
                            width,
                            now,
                            &on_run_action,
                        ))
                        .child(split_gutter(Some(rail_handle)))
                        .child(agent_run_page(page, &on_run_action))
                };
                let shown = self.window_layer(now, &on_run_action, window, cx);
                pane(workspace)
                    .children(shown)
                    .children(agent_run_confirmation(&self.runs, &on_run_action))
                    .children(agent_task_dialog(
                        self.task.as_ref().zip(self.task_repository.as_deref()),
                        &self.model.accounts,
                        self.model.startable(),
                        &self.task_focus,
                        &on_run_action,
                    ))
                    .children(self.start_question_modal(&on_run_action))
                    .children(self.environment_confirmation(cx))
            }
            AgentsMode::Flows => {
                let page = FlowPage {
                    model: &self.model,
                    now_seconds: now,
                    designer,
                    search: &flow_search,
                    runs_scroll: &self.flow_runs_scroll,
                    repository,
                    on_action: &on_action,
                    on_page: &on_run_action,
                };
                pane(row().child(flow_page(&page, rail_handle)))
                    .children(flow_window(&self.model, &self.release_focus.trap, &on_action))
                    .children(release_start_modal(
                        &self.model,
                        &self.release_focus.trap,
                        &on_action,
                    ))
                    .children(flow_decision_confirmation(&self.model, &on_action))
                    .children(flow_discard_confirmation(&self.model, &on_action))
                    .children(self.start_question_modal(&on_run_action))
            }
        };
        layout.children(header).child(body).children(self.checks_dialog(cx))
    }
}
