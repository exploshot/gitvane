use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, StartupSink};
use gitvane_gpui::messages::MessageCentre;
use std::path::PathBuf;
use std::sync::Arc;

use gitvane_gpui::runtime::{DashboardRuntime, OpenFuture, RepositoryActions, RuntimeFuture};
use gitvane_gpui::views::{AppShell, DashboardView, StatusFooter};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::{BranchRef, RepositoryStatus};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSource, RetryPolicy,
};
use workspace_runtime::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use workspace_runtime::operational_repository::RepositoryGrantList;

pub struct ShellParts<'a> {
    pub shell: Entity<AppShell>,
    pub dashboard: Entity<DashboardView>,
    pub messages: Entity<MessageCentre>,
    pub cx: &'a mut VisualTestContext,
}

pub fn mount_shell<'a>(
    cx: &'a mut TestAppContext,
    runtime: DashboardRuntime,
    sink: StartupSink,
) -> ShellParts<'a> {
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), sink);
    let dashboard = cx.new(|cx| DashboardView::new(runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let shell_messages = messages.clone();
    let (shell, window_cx) =
        cx.add_window_view(move |_, cx| AppShell::new(shell_dashboard, shell_messages, cx));
    ShellParts { shell, dashboard, messages, cx: window_cx }
}

pub fn footer(cx: &VisualTestContext, shell: &Entity<AppShell>) -> Entity<StatusFooter> {
    shell.read_with(cx, |shell, _| shell.footer().clone())
}

struct EmptySource;

impl DashboardSource for EmptySource {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn grants(&self) -> DashboardFuture<'_, RepositoryGrantList> {
        Box::pin(async move { Ok(RepositoryGrantList { grants: Vec::new(), unreadable_count: 0 }) })
    }

    fn probe(&self, _path: String) -> DashboardFuture<'_, bool> {
        Box::pin(async move { Ok(false) })
    }

    fn status(&self, _path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move { Err(Error::Validation { reason: "unused".to_owned() }) })
    }

    fn branches(&self, _path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        Box::pin(async move { Ok(Vec::new()) })
    }
}

struct IdleReopener;

impl RemoteReopener for IdleReopener {
    fn connect(&self, _path: String) -> ConnectFuture<'_> {
        Box::pin(async move { Err(shared_errors::RemoteConnectError::Cancelled) })
    }

    fn open(&self, _endpoint: String) -> DashboardFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }
}

struct IdleActions;

impl RepositoryActions for IdleActions {
    fn open(&self, path: PathBuf) -> OpenFuture {
        Box::pin(async move { Ok(path) })
    }

    fn remove(&self, path: String) -> RuntimeFuture<RecentRepositoryEntry> {
        Box::pin(async move {
            Ok(RecentRepositoryEntry { path, opened_at: 1, availability: None, remote: None })
        })
    }

    fn restore(&self, _entry: RecentRepositoryEntry) -> RuntimeFuture<()> {
        Box::pin(async move { Ok(()) })
    }
}

pub fn idle_runtime(tokio: &Runtime) -> DashboardRuntime {
    let service = DashboardService::new(Arc::new(EmptySource), DashboardPolicy::STANDARD);
    let reopen = Arc::new(RemoteReopen::new(
        Arc::new(IdleReopener) as Arc<dyn RemoteReopener>,
        RetryPolicy::STANDARD,
    ));
    DashboardRuntime::new(tokio.handle().clone(), service, reopen, Arc::new(IdleActions))
}
