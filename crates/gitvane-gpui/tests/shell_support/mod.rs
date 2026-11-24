use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, StartupSink};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use std::sync::Arc;
use store::SqlStore;

pub struct RepositoryParts {
    pub runtime: RepositoryRuntime,
    pub store: Arc<SqlStore>,
    pub backend: ManagedBackend,
}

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
    repository: Option<RepositoryParts>,
) -> ShellParts<'a> {
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), sink);
    let dashboard = cx.new(|cx| DashboardView::new(runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let shell_messages = messages.clone();
    cx.update(gpui_component::init);
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        let shell = AppShell::new(shell_dashboard, shell_messages, cx);
        match repository {
            Some(parts) => {
                let mut shell = shell.with_repository(parts.runtime, cx).with_settings(
                    parts.store,
                    parts.backend,
                    cx,
                );
                shell.restore_tabs(cx);
                shell
            }
            None => shell,
        }
    });
    ShellParts { shell, dashboard, messages, cx: window_cx }
}
