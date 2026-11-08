use std::rc::Rc;

use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, StartupSink};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::DashboardRuntime;
use gitvane_gpui::views::{AppShell, DashboardView, StatusFooter};
use gpui::{AppContext, Bounds, Entity, Pixels, TestAppContext, VisualTestContext};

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

pub fn silent_sink() -> StartupSink {
    Rc::new(|_| {})
}

pub fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

pub fn bounds(cx: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(leaked)
}

pub fn click(cx: &mut VisualTestContext, selector: String) {
    let found = bounds(cx, selector.clone());
    assert!(found.is_some(), "no element for {selector}");
    if let Some(found) = found {
        cx.simulate_click(found.center(), gpui::Modifiers::none());
    }
}

pub fn footer(cx: &VisualTestContext, shell: &Entity<AppShell>) -> Entity<StatusFooter> {
    shell.read_with(cx, |shell, _| shell.footer().clone())
}

pub fn footer_trigger_focused(cx: &mut VisualTestContext, shell: &Entity<AppShell>) -> bool {
    let footer = footer(cx, shell);
    let focus = footer.read_with(&*cx, |footer, _| footer.trigger_focus().clone());
    cx.update(|window, _| focus.is_focused(window))
}

pub fn footer_shortcuts_focused(cx: &mut VisualTestContext, shell: &Entity<AppShell>) -> bool {
    let footer = footer(cx, shell);
    let focus = footer.read_with(&*cx, |footer, _| footer.shortcuts_focus().clone());
    cx.update(|window, _| focus.is_focused(window))
}
