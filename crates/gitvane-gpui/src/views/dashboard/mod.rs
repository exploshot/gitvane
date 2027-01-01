mod activity;
mod consent;
mod header;
mod queue;
mod recents;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use chrono::Local;
use gitvane_core::lore_server::LoreHostQuestion;
use gitvane_core::remote_reopen::SessionClone;
use gitvane_core::remote_routing::is_outcome_unknown;
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, MouseDownEvent, Render, Subscription, WeakEntity, Window, div, px,
};
use shared_errors::{Error, Result};
use shared_types::AgentRunId;
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneCompletion, CloneDestination, CloneFailure, CloneJobUpdate,
    CloneTransport, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use tokio::runtime::Handle;
use workspace_runtime::dashboard::{
    DashboardFailure, DashboardSnapshot, RowFailureSource, RowState, StaleCause, UnavailableReason,
};
use workspace_runtime::dashboard_actions::{RecentAction, recent_actions};
use workspace_runtime::dashboard_filter::RecentFilter;
use workspace_runtime::dashboard_reopen::ReopenOutcome;
use workspace_runtime::dashboard_session::RemovedRecent;

use crate::atoms::{FocusRing, SearchInput};
use crate::copy;
use crate::element_ids::{DASHBOARD_ASIDE_COLUMN_SELECTOR, DASHBOARD_QUEUE_COLUMN_SELECTOR};
use crate::instrumentation::FirstFrameProbe;
use crate::jobs::{BackgroundJobs, JobCanceller, JobOutcome, describe, track};
use crate::messages::{
    MessageCentre, MessageSeverity, ToastAction, deliver_from_task, push_note, push_severity,
    toast_dropped_pin,
};
use crate::molecules::DialogFocus;
use shared_types::endpoint::is_remote_endpoint;
use texts::Label;
use workspace_runtime::recent_repositories::{
    ReconnectableRemoteRecent, RemoteRecentTarget, remote_recent_target,
};

use crate::model::{
    DashboardModel, PullRequestKeys, QueueGroup, QueueTarget, ReviewTarget, RowView, RunRow,
    SourceState, clone_offers_accounts, cloned_remote_uri,
};
use crate::picker::{directory_options, picked_paths};
use crate::remote::RemoteRuntime;
use crate::runtime::{DashboardRuntime, OpenedRepository, RuntimeFuture};
use crate::theme;
use crate::views::PullRequestPanel;
use recents::RepositorySort;

pub use consent::{ConsentDialog, ConsentOutcome};

pub struct RemoteRecentScan {
    pub target: Option<ReconnectableRemoteRecent>,
    pub malformed: Vec<(String, Error)>,
}

pub struct DashboardView {
    runtime: DashboardRuntime,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    probe: FirstFrameProbe,
    snapshot: DashboardSnapshot,
    filter: RecentFilter,
    model: DashboardModel,
    activation: Option<Subscription>,
    search: Option<SearchInput>,
    reopening: HashSet<String>,
    status_job: Option<u64>,
    user_refresh: bool,
    observed_generation: u64,
    opening: usize,
    queue_group: QueueGroup,
    queue_selected: usize,
    repository_sort: RepositorySort,
    pinned: HashSet<String>,
    agent_runs: SourceState<Vec<RunRow>>,
    queue_focus: FocusHandle,
    list_keys: PullRequestKeys,
    queue_focus_taken: bool,
    reported_failure: Option<String>,
    reported_failures: HashSet<String>,
    reported_watch_failures: BTreeMap<String, (::texts::Text, String)>,
    pull_requests: Option<Entity<PullRequestPanel>>,
    row_focus: FocusRing,
    remote: Option<Arc<RemoteRuntime>>,
    consent: Option<Entity<ConsentDialog>>,
    consent_focus: DialogFocus,
}

impl DashboardView {
    pub fn new(
        runtime: DashboardRuntime,
        messages: Entity<MessageCentre>,
        probe: FirstFrameProbe,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut receiver = runtime.subscribe();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let snapshot = receiver.borrow_and_update().clone();
                if this.update(cx, |view, cx| view.apply(snapshot, cx)).is_err() {
                    break;
                }
                if receiver.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
        let jobs = cx.new(|_| BackgroundJobs::new());
        Self::spawn_pins(runtime.pinned(), copy::PINS_LOAD_FAILED, &messages, cx);
        Self {
            runtime,
            messages,
            jobs,
            probe,
            snapshot: DashboardSnapshot::default(),
            filter: RecentFilter::default(),
            model: DashboardModel::empty(),
            activation: None,
            search: None,
            reopening: HashSet::new(),
            status_job: None,
            user_refresh: true,
            observed_generation: 0,
            opening: 0,
            queue_group: QueueGroup::All,
            queue_selected: 0,
            repository_sort: RepositorySort::Activity,
            pinned: HashSet::new(),
            agent_runs: SourceState::Idle,
            queue_focus: cx.focus_handle(),
            list_keys: PullRequestKeys::default(),
            queue_focus_taken: false,
            reported_failure: None,
            reported_failures: HashSet::new(),
            reported_watch_failures: BTreeMap::new(),
            pull_requests: None,
            row_focus: FocusRing::default(),
            remote: None,
            consent: None,
            consent_focus: DialogFocus::new(cx),
        }
    }

    pub fn with_pull_requests(
        mut self,
        panel: Entity<PullRequestPanel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let jobs = self.jobs.clone();
        panel.update(cx, |panel, cx| {
            panel.with_jobs(jobs);
            panel.load_programme_summaries(cx);
        });
        self.pull_requests = Some(panel);
        self
    }

    pub fn with_remote(mut self, remote: Arc<RemoteRuntime>) -> Self {
        self.remote = Some(remote);
        self
    }

    pub fn jobs(&self) -> &Entity<BackgroundJobs> {
        &self.jobs
    }

    pub fn runtime_handle(&self) -> Handle {
        self.runtime.handle().clone()
    }

    pub fn pull_request_panel(&self) -> Option<&Entity<PullRequestPanel>> {
        self.pull_requests.as_ref()
    }

    pub fn last_remote_recent(&self) -> RemoteRecentScan {
        let mut scan = RemoteRecentScan { target: None, malformed: Vec::new() };
        for row in &self.snapshot.rows {
            if !is_remote_endpoint(&row.entry.path) {
                continue;
            }
            match remote_recent_target(&row.entry.path) {
                Ok(RemoteRecentTarget::Reconnectable(target)) => {
                    scan.target = Some(target);
                    break;
                }
                Ok(RemoteRecentTarget::Session) => {}
                Err(error) => scan.malformed.push((row.entry.path.clone(), error)),
            }
        }
        scan
    }

    pub fn model(&self) -> &DashboardModel {
        &self.model
    }

    pub fn recents_settled(&self) -> bool {
        self.snapshot.generation != 0
            && !self.snapshot.refreshing
            && self.snapshot.recent_failure.is_none()
    }

    pub(super) fn without_repositories(&self) -> bool {
        self.recents_settled() && self.snapshot.rows.is_empty()
    }

    pub fn every_recent(&self) -> Vec<RowView> {
        DashboardModel::every_row(&self.snapshot, &Local)
    }

    pub fn jujutsu_paths(&self) -> HashSet<PathBuf> {
        let rows = self.snapshot.rows.iter();
        rows.filter(|row| row.summary().is_some_and(|summary| summary.jujutsu))
            .map(|row| PathBuf::from(row.path()))
            .collect()
    }

    pub fn footer_unavailable(&self) -> bool {
        let current = self.filter.current.as_deref();
        self.snapshot
            .rows
            .iter()
            .any(|row| row.needs_regrant() && current == Some(Path::new(row.path())))
    }

    pub fn is_opening(&self) -> bool {
        self.opening > 0
    }

    fn adjust_opening(&mut self, started: bool, cx: &mut Context<Self>) {
        self.opening = if started { self.opening + 1 } else { self.opening.saturating_sub(1) };
        cx.notify();
    }

    fn report(&self, summary: ::texts::Text, detail: Option<String>, cx: &mut Context<Self>) {
        push_note(&self.messages, summary, detail, cx);
    }

    pub fn set_refresh_suspended(&self, suspended: bool) {
        self.runtime.set_suspended(suspended);
    }

    fn observe_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.activation.is_some() {
            return;
        }
        self.activation = Some(cx.observe_window_activation(window, |this, window, _| {
            if window.is_window_active() {
                this.user_refresh = false;
                this.runtime.refresh();
            }
        }));
    }

    fn apply(&mut self, snapshot: DashboardSnapshot, cx: &mut Context<Self>) {
        let model = Self::next_model(&self.model, &snapshot, &self.filter);
        self.snapshot = snapshot;
        self.runtime.follow_snapshot();
        if model.recent_failure != self.reported_failure {
            if let Some(failure) = &model.recent_failure {
                self.report(copy::RECENT_FAILED, Some(failure.clone()), cx);
            }
            self.reported_failure = model.recent_failure.clone();
        }
        for (source, reported) in &model.watch_failures {
            if self.reported_watch_failures.get(source) != Some(reported) {
                self.report(reported.0, Some(reported.1.clone()), cx);
            }
        }
        self.reported_watch_failures = model.watch_failures.clone();
        self.report_row_failures(cx);
        self.model = model;
        self.track_status_job(cx);
        cx.notify();
    }

    fn track_status_job(&mut self, cx: &mut Context<Self>) {
        let cycle_completed = self.snapshot.generation != self.observed_generation;
        self.observed_generation = self.snapshot.generation;
        match (self.snapshot.checking(), self.status_job) {
            (false, None) if cycle_completed => self.user_refresh = false,
            (true, None) if self.user_refresh => {
                self.user_refresh = false;
                let id = self.jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_CHECKING_STATUS, cx));
                self.status_job = Some(id);
            }
            (false, Some(id)) => {
                self.status_job = None;
                let finished =
                    self.jobs.update(cx, |jobs, cx| jobs.finish(id, JobOutcome::Finished, cx));
                if let Err(error) = finished {
                    self.report(copy::JOB_UNTRACKED, Some(error.to_string()), cx);
                }
            }
            (true, _) | (false, None) => {}
        }
    }

    fn report_row_failures(&mut self, cx: &mut Context<Self>) {
        let failed: Vec<(::texts::Text, String, Label)> = self
            .snapshot
            .rows
            .iter()
            .flat_map(|row| {
                let restore = match row.state.unavailable_reason() {
                    Some(UnavailableReason::RestoreFailed(failure)) => {
                        Some((copy::RESTORE_REPORTED, Label::from(failure.detail.clone())))
                    }
                    Some(UnavailableReason::RestoreTimedOut) => {
                        Some((copy::RESTORE_REPORTED, Label::from(copy::RESTORE_TIMED_OUT)))
                    }
                    Some(UnavailableReason::StatusUnavailable(failure)) => {
                        Some((copy::STATUS_READ_FAILED, failure_detail(failure).into()))
                    }
                    _ => None,
                };
                let refresh = match &row.state {
                    RowState::Stale { cause: StaleCause::Failed(failure), .. } => {
                        Some((copy::STATUS_READ_FAILED, failure_detail(failure).into()))
                    }
                    _ => None,
                };
                let operations = row.state.report().and_then(|report| {
                    let failure = report.operations_failure.as_ref()?;
                    Some((copy::OPERATION_READ_FAILED, failure_detail(failure).into()))
                });
                restore.into_iter().chain(refresh).chain(operations).map(|(summary, detail)| {
                    let key = match &detail {
                        Label::Key(text) => text.english(),
                        other => other.as_str(),
                    };
                    let (key, path) = (format!("{}: {key}", row.path()), row.path().to_string());
                    let line = Label::sentence(move || format!("{path}: {detail}"));
                    (summary, key, line)
                })
            })
            .collect();
        for (summary, key, line) in &failed {
            if !self.reported_failures.contains(key) {
                push_note(&self.messages, *summary, line.clone(), cx);
            }
        }
        self.reported_failures = failed.into_iter().map(|(_, key, _)| key).collect();
    }

    pub(crate) fn rebuild_texts(&mut self, cx: &mut Context<Self>) {
        self.rebuild(cx);
        if let Some(panel) = &self.pull_requests {
            panel.update(cx, |panel, cx| panel.reload(false, cx));
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.model = Self::next_model(&self.model, &self.snapshot, &self.filter);
        cx.notify();
    }

    fn next_model(
        previous: &DashboardModel,
        snapshot: &DashboardSnapshot,
        filter: &RecentFilter,
    ) -> DashboardModel {
        let mut model = DashboardModel::from_snapshot(snapshot, filter, &Local);
        model.queue_settled |= previous.queue_settled;
        model
    }

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.filter.query = query;
        self.rebuild(cx);
    }

    fn toggle_show_all(&mut self, cx: &mut Context<Self>) {
        self.filter.show_all = !self.filter.show_all;
        self.rebuild(cx);
    }

    pub fn set_open_tabs(&mut self, open: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.filter.open != open {
            self.runtime.set_open(&open);
            self.filter.open = open;
            self.rebuild(cx);
        }
    }

    fn set_current(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.filter.current = Some(path.clone());
        self.rebuild(cx);
        cx.emit(DashboardEvent::Opened(path));
    }

    fn set_current_remote(&mut self, endpoint: PathBuf, reconnect: String, cx: &mut Context<Self>) {
        self.filter.current = Some(endpoint.clone());
        self.rebuild(cx);
        cx.emit(DashboardEvent::OpenedRemote { endpoint, reconnect });
    }

    pub fn filter(&self) -> &RecentFilter {
        &self.filter
    }

    pub(super) fn search_focused(&self, window: &Window, cx: &App) -> bool {
        self.search
            .as_ref()
            .is_some_and(|search| search.state().focus_handle(cx).is_focused(window))
    }

    pub(super) fn search(&self) -> Option<&SearchInput> {
        self.search.as_ref()
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        if let Some(search) = &self.search {
            search.focus(window, cx);
        }
    }

    pub fn refresh_path(&self, path: String) {
        self.runtime.refresh_path(path);
    }

    pub fn user_refresh(&mut self) {
        if self.model.refreshing {
            return;
        }
        self.user_refresh = true;
        self.runtime.refresh_fresh();
    }

    pub fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            open_and_report(&this, &runtime, &messages, &jobs, path, cx).await;
        })
        .detach();
    }

    pub fn pick_and_open(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(directory_options(copy::COMMON_OPEN_REPOSITORY));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            for path in picked_paths(picked, &messages, cx).await {
                open_and_report(&this, &runtime, &messages, &jobs, path, cx).await;
            }
        })
        .detach();
    }

    pub fn clone_repository(
        &mut self,
        request: RemoteCloneRequest,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let subject = request.destination().final_segment().to_owned();
        let transport = request.url().transport();
        let asked = request.clone();
        let started = self.runtime.start_clone(request, account);
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match started.await {
            Ok((outcome, mut updates)) => {
                let cancelling = runtime.clone();
                let canceller = clone_cancel(&messages, move || {
                    Some(cancelling.cancel_clone(outcome.job_id.clone()))
                });
                let id = jobs.update(cx, |jobs, cx| {
                    jobs.start_cancellable(copy::JOB_CLONING, canceller, cx)
                });
                describe(&jobs, &messages, id, subject, cx);
                let completion =
                    follow_clone(&jobs, &messages, id, true, async || updates.recv().await, cx)
                        .await;
                if let Some(CloneCompletion::Succeeded { destination, .. }) = &completion {
                    match runtime.open_repository(PathBuf::from(destination.as_str())).await {
                        Ok((_, dropped)) => {
                            report_dropped_pin(dropped, &this, &messages, cx);
                            runtime.refresh()
                        }
                        Err(error) => Notice::failure(copy::CLONE_RECORD_FAILED, &error)
                            .deliver(&messages, cx),
                    }
                }
                let accounts = Some(accounts_action(this));
                deliver_unsuccessful_clone(&messages, completion, accounts, transport, cx);
            }
            Err(error) => match LoreHostQuestion::asked_by(&error) {
                Some(server) => {
                    let request = Box::new(asked);
                    ask_to_trust(&this, DashboardEvent::NewLoreServer { server, request }, cx)
                }
                None => Notice::failure(copy::CLONE_START_FAILED, &error).deliver(&messages, cx),
            },
        })
        .detach();
    }

    pub fn clone_remote(
        &mut self,
        remote: Arc<RemoteRuntime>,
        endpoint: String,
        request: RemoteCloneRequest,
        cx: &mut Context<Self>,
    ) {
        let subject = request.destination().final_segment().to_owned();
        let transport = request.url().transport();
        let starting = remote.start_clone(&endpoint, request);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let started_job = Rc::new(RefCell::new(None::<RemoteCloneJobId>));
        let cancel_early = Rc::new(Cell::new(false));
        let canceller = clone_cancel(&messages, {
            let (remote, endpoint) = (Arc::clone(&remote), endpoint.clone());
            let (started_job, cancel_early) = (Rc::clone(&started_job), Rc::clone(&cancel_early));
            move || match started_job.borrow().clone() {
                Some(job_id) => Some(remote.cancel_clone(&endpoint, job_id)),
                None => {
                    cancel_early.set(true);
                    None
                }
            }
        });
        let id = self
            .jobs
            .update(cx, |jobs, cx| jobs.start_cancellable(copy::JOB_CLONING, canceller, cx));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match starting.await {
            Ok(SessionClone { start, mut updates }) => {
                describe(&jobs, &messages, id, subject, cx);
                *started_job.borrow_mut() = Some(start.job_id.clone());
                if cancel_early.get() {
                    report_clone_cancel(
                        remote.cancel_clone(&endpoint, start.job_id.clone()),
                        &messages,
                        cx,
                    )
                    .await;
                }
                let completion =
                    follow_clone(&jobs, &messages, id, false, async || updates.recv().await, cx)
                        .await;
                if completion.is_none() {
                    report_clone_cancel(
                        remote.cancel_clone(&endpoint, start.job_id.clone()),
                        &messages,
                        cx,
                    )
                    .await;
                }
                finish_remote_clone(
                    &this,
                    &remote,
                    &endpoint,
                    &messages,
                    &start.destination,
                    completion.as_ref(),
                    cx,
                );
                deliver_unsuccessful_clone(&messages, completion, None, transport, cx);
            }
            Err(error) if is_outcome_unknown(&error) => {
                settle_clone_job(&jobs, &messages, id, JobOutcome::Failed, None, cx);
                Notice::reopen(
                    Label::sentence(|| copy::outcome_unknown(copy::JOB_CLONING.as_str())),
                    None,
                )
                .deliver(&messages, cx);
            }
            Err(error) => {
                settle_clone_job(&jobs, &messages, id, JobOutcome::Failed, None, cx);
                Notice::failure(copy::CLONE_START_FAILED, &error).deliver(&messages, cx);
            }
        })
        .detach();
    }

    pub fn clone_from_new_server(
        &mut self,
        host: String,
        request: RemoteCloneRequest,
        cx: &mut Context<Self>,
    ) {
        let confirming = self.runtime.confirm_lore_host(host);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match confirming.await {
            Ok(()) => {
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.clone_repository(request, None, cx));
                }
            }
            Err(error) => Notice::failure(copy::LORE_SERVER_FAILED, &error).deliver(&messages, cx),
        })
        .detach();
    }

    fn open_row(&mut self, path: String, source: RowFailureSource, cx: &mut Context<Self>) {
        let opening = self.runtime.open_repository(PathBuf::from(&path));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            mark_opening(&this, true, cx);
            let outcome = track(&jobs, &messages, copy::JOB_OPENING_REPOSITORY, opening, cx).await;
            mark_opening(&this, false, cx);
            let outcome = match outcome {
                Err(Error::RepositoryForeignOwner { path: refused, owner, trust }) => {
                    let requested = PathBuf::from(&path);
                    let event = DashboardEvent::ForeignOwner { requested, refused, owner, trust };
                    return ask_to_trust(&this, event, cx);
                }
                outcome => outcome,
            };
            let opened = outcome.as_ref().ok().cloned();
            if let Some(notice) = finish_row_open(&runtime, &path, source, outcome) {
                notice.deliver(&messages, cx);
            }
            if let Some((opened, dropped)) = opened {
                report_dropped_pin(dropped, &this, &messages, cx);
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.set_current(opened, cx));
                }
            }
        })
        .detach();
    }

    fn live_remote_endpoint(&self, path: &str) -> Option<PathBuf> {
        self.snapshot.row(path).and_then(|row| row.live_endpoint()).map(PathBuf::from)
    }

    pub fn reopen_remote(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(endpoint) = self.live_remote_endpoint(&path) {
            cx.emit(DashboardEvent::ReopenFailed { path, detail: None });
            self.set_current(endpoint, cx);
            return;
        }
        if !self.reopening.insert(path.clone()) {
            return;
        }
        cx.notify();
        let reopening = self.runtime.reopen_remote(path.clone());
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_REOPENING_REMOTE, reopening, cx).await;
            let redeploy = redeploy_action(this.clone(), messages.clone(), path.clone());
            let (consent_requested, failure, reopened) = match &outcome {
                Ok(ReopenOutcome::ConsentRequired(_)) => (true, None, None),
                Ok(ReopenOutcome::Reopened { endpoint }) => (false, None, Some(endpoint.clone())),
                Ok(
                    ReopenOutcome::ArtifactMismatch(failure)
                    | ReopenOutcome::Abandoned(failure)
                    | ReopenOutcome::Failed(failure),
                ) => (false, Some(failure.detail.clone()), None),
                _ => (false, None, None),
            };
            let consent_opened = consent_requested
                && match this.upgrade() {
                    Some(view) => view.update(cx, |view, cx| view.open_consent(path.clone(), cx)),
                    None => false,
                };
            if !consent_opened && let Some(notice) = finish_reopen(&runtime, outcome, redeploy) {
                notice.deliver(&messages, cx);
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.reopening.remove(&path);
                    cx.emit(DashboardEvent::ReopenFailed { path: path.clone(), detail: failure });
                    view.report_cleanup_failures(cx);
                    if let Some(endpoint) = reopened.clone() {
                        view.set_current_remote(PathBuf::from(endpoint), path.clone(), cx);
                    }
                    cx.notify();
                });
            }
            if reopened.is_some() {
                let recorded = RecentRepositoryEntry {
                    path: path.clone(),
                    opened_at: 0,
                    availability: None,
                    remote: None,
                };
                match runtime.restore_recent(recorded).await {
                    Ok(dropped) => report_dropped_pin(dropped, &this, &messages, cx),
                    Err(error) => {
                        Notice::failure(copy::RECENT_RECORD_FAILED, &error).deliver(&messages, cx)
                    }
                }
            }
        })
        .detach();
    }

    pub fn consent(&self) -> Option<Entity<ConsentDialog>> {
        self.consent.clone()
    }

    fn open_consent(&mut self, path: String, cx: &mut Context<Self>) -> bool {
        let Some(remote) = self.remote.clone() else {
            return false;
        };
        let messages = self.messages.clone();
        let dialog = cx.new(|cx| ConsentDialog::new(remote, messages, path, cx));
        cx.subscribe(&dialog, |this, _, outcome: &ConsentOutcome, cx| {
            this.consent = None;
            if let ConsentOutcome::Approved(path) = outcome {
                this.reopen_remote(path.clone(), cx);
            }
            cx.notify();
        })
        .detach();
        self.consent = Some(dialog);
        cx.notify();
        true
    }

    fn report_cleanup_failures(&self, cx: &mut Context<Self>) {
        let Some(remote) = &self.remote else {
            return;
        };
        match remote.take_cleanup_failures() {
            Ok(failures) => {
                for failure in failures {
                    self.report(copy::CONSENT_CLEANUP_FAILED, Some(failure), cx);
                }
            }
            Err(error) => self.report(copy::RUNTIME_STOPPED, Some(error.to_string()), cx),
        }
    }

    fn toggle_pin(&mut self, path: String, cx: &mut Context<Self>) {
        let changing = self.runtime.set_pinned(path.clone(), !self.pinned.contains(&path));
        Self::spawn_pins(changing, copy::PIN_FAILED, &self.messages, cx);
    }

    fn spawn_pins(
        pending: RuntimeFuture<HashSet<String>>,
        failure: ::texts::Text,
        messages: &Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) {
        let messages = messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            settle_pins(pending, &this, failure, &messages, cx).await
        })
        .detach();
    }

    pub(super) fn relocate_row(&mut self, path: String, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(directory_options(copy::COMMON_LOCATE_REPOSITORY));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Some(chosen) = picked_paths(picked, &messages, cx).await.into_iter().next() else {
                return;
            };
            let relocating = runtime.relocate_recent(path.clone(), chosen);
            match track(&jobs, &messages, copy::JOB_RELOCATING_REPOSITORY, relocating, cx).await {
                Ok(()) => {
                    let pins = runtime.pinned();
                    settle_pins(pins, &this, copy::PINS_LOAD_FAILED, &messages, cx).await;
                }
                Err(error) => Notice::failure(copy::RELOCATE_FAILED, &error).deliver(&messages, cx),
            }
        })
        .detach();
    }

    pub fn remove_recent(&mut self, path: String, cx: &mut Context<Self>) {
        self.remove_recent_then(path, |_| {}, cx)
    }

    pub fn remove_recent_then(
        &mut self,
        path: String,
        removed: impl FnOnce(&mut AsyncApp) + 'static,
        cx: &mut Context<Self>,
    ) {
        let repin = self.pinned.contains(&path);
        let removing = self.runtime.remove_recent(path);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match removing.await {
            Ok(RemovedRecent { entry, answers_kept, places_kept }) => {
                if let Some(error) = places_kept {
                    Notice::failure(copy::PREVIEW_PLACE_KEPT, &error).deliver(&messages, cx);
                }
                if let Some(error) = answers_kept {
                    Notice::failure(copy::AI_HELP_ANSWERS_KEPT, &error).deliver(&messages, cx);
                }
                match this.upgrade() {
                    Some(view) => {
                        view.update(cx, |view, cx| {
                            view.pinned.remove(&entry.path);
                            view.model.queue.retain(|item| {
                                !matches!(&item.target, QueueTarget::Repository(path)
                                | QueueTarget::Reconnect(path)
                                | QueueTarget::Relocate(path) if *path == entry.path)
                            });
                            cx.notify();
                        });
                        removed(cx);
                        let action = undo_action(this.clone(), messages.clone(), entry, repin);
                        messages.update(cx, |messages, cx| {
                            messages.confirm_with_action(copy::REMOVED_FROM_RECENTS, action, cx)
                        });
                    }
                    None => Notice::removed_without_undo(entry).deliver(&messages, cx),
                }
            }
            Err(error) => Notice::failure(copy::REMOVE_FAILED, &error).deliver(&messages, cx),
        })
        .detach();
    }

    pub fn restore_removed(
        &mut self,
        entry: RecentRepositoryEntry,
        repin: bool,
        cx: &mut Context<Self>,
    ) {
        let path = entry.path.clone();
        let restoring = self.runtime.restore_recent(entry);
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match restoring.await {
            Err(error) => Notice::failure(copy::RESTORE_FAILED, &error).deliver(&messages, cx),
            Ok(dropped) => {
                report_dropped_pin(dropped, &this, &messages, cx);
                if repin {
                    settle_pins(
                        runtime.set_pinned(path, true),
                        &this,
                        copy::PIN_FAILED,
                        &messages,
                        cx,
                    )
                    .await;
                }
            }
        })
        .detach();
    }

    fn run_row_action(
        &mut self,
        action: RecentAction,
        path: String,
        source: RowFailureSource,
        cx: &mut Context<Self>,
    ) {
        match action {
            RecentAction::Open => match self.live_remote_endpoint(&path) {
                Some(endpoint) => self.set_current(endpoint, cx),
                None => self.open_row(path, source, cx),
            },
            RecentAction::Resume | RecentAction::Regrant => self.open_row(path, source, cx),
            RecentAction::Relocate => self.relocate_row(path, cx),
            RecentAction::ReopenRemote => self.reopen_remote(path, cx),
            RecentAction::Remove => self.remove_recent(path, cx),
        }
    }

    fn run_queue_target(&mut self, target: QueueTarget, cx: &mut Context<Self>) {
        match target {
            QueueTarget::Repository(path) => self.open_row(path, RowFailureSource::Attention, cx),
            QueueTarget::Reconnect(path) => self.reopen_remote(path, cx),
            QueueTarget::Relocate(path) => self.relocate_row(path, cx),
            QueueTarget::Inbox => cx.emit(DashboardEvent::ShowPullRequests),
            QueueTarget::PullRequest(target) => cx.emit(DashboardEvent::ShowReview(target)),
            QueueTarget::Programme(id) => cx.emit(DashboardEvent::ShowProgramme(id)),
            QueueTarget::Agents(run) => cx.emit(DashboardEvent::ShowAgents(run)),
        }
    }

    pub fn set_agent_runs(&mut self, runs: SourceState<Vec<RunRow>>, cx: &mut Context<Self>) {
        if self.agent_runs != runs {
            self.agent_runs = runs;
            cx.notify();
        }
    }

    pub fn open_recent(&mut self, path: String, cx: &mut Context<Self>) {
        let current = self.filter.current.clone();
        self.run_primary_action(path, current, RowFailureSource::Open, cx)
    }

    fn run_primary_action(
        &mut self,
        path: String,
        current: Option<PathBuf>,
        source: RowFailureSource,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.snapshot.row(&path) else {
            self.report(copy::ATTENTION_ROW_MISSING, Some(path), cx);
            return;
        };
        let action = recent_actions(row, current.as_deref()).primary;
        self.run_row_action(action, path, source, cx)
    }
}

struct Notice {
    summary: Label,
    detail: Option<Label>,
    next_step: bool,
    note: Option<Label>,
    action: Option<ToastAction>,
}

impl Notice {
    fn failure(summary: ::texts::Text, error: &Error) -> Self {
        let summary = match error {
            Error::Ipc { .. } => copy::RUNTIME_STOPPED,
            _ => summary,
        };
        let detail = Some(crate::messages::live_detail(error));
        let note = Some(crate::messages::live_note(error));
        Self { summary: summary.into(), detail, next_step: false, note, action: None }
    }

    fn removed_without_undo(entry: RecentRepositoryEntry) -> Self {
        Self::reopen(copy::REMOVED_WITHOUT_UNDO, Some(entry.path))
    }

    fn reopen(summary: impl Into<Label>, detail: Option<String>) -> Self {
        let detail = detail.map(Label::from);
        Self { summary: summary.into(), detail, next_step: false, note: None, action: None }
    }

    fn with_action(self, action: ToastAction) -> Self {
        Self { action: Some(action), ..self }
    }

    fn deliver(self, messages: &Entity<MessageCentre>, cx: &mut AsyncApp) {
        if let Some(step) = self.detail.clone().filter(|_| self.next_step) {
            return messages.update(cx, |messages, cx| {
                messages.push_next_step(self.summary, step, self.action, cx)
            });
        }
        if let (Some(note), Some(detail)) = (self.note.clone(), self.detail.clone()) {
            return messages.update(cx, |messages, cx| {
                messages.push_noted(self.summary, note, detail, self.action, cx)
            });
        }
        match self.action {
            Some(action) => push_severity(
                messages,
                MessageSeverity::Error,
                self.summary,
                self.detail.map(|detail| detail.to_string()),
                Some(action),
                cx,
            ),
            None => {
                let detail = self.detail.map(|detail| detail.to_string());
                deliver_from_task(messages, self.summary, detail, cx)
            }
        }
    }
}

fn report_dropped_pin(
    dropped: Option<String>,
    view: &WeakEntity<DashboardView>,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) {
    if let (Some(path), Some(view)) = (&dropped, view.upgrade()) {
        view.update(cx, |view, cx| {
            view.pinned.remove(path);
            cx.notify();
        });
    }
    toast_dropped_pin(dropped, messages, cx);
}

async fn settle_pins(
    pending: RuntimeFuture<HashSet<String>>,
    view: &WeakEntity<DashboardView>,
    failure: ::texts::Text,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) {
    match pending.await {
        Ok(pinned) => {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| {
                    view.pinned = pinned;
                    cx.notify();
                });
            }
        }
        Err(error) => Notice::failure(failure, &error).deliver(messages, cx),
    }
}

fn redeploy_action(
    view: WeakEntity<DashboardView>,
    messages: Entity<MessageCentre>,
    path: String,
) -> ToastAction {
    ToastAction::new(copy::REDEPLOY_DAEMON, move |_, cx| {
        let path = path.clone();
        if !matches!(view.update(cx, |view, cx| view.open_consent(path, cx)), Ok(true)) {
            push_note(&messages, copy::REOPEN_FAILED, None, cx);
        }
    })
}

fn accounts_action(view: WeakEntity<DashboardView>) -> ToastAction {
    ToastAction::new(copy::SPACE_OPEN_ACCOUNTS, move |_, cx| {
        if let Some(view) = view.upgrade() {
            view.update(cx, |_, cx| cx.emit(DashboardEvent::ConnectAccount));
        }
    })
}

fn undo_action(
    view: WeakEntity<DashboardView>,
    messages: Entity<MessageCentre>,
    removed: RecentRepositoryEntry,
    repin: bool,
) -> ToastAction {
    ToastAction::new(copy::COMMON_UNDO, move |_, cx| {
        let entry = removed.clone();
        if view.update(cx, |view, cx| view.restore_removed(entry, repin, cx)).is_err() {
            let messages = messages.clone();
            cx.defer(move |cx| push_note(&messages, copy::RESTORE_FAILED, None, cx));
        }
    })
}

fn clone_cancel(
    messages: &Entity<MessageCentre>,
    cancel: impl Fn() -> Option<RuntimeFuture<CloneCancelOutcome>> + 'static,
) -> JobCanceller {
    let messages = messages.clone();
    Rc::new(move |_, cx: &mut App| {
        let Some(cancelling) = cancel() else {
            return;
        };
        let messages = messages.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            report_clone_cancel(cancelling, &messages, cx).await;
        })
        .detach();
    })
}

fn settle_clone_job(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    outcome: JobOutcome,
    openable: Option<PathBuf>,
    cx: &mut AsyncApp,
) {
    if let Err(error) = jobs.update(cx, |jobs, cx| jobs.finish_openable(id, outcome, openable, cx))
    {
        deliver_from_task(messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
    }
}

async fn report_clone_cancel(
    cancelling: RuntimeFuture<CloneCancelOutcome>,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) {
    let refused = match cancelling.await {
        Ok(outcome) if outcome.accepted => return,
        Ok(_) => copy::CLONE_CANCEL_TOO_LATE.to_owned(),
        Err(error) => error.to_string(),
    };
    deliver_from_task(messages, copy::CLONE_CANCEL_FAILED, Some(refused), cx);
}

async fn follow_clone(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    openable: bool,
    mut next_update: impl AsyncFnMut() -> Option<CloneJobUpdate>,
    cx: &mut AsyncApp,
) -> Option<CloneCompletion> {
    let completion = loop {
        match next_update().await {
            Some(CloneJobUpdate::Progress(progress)) => {
                let reported = jobs.update(cx, |jobs, cx| {
                    jobs.report(id, progress.completed_units, progress.total_units, cx)
                });
                if let Err(error) = reported {
                    deliver_from_task(messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
                }
            }
            Some(CloneJobUpdate::Finished(completion)) => break Some(completion),
            None => break None,
        }
    };
    let outcome = match &completion {
        Some(CloneCompletion::Succeeded { checkout_failure: None, .. }) => JobOutcome::Finished,
        Some(CloneCompletion::Cancelled) => JobOutcome::Cancelled,
        Some(CloneCompletion::Succeeded { .. } | CloneCompletion::Failed { .. }) | None => {
            JobOutcome::Failed
        }
    };
    let destination = match &completion {
        Some(CloneCompletion::Succeeded { destination, .. }) if openable => {
            Some(PathBuf::from(destination.as_str()))
        }
        _ => None,
    };
    settle_clone_job(jobs, messages, id, outcome, destination, cx);
    completion
}

fn finish_remote_clone(
    view: &WeakEntity<DashboardView>,
    remote: &RemoteRuntime,
    endpoint: &str,
    messages: &Entity<MessageCentre>,
    requested: &CloneDestination,
    completion: Option<&CloneCompletion>,
    cx: &mut AsyncApp,
) {
    if let Some(CloneCompletion::Succeeded { destination, .. }) = completion {
        match cloned_repository_uri(remote, endpoint, requested, destination) {
            Ok(uri) => {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |view, cx| view.reopen_remote(uri, cx));
                }
            }
            Err(error) => Notice::failure(copy::OPEN_FAILED, &error).deliver(messages, cx),
        }
    }
}

fn cloned_repository_uri(
    remote: &RemoteRuntime,
    endpoint: &str,
    requested: &CloneDestination,
    reported: &CloneDestination,
) -> Result<String> {
    if requested != reported {
        return Err(Error::RemoteTransport { reason: copy::CLONE_DESTINATION_MISMATCH.as_str() });
    }
    let location = remote.location(endpoint)?;
    cloned_remote_uri(&location.host, location.port, location.user.as_deref(), requested)
}

fn deliver_unsuccessful_clone(
    messages: &Entity<MessageCentre>,
    completion: Option<CloneCompletion>,
    accounts: Option<ToastAction>,
    transport: CloneTransport,
    cx: &mut AsyncApp,
) {
    match completion {
        Some(
            CloneCompletion::Succeeded { checkout_failure: None, .. } | CloneCompletion::Cancelled,
        ) => {}
        Some(CloneCompletion::Succeeded { checkout_failure: Some(failure), .. }) => {
            let detail = failure.detail.map(|text| text.as_str().to_owned());
            Notice::reopen(copy::CLONE_CHECKOUT_FAILED, detail).deliver(messages, cx);
        }
        Some(CloneCompletion::Failed { failure, detail }) => {
            let detail = detail.map(|text| text.as_str().to_owned());
            let next_step = failure == CloneFailure::HostKeyUntrusted
                || (failure == CloneFailure::AuthenticationRejected
                    && transport == CloneTransport::Ssh);
            let summary =
                Label::sentence(move || copy::clone_failure(failure, transport).to_owned());
            let notice = Notice { next_step, ..Notice::reopen(summary, detail) };
            match accounts {
                Some(accounts) if clone_offers_accounts(failure, transport) => {
                    notice.with_action(accounts).deliver(messages, cx)
                }
                _ => notice.deliver(messages, cx),
            }
        }
        None => Notice::reopen(copy::CLONE_PROGRESS_LOST, None).deliver(messages, cx),
    }
}

fn mark_opening(view: &WeakEntity<DashboardView>, started: bool, cx: &mut AsyncApp) {
    if let Some(view) = view.upgrade() {
        view.update(cx, |view, cx| view.adjust_opening(started, cx));
    }
}

fn ask_to_trust(view: &WeakEntity<DashboardView>, event: DashboardEvent, cx: &mut AsyncApp) {
    if let Some(view) = view.upgrade() {
        view.update(cx, |_, cx| cx.emit(event));
    }
}

async fn open_and_report(
    view: &WeakEntity<DashboardView>,
    runtime: &DashboardRuntime,
    messages: &Entity<MessageCentre>,
    jobs: &Entity<BackgroundJobs>,
    path: PathBuf,
    cx: &mut AsyncApp,
) {
    let opening = runtime.open_repository(path.clone());
    mark_opening(view, true, cx);
    let outcome = track(jobs, messages, copy::JOB_OPENING_REPOSITORY, opening, cx).await;
    mark_opening(view, false, cx);
    match outcome {
        Ok((opened, dropped)) => {
            report_dropped_pin(dropped, view, messages, cx);
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.set_current(opened, cx));
            }
        }
        Err(Error::RepositoryForeignOwner { path: refused, owner, trust }) => {
            let event = DashboardEvent::ForeignOwner { requested: path, refused, owner, trust };
            ask_to_trust(view, event, cx);
        }
        Err(error) => Notice::failure(copy::OPEN_FAILED, &error).deliver(messages, cx),
    }
}

fn finish_row_open(
    runtime: &DashboardRuntime,
    path: &str,
    source: RowFailureSource,
    outcome: Result<OpenedRepository>,
) -> Option<Notice> {
    match outcome {
        Ok(_) => {
            runtime.clear_row_failure(path);
            None
        }
        Err(error) => {
            runtime.report_row_failure(path, source, &error);
            let summary = match source {
                RowFailureSource::Open => copy::OPEN_FAILED,
                RowFailureSource::Attention => copy::ATTENTION_OPEN_FAILED,
            };
            Some(Notice::failure(summary, &error))
        }
    }
}

fn finish_reopen(
    runtime: &DashboardRuntime,
    outcome: Result<ReopenOutcome>,
    redeploy: ToastAction,
) -> Option<Notice> {
    match outcome {
        Ok(ReopenOutcome::Reopened { .. }) => {
            runtime.refresh();
            None
        }
        Ok(ReopenOutcome::AlreadyReopening) => Some(Notice::reopen(copy::REOPEN_ALREADY, None)),
        Ok(ReopenOutcome::ConsentRequired(_)) => Some(Notice::reopen(copy::REOPEN_CONSENT, None)),
        Ok(ReopenOutcome::ArtifactMismatch(failure)) => Some(
            Notice::reopen(copy::REOPEN_ARTIFACT_MISMATCH, Some(failure.detail))
                .with_action(redeploy),
        ),
        Ok(ReopenOutcome::Abandoned(failure)) => {
            Some(Notice::reopen(copy::REOPEN_ABANDONED, Some(failure.detail)))
        }
        Ok(ReopenOutcome::Failed(failure)) => {
            Some(Notice::reopen(copy::REOPEN_FAILED, Some(failure.detail)))
        }
        Err(error) => Some(Notice::failure(copy::RUNTIME_STOPPED, &error)),
    }
}

pub enum DashboardEvent {
    Opened(PathBuf),
    ForeignOwner { requested: PathBuf, refused: PathBuf, owner: String, trust: Option<PathBuf> },
    OpenedRemote { endpoint: PathBuf, reconnect: String },
    NewLoreServer { server: LoreHostQuestion, request: Box<RemoteCloneRequest> },
    OpenClone,
    ConnectAccount,
    ShowPullRequests,
    ShowProgramme(String),
    ShowReview(Box<ReviewTarget>),
    ShowAgents(AgentRunId),
    ReopenFailed { path: String, detail: Option<String> },
}

impl EventEmitter<DashboardEvent> for DashboardView {}

impl Render for DashboardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.observe_activation(window, cx);
        self.consent_focus.follow(self.consent.is_some(), window, cx);
        if self.search.is_none() {
            self.search = Some(SearchInput::new(
                copy::SEARCH_PLACEHOLDER,
                window,
                cx,
                |view, query, _, cx| view.set_query(query, cx),
            ));
        }
        if let Some(search) = &self.search {
            search.relabel(window, cx);
            search.sync(&self.filter.query, window, cx);
        }
        if self.model.rows_loaded {
            self.probe.rows_rendered();
        }
        if !self.queue_focus_taken {
            self.queue_focus_taken = true;
            window.focus(&self.queue_focus, cx);
        }
        let queue_focused = self.queue_focus.is_focused(window);
        div()
            .track_focus(&self.queue_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.queue_key(event, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if !window.default_prevented() && !this.search_focused(window, cx) {
                        window.focus(&this.queue_focus, cx)
                    }
                }),
            )
            .flex()
            .flex_col()
            .gap(px(theme::SPACE_16_PX))
            .p(px(theme::SPACE_16_PX))
            .size_full()
            .overflow_hidden()
            .child(self.render_header(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(theme::GRID_GAP_PX))
                    .child(
                        gpui_base::v_flex()
                            .debug_selector(|| DASHBOARD_QUEUE_COLUMN_SELECTOR.to_owned())
                            .min_h_0()
                            .flex_grow_1()
                            .flex_basis(px(theme::QUEUE_COLUMN_BASIS_PX))
                            .min_w(px(theme::PANE_CENTRE_MIN_PX))
                            .child(self.render_queue(queue_focused, cx)),
                    )
                    .child(
                        gpui_base::v_flex()
                            .debug_selector(|| DASHBOARD_ASIDE_COLUMN_SELECTOR.to_owned())
                            .min_h_0()
                            .flex_grow_1()
                            .flex_basis(px(theme::PANE_CENTRE_MIN_PX))
                            .gap(px(theme::GRID_GAP_PX))
                            .min_w(px(theme::PANE_CENTRE_MIN_PX))
                            .child(self.render_recents(cx))
                            .child(self.render_activity(cx)),
                    ),
            )
    }
}

fn failure_detail(failure: &DashboardFailure) -> String {
    format!("{}: {}", failure.code, failure.detail)
}
