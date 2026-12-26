use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitvane_core::app_instance::Knock;
use gitvane_core::check_watch::{HeadCache, HeadKey, HeadState, HeadWatches};
use gitvane_core::notifications::{
    AgentRunWatch, FrontView, NightBuildTally, NotificationEvent, NotificationQueue,
    NotificationTarget, NotifierLock, PullRequestWatch,
};
use gitvane_core::pull_request_inbox::{
    MIN_PR_INBOX_POLL_SECONDS, PR_INBOX_FALLBACK_SWEEP_SECONDS,
};
use gitvane_core::run_host::RunOwner;
use gpui::prelude::*;
use gpui::{App, AsyncApp, Context, Entity, WeakEntity, Window};
use shared_errors::{Error, Result};
use shared_types::endpoint::is_remote_endpoint;
use shared_types::notifications::{CheckNotices, NotificationSettings, minute_of_day};
use tokio::sync::mpsc::Receiver;
use workspace_runtime::operational_settings::app_settings;

use super::AppShell;
use crate::agent_run_backend::AgentRunBackend;
use crate::copy;
use crate::messages::{MessageSeverity, failure_detail};
use crate::model::ShellPage;
use crate::pull_requests::PullRequestRuntime;
use crate::quit::QuitGate;
use crate::system_notifications;
use crate::theme;
use crate::views::PushedRef;

const CLOCK_FORMAT: &str = "%H:%M";
const DATE_FORMAT: &str = "%Y-%m-%d";
const SWEEP_INTERVAL: Duration =
    Duration::from_secs(PR_INBOX_FALLBACK_SWEEP_SECONDS.unsigned_abs());
const HEAD_INTERVAL: Duration = Duration::from_secs(MIN_PR_INBOX_POLL_SECONDS as u64);

#[derive(Default)]
struct Cadence {
    last: Option<Instant>,
}

impl Cadence {
    fn due(&mut self, every: Duration) -> bool {
        let now = Instant::now();
        let due = self.last.is_none_or(|last| now.duration_since(last) >= every);
        if due {
            self.last = Some(now);
        }
        due
    }
}

#[derive(Default)]
pub(super) struct NoticeState {
    queue: NotificationQueue,
    pull_requests: PullRequestWatch,
    agent_runs: AgentRunWatch,
    heads: HeadWatches,
    sweeps: Cadence,
    pull_request_scans: Cadence,
    run_scans: Cadence,
    head_reads: Cadence,
    reading_heads: bool,
    owners: HashMap<PathBuf, Arc<RunOwner>>,
    night_builds: Option<Entity<NightBuildTally>>,
    lock: Option<NotifierLock>,
    reported: HashSet<String>,
    window_in_front: bool,
    following: bool,
}

impl NoticeState {
    pub(super) fn set_window_in_front(&mut self, in_front: bool) {
        self.window_in_front = in_front;
    }

    pub(super) fn host_running(&self, repository: &str) -> bool {
        self.agent_runs.host_running(repository)
    }

    fn forget_sources(&mut self, settings: &NotificationSettings, cx: &mut App) {
        if !settings.any_enabled() {
            self.queue = NotificationQueue::default();
        }
        if !settings.watches_pull_requests() {
            self.pull_requests = PullRequestWatch::default();
        }
        if settings.checks == CheckNotices::Off {
            self.heads = HeadWatches::default();
        }
        if !settings.watches_agent_runs() {
            self.agent_runs = AgentRunWatch::default();
            self.owners.clear();
        }
        if let Some(night_builds) = &self.night_builds
            && !settings.night_build
        {
            night_builds.update(cx, |tally, _| *tally = NightBuildTally::default());
        }
    }
}

impl AppShell {
    pub fn with_notifications(
        mut self,
        night_builds: Entity<NightBuildTally>,
        profile_directory: &Path,
    ) -> Self {
        self.notices.night_builds = Some(night_builds);
        self.notices.lock = Some(NotifierLock::new(profile_directory));
        self
    }

    pub fn follow_second_starts(
        &mut self,
        heard: Result<Receiver<Knock>>,
        quitting: Rc<QuitGate>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let mut heard = match heard {
            Ok(heard) => heard,
            Err(error) => return self.report(copy::SECOND_START_UNHEARD, error, cx),
        };
        let handle = window.window_handle();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            while let Some(knock) = heard.recv().await {
                if !quitting.idle() {
                    continue;
                }
                let raised = handle.update(cx, |_, window, cx| {
                    cx.activate(true);
                    window.activate_window();
                    knock.answer();
                });
                if let Err(error) = raised {
                    tracing::warn!(%error, "a second start reached no window");
                }
            }
        })
        .detach();
    }

    pub(super) fn follow_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.notices.following, true) {
            return;
        }
        self.notices.set_window_in_front(window.is_window_active());
        let handle = window.window_handle();
        let shell = cx.weak_entity();
        cx.on_system_notification_response(move |response, cx| {
            cx.activate(true);
            let raised = handle.update(cx, |_, window, _| window.activate_window());
            let opened = shell.update(cx, |shell, cx| shell.open_notified(&response.tag, cx));
            if let Err(error) = raised.and(opened) {
                tracing::warn!(%error, "a notification click reached no window");
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(theme::NOTIFICATION_TICK).await;
                let Some(shell) = this.upgrade() else {
                    return;
                };
                notification_tick(shell, cx).await;
            }
        })
        .detach();
    }

    fn pull_request_runtime(&self, cx: &App) -> Option<Arc<PullRequestRuntime>> {
        let panel = self.dashboard.read(cx).pull_request_panel()?;
        Some(panel.read(cx).notification_runtime())
    }

    pub(super) fn follow_push(&mut self, pushed: PushedRef, cx: &mut Context<Self>) {
        let Some(runtime) = self.pull_request_runtime(cx) else {
            return;
        };
        let resolving = runtime.pushed_head(
            pushed.common_directory,
            pushed.remote_name,
            pushed.head_oid,
            pushed.branch,
        );
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let resolved = resolving.await;
            let Some(shell) = this.upgrade() else {
                return;
            };
            shell.update(cx, |shell, cx| match resolved {
                Ok(Some(head)) => {
                    shell.notices.heads.push(head, jiff::Timestamp::now().as_second());
                }
                Ok(None) => {}
                Err(error) => shell.report_notification_source(&error, cx),
            });
        })
        .detach();
    }

    fn report_notification_source(&mut self, error: &Error, cx: &mut Context<Self>) {
        let detail = failure_detail(error);
        if self.notices.reported.insert(detail.clone()) {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::NOTIFICATION_SOURCE_FAILED, Some(detail), cx)
            });
        }
    }

    fn front_view(&self, cx: &App) -> FrontView {
        let mut front = FrontView::default();
        if !self.notices.window_in_front {
            return front;
        }
        match self.navigation.page() {
            ShellPage::Agents => {
                front.run = self.agents.as_ref().and_then(|agents| agents.read(cx).shown_run());
            }
            ShellPage::PullRequests => {
                if let Some(panel) = self.dashboard.read(cx).pull_request_panel() {
                    let panel = panel.read(cx);
                    front.review = panel.shown_review();
                    front.programme = panel.shown_programme();
                    front.programmes = panel.shows_programmes();
                }
            }
            ShellPage::Workspace => {
                if let Some(tab) = self.tabs.active() {
                    front.review = tab.review_key();
                    front.repository = tab
                        .view()
                        .and_then(|view| view.read(cx).common_directory())
                        .and_then(Path::to_str)
                        .map(str::to_owned);
                }
            }
            ShellPage::Dashboard | ShellPage::Settings => {}
        }
        front
    }

    fn admit_notifications(
        &mut self,
        events: Vec<NotificationEvent>,
        settings: &NotificationSettings,
        cx: &mut Context<Self>,
    ) {
        let front = self.front_view(cx);
        let listed = self.notices.queue.admit(events, settings, &front);
        self.messages.update(cx, |messages, cx| {
            for event in &listed {
                let line = copy::notification_line(event, settings.titles);
                messages.push_severity(MessageSeverity::Info, line, None, None, cx);
            }
        });
    }

    fn holds_notifier_lock(&mut self, cx: &mut Context<Self>) -> bool {
        match self.notices.lock.as_mut().map(NotifierLock::hold) {
            Some(Ok(held)) => held,
            Some(Err(error)) => {
                self.report_notification_source(&error, cx);
                false
            }
            None => false,
        }
    }

    fn release_notifications(
        &mut self,
        settings: &NotificationSettings,
        holds_lock: bool,
        cx: &mut Context<Self>,
    ) -> Result<Vec<NotificationEvent>> {
        let now = jiff::Zoned::now();
        let minute = minute_of_day(&now.strftime(CLOCK_FORMAT).to_string())?;
        if settings.night_build
            && let Some(night_builds) = self.notices.night_builds.clone()
        {
            let at = minute_of_day(&settings.night_summary_at)?;
            let date = now.strftime(DATE_FORMAT).to_string();
            let summary = night_builds.update(cx, |tally, _| tally.take_due(&date, minute, at));
            self.admit_notifications(summary.into_iter().collect(), settings, cx);
        }
        let front = self.front_view(cx);
        let mut events = self
            .notices
            .queue
            .release(settings, minute, &front)?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        events.retain(|event| holds_lock || event.known_only_here());
        Ok(events)
    }

    fn open_local_tabs(&self) -> Vec<PathBuf> {
        self.tabs
            .tabs()
            .iter()
            .filter(|tab| tab.view().is_some())
            .filter_map(|tab| tab.path())
            .filter(|path| !path.to_str().is_some_and(is_remote_endpoint))
            .map(Path::to_path_buf)
            .collect()
    }

    fn open_notified(&mut self, tag: &str, cx: &mut Context<Self>) {
        let target = match NotificationTarget::from_tag(tag) {
            Ok(target) => target,
            Err(error) => return self.report(copy::NOTIFICATION_OPEN_FAILED, error, cx),
        };
        match target {
            NotificationTarget::PullRequest { identity } => {
                self.update_pull_requests(cx, |panel, cx| panel.open_notified_review(identity, cx));
            }
            NotificationTarget::AgentRun { repository, run_id } => {
                let repository = PathBuf::from(repository);
                if self.tabs.index_of_path(&repository).is_some() {
                    self.open_agent_run(&repository, run_id, None, cx);
                } else {
                    let opened = repository.clone();
                    self.open_checked_repository(repository, cx, move |shell, cx| {
                        shell.open_agent_run(&opened, run_id, None, cx)
                    });
                }
            }
            NotificationTarget::Programme { multiplan_id } => {
                self.update_pull_requests(cx, |panel, cx| panel.open_programme(&multiplan_id, cx));
            }
            NotificationTarget::Programmes => {
                self.update_pull_requests(cx, |panel, cx| panel.open_multiplan(cx));
            }
            NotificationTarget::Repository { repository } => {
                let common = PathBuf::from(repository);
                self.resolve_repository_tab(
                    common.clone(),
                    copy::NOTIFICATION_OPEN_FAILED,
                    move |shell, tab, cx| match tab {
                        Some(tab) => shell.open_checked_repository(tab, cx, |_, _| {}),
                        None => shell.open_checked_repository(common, cx, |_, _| {}),
                    },
                    cx,
                );
            }
            NotificationTarget::Messages => {
                self.select_page(ShellPage::Workspace, cx);
                self.messages.update(cx, |messages, cx| messages.request_open(cx));
            }
        }
    }
}

async fn notification_tick(shell: Entity<AppShell>, cx: &mut AsyncApp) {
    let store = shell.read_with(cx, |shell, _| shell.store.clone());
    let Some(store) = store else {
        return;
    };
    let settings = match cx.background_spawn(async move { app_settings(&store) }).await {
        Ok(settings) => settings.notifications,
        Err(error) => {
            return shell.update(cx, |shell, cx| shell.report_notification_source(&error, cx));
        }
    };
    shell.update(cx, |shell, cx| shell.notices.forget_sources(&settings, cx));
    if !settings.any_enabled() {
        return;
    }
    let holds_lock = shell.update(cx, |shell, cx| shell.holds_notifier_lock(cx));
    if settings.watches_pull_requests() {
        watch_pull_requests(&shell, &settings, holds_lock, cx).await;
    }
    if settings.watches_agent_runs()
        && shell
            .update(cx, |shell, _| shell.notices.run_scans.due(theme::NOTIFICATION_RUN_INTERVAL))
    {
        scan_agent_runs(&shell, &settings, cx).await;
    }
    let released = shell.update(cx, |shell, cx| {
        match shell.release_notifications(&settings, holds_lock, cx) {
            Ok(events) => events,
            Err(error) => {
                shell.report_notification_source(&error, cx);
                Vec::new()
            }
        }
    });
    if !released.is_empty() {
        deliver(&shell, released, settings.titles, cx);
    }
}

fn deliver(
    shell: &Entity<AppShell>,
    events: Vec<NotificationEvent>,
    titles: bool,
    cx: &mut AsyncApp,
) {
    let shell = shell.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let available = cx.update(|cx| system_notifications::check(cx)).await;
        let sequence = jiff::Timestamp::now().as_millisecond();
        let composed = available
            .map_err(|reason| Error::Notification { reason })
            .and_then(|()| system_notifications::compose(&events, titles, sequence));
        match composed {
            Ok(notification) => cx.update(|cx| cx.show_system_notification(notification)),
            Err(error) => {
                shell.update(cx, |shell, cx| shell.report_notification_source(&error, cx));
            }
        }
    })
    .detach();
}

async fn watch_pull_requests(
    shell: &Entity<AppShell>,
    settings: &NotificationSettings,
    holds_lock: bool,
    cx: &mut AsyncApp,
) {
    let runtime = shell.read_with(cx, |shell, cx| shell.pull_request_runtime(cx));
    let Some(runtime) = runtime else {
        return;
    };
    let checks = settings.checks != CheckNotices::Off;
    if shell.update(cx, |shell, _| {
        shell.notices.pull_request_scans.due(theme::NOTIFICATION_PULL_INTERVAL)
    }) {
        let loaded = runtime.notification_scan().await;
        shell.update(cx, |shell, cx| match loaded {
            Ok(scan) => {
                if checks {
                    shell.notices.heads.follow_pull_requests(scan.clone());
                }
                let events = shell.notices.pull_requests.observe(scan);
                shell.admit_notifications(events, settings, cx);
            }
            Err(error) => shell.report_notification_source(&error, cx),
        });
    }
    if !checks {
        return;
    }
    let round = shell.update(cx, |shell, _| {
        let notices = &mut shell.notices;
        if notices.reading_heads {
            return None;
        }
        let sweep = holds_lock && notices.sweeps.due(SWEEP_INTERVAL);
        let pushed = notices.head_reads.due(HEAD_INTERVAL);
        notices.reading_heads = sweep || pushed;
        notices.reading_heads.then_some((sweep, pushed))
    });
    if let Some((sweep, pushed)) = round {
        let (shell, settings) = (shell.clone(), settings.clone());
        cx.spawn(async move |cx: &mut AsyncApp| {
            if sweep {
                sweep_checks(&shell, &runtime, &settings, cx).await;
            }
            if pushed {
                let now = jiff::Timestamp::now().as_second();
                let due = shell.update(cx, |shell, _| shell.notices.heads.due_pushed(now));
                read_heads(&shell, &runtime, due, HeadWatches::settle_pushed, &settings, cx).await;
            }
            shell.update(cx, |shell, _| shell.notices.reading_heads = false);
        })
        .detach();
    }
}

async fn sweep_checks(
    shell: &Entity<AppShell>,
    runtime: &PullRequestRuntime,
    settings: &NotificationSettings,
    cx: &mut AsyncApp,
) {
    if let Err(error) = runtime.revalidate_pull_requests().await {
        shell.update(cx, |shell, cx| shell.report_notification_source(&error, cx));
    }
    let now = jiff::Timestamp::now().as_second();
    let due = shell.read_with(cx, |shell, _| shell.notices.heads.due_pull_requests(now));
    read_heads(shell, runtime, due, HeadWatches::settle_pull_request, settings, cx).await;
}

type Settle = fn(&mut HeadWatches, &HeadKey, HeadCache, HeadState) -> Option<NotificationEvent>;

async fn read_heads(
    shell: &Entity<AppShell>,
    runtime: &PullRequestRuntime,
    due: Vec<(HeadKey, HeadCache)>,
    settle: Settle,
    settings: &NotificationSettings,
    cx: &mut AsyncApp,
) {
    for (key, cache) in due {
        let now = jiff::Timestamp::now().as_second();
        if shell.read_with(cx, |shell, _| shell.notices.heads.is_limited(&key, now)) {
            continue;
        }
        let read = runtime.head_checks(key.clone(), cache).await;
        shell.update(cx, |shell, cx| match read {
            Ok((cache, state)) => {
                let event = settle(&mut shell.notices.heads, &key, cache, state);
                shell.admit_notifications(event.into_iter().collect(), settings, cx);
            }
            Err(error) => {
                let now = jiff::Timestamp::now().as_second();
                shell.notices.heads.fail(&key, &error, now);
                shell.report_notification_source(&error, cx);
            }
        });
    }
}

async fn scan_agent_runs(
    shell: &Entity<AppShell>,
    settings: &NotificationSettings,
    cx: &mut AsyncApp,
) {
    let (backend, since, tabs) = shell.read_with(cx, |shell, _| {
        let backend = shell.backend.as_ref().map(|backend| backend.agent_run_backend());
        (backend, shell.notices.agent_runs.ended_since_ms(), shell.open_local_tabs())
    });
    let Some(backend) = backend else {
        return;
    };
    let scanned_at_ms = jiff::Timestamp::now().as_millisecond();
    let runs = backend.watched_runs(since).await;
    shell.update(cx, |shell, cx| match runs {
        Ok(runs) => {
            let events = shell.notices.agent_runs.observe_runs(runs, scanned_at_ms);
            shell.admit_notifications(events, settings, cx);
        }
        Err(error) => shell.report_notification_source(&error, cx),
    });
    if settings.agent_waiting {
        scan_waiting_calls(shell, &backend, tabs, settings, cx).await;
    }
}

async fn scan_waiting_calls(
    shell: &Entity<AppShell>,
    backend: &AgentRunBackend,
    tabs: Vec<PathBuf>,
    settings: &NotificationSettings,
    cx: &mut AsyncApp,
) {
    let mut here = match backend.local_waiting_calls().await {
        Ok(calls) => calls,
        Err(error) => {
            return shell.update(cx, |shell, cx| shell.report_notification_source(&error, cx));
        }
    };
    let mut elsewhere = Vec::new();
    for repository in tabs {
        let owner = shell.read_with(cx, |shell, _| shell.notices.owners.get(&repository).cloned());
        match backend.waiting_tool_calls(repository.clone(), owner).await {
            Ok((owner, waiting)) => {
                for held in waiting {
                    if held.hosted_here() {
                        here.push(held.call);
                    } else {
                        elsewhere.push(held.call);
                    }
                }
                shell.update(cx, |shell, _| shell.notices.owners.insert(repository, owner));
            }
            Err(error) => {
                shell.update(cx, |shell, cx| shell.report_notification_source(&error, cx));
            }
        }
    }
    shell.update(cx, |shell, cx| {
        let events = shell.notices.agent_runs.observe_calls(&here, &elsewhere);
        shell.admit_notifications(events, settings, cx);
    });
}
