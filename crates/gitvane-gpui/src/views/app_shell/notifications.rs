use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvane_core::notifications::{
    AgentRunWatch, NightBuildTally, NotificationEvent, NotificationQueue, NotificationTarget,
    PullRequestWatch,
};
use gitvane_core::run_host::RunOwner;
use gpui::prelude::*;
use gpui::{AsyncApp, Context, Entity, WeakEntity, Window};
use shared_errors::{Error, Result};
use shared_types::endpoint::is_remote_endpoint;
use shared_types::notifications::{NotificationSettings, minute_of_day};
use workspace_runtime::operational_settings::app_settings;

use super::AppShell;
use crate::agent_run_backend::AgentRunBackend;
use crate::copy;
use crate::messages::{MessageSeverity, failure_detail};
use crate::model::ShellPage;
use crate::system_notifications;
use crate::theme;

const CLOCK_FORMAT: &str = "%H:%M";

#[derive(Default)]
pub(super) struct NoticeState {
    queue: NotificationQueue,
    pull_requests: PullRequestWatch,
    agent_runs: AgentRunWatch,
    owners: HashMap<PathBuf, Arc<RunOwner>>,
    night_builds: Option<Entity<NightBuildTally>>,
    reported: HashSet<String>,
    minute: Option<u16>,
    window_in_front: bool,
    following: bool,
}

impl NoticeState {
    pub(super) fn set_window_in_front(&mut self, in_front: bool) {
        self.window_in_front = in_front;
    }

    fn forget_sources(&mut self, settings: &NotificationSettings) {
        if !settings.watches_pull_requests() {
            self.pull_requests = PullRequestWatch::default();
        }
        if !settings.watches_agent_runs() {
            self.agent_runs = AgentRunWatch::default();
            self.owners.clear();
        }
    }
}

fn local_minute() -> Result<u16> {
    minute_of_day(&jiff::Zoned::now().strftime(CLOCK_FORMAT).to_string())
}

impl AppShell {
    pub fn with_night_builds(mut self, night_builds: Entity<NightBuildTally>) -> Self {
        self.notices.night_builds = Some(night_builds);
        self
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
            let mut tick: u32 = 0;
            loop {
                cx.background_executor().timer(theme::NOTIFICATION_TICK).await;
                let Some(shell) = this.upgrade() else {
                    return;
                };
                notification_tick(shell, tick, cx).await;
                tick = tick.wrapping_add(1);
            }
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

    fn admit_notifications(
        &mut self,
        events: Vec<NotificationEvent>,
        settings: &NotificationSettings,
        cx: &mut Context<Self>,
    ) {
        let in_front = self.notices.window_in_front;
        let listed = self.notices.queue.admit(events, settings, in_front);
        self.messages.update(cx, |messages, cx| {
            for event in &listed {
                let line = copy::notification_line(event, settings.titles);
                messages.push_severity(MessageSeverity::Info, line, None, None, cx);
            }
        });
    }

    fn release_notifications(
        &mut self,
        settings: &NotificationSettings,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let minute = local_minute()?;
        let previous = self.notices.minute.replace(minute);
        if let (Some(previous), Some(night_builds)) = (previous, self.notices.night_builds.clone())
        {
            let at = minute_of_day(&settings.night_summary_at)?;
            let summary = night_builds.update(cx, |tally, _| tally.take_due(previous, minute, at));
            self.admit_notifications(summary.into_iter().collect(), settings, cx);
        }
        let in_front = self.notices.window_in_front;
        if let Some(events) = self.notices.queue.release(settings, minute, in_front)? {
            cx.show_system_notification(system_notifications::compose(&events, settings.titles)?);
        }
        Ok(())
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
                if self.tabs.index_of_path(&repository).is_none() {
                    self.open_repository(repository.clone(), cx);
                }
                self.open_agent_run(&repository, run_id, cx);
            }
            NotificationTarget::Programme { multiplan_id } => {
                self.update_pull_requests(cx, |panel, cx| panel.open_programme(&multiplan_id, cx));
            }
            NotificationTarget::Programmes => {
                self.update_pull_requests(cx, |panel, cx| panel.open_multiplan(cx));
            }
            NotificationTarget::Messages => {
                self.select_page(ShellPage::Workspace, cx);
                self.messages.update(cx, |messages, cx| messages.request_open(cx));
            }
        }
    }
}

async fn notification_tick(shell: Entity<AppShell>, tick: u32, cx: &mut AsyncApp) {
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
    shell.update(cx, |shell, _| shell.notices.forget_sources(&settings));
    if !settings.any_enabled() {
        return;
    }
    if settings.watches_pull_requests() && tick.is_multiple_of(theme::NOTIFICATION_PULL_TICKS) {
        scan_pull_requests(&shell, &settings, cx).await;
    }
    if settings.watches_agent_runs() && tick.is_multiple_of(theme::NOTIFICATION_RUN_TICKS) {
        scan_agent_runs(&shell, &settings, cx).await;
    }
    shell.update(cx, |shell, cx| {
        if let Err(error) = shell.release_notifications(&settings, cx) {
            shell.report_notification_source(&error, cx);
        }
    });
}

async fn scan_pull_requests(
    shell: &Entity<AppShell>,
    settings: &NotificationSettings,
    cx: &mut AsyncApp,
) {
    let loading = shell.read_with(cx, |shell, cx| {
        let panel = shell.dashboard.read(cx).pull_request_panel()?;
        Some(panel.read(cx).notification_facts())
    });
    let Some(loading) = loading else {
        return;
    };
    let loaded = loading.await;
    shell.update(cx, |shell, cx| match loaded {
        Ok(Some(facts)) => {
            let events = shell.notices.pull_requests.observe(facts);
            shell.admit_notifications(events, settings, cx);
        }
        Ok(None) => {}
        Err(error) => shell.report_notification_source(&error, cx),
    });
}

async fn scan_agent_runs(
    shell: &Entity<AppShell>,
    settings: &NotificationSettings,
    cx: &mut AsyncApp,
) {
    let (backend, repositories) = shell.read_with(cx, |shell, _| {
        let backend = shell.backend.as_ref().map(|backend| backend.agent_run_backend());
        (backend, shell.open_local_tabs())
    });
    let Some(backend) = backend else {
        return;
    };
    for repository in repositories {
        if let Err(error) = scan_repository_runs(shell, &backend, repository, settings, cx).await {
            shell.update(cx, |shell, cx| shell.report_notification_source(&error, cx));
        }
    }
}

async fn scan_repository_runs(
    shell: &Entity<AppShell>,
    backend: &AgentRunBackend,
    repository: PathBuf,
    settings: &NotificationSettings,
    cx: &mut AsyncApp,
) -> Result<()> {
    let key = repository
        .to_str()
        .ok_or_else(|| Error::Validation { reason: copy::NOTIFICATION_SOURCE_FAILED.to_owned() })?
        .to_owned();
    let page = backend.list(key.clone()).await?;
    let events =
        shell.update(cx, |shell, _| shell.notices.agent_runs.observe_runs(&key, page.rows()));
    shell.update(cx, |shell, cx| shell.admit_notifications(events, settings, cx));
    if !settings.agent_waiting {
        return Ok(());
    }
    let owner = shell.read_with(cx, |shell, _| shell.notices.owners.get(&repository).cloned());
    let (owner, waiting) = backend.waiting_tool_calls(repository.clone(), owner).await?;
    let calls: Vec<_> = waiting.into_iter().map(|held| held.call).collect();
    shell.update(cx, |shell, cx| {
        shell.notices.owners.insert(repository, owner);
        let events = shell.notices.agent_runs.observe_calls(&key, &calls);
        shell.admit_notifications(events, settings, cx);
    });
    Ok(())
}
