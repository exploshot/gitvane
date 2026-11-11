use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, StartupSink};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView, StatusFooter};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};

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
    repository: Option<RepositoryRuntime>,
) -> ShellParts<'a> {
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), sink);
    let dashboard = cx.new(|cx| DashboardView::new(runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let shell_messages = messages.clone();
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        let shell = AppShell::new(shell_dashboard, shell_messages, cx);
        match repository {
            Some(runtime) => shell.with_repository(runtime, cx),
            None => shell,
        }
    });
    ShellParts { shell, dashboard, messages, cx: window_cx }
}

pub fn footer(cx: &VisualTestContext, shell: &Entity<AppShell>) -> Entity<StatusFooter> {
    shell.read_with(cx, |shell, _| shell.footer().clone())
}
