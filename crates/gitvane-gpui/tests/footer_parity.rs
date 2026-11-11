use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    FOOTER_JOBS_SELECTOR, FOOTER_PROFILE_WRITER_SELECTOR, FOOTER_SHORTCUTS_SELECTOR,
    JOBS_PANEL_SELECTOR, MESSAGE_TOAST_SELECTOR, NAV_BACK_ID, NAV_FORWARD_ID,
    SHORTCUTS_CLOSE_SELECTOR, SHORTCUTS_EMPTY_SELECTOR, SHORTCUTS_MODAL_SELECTOR, SOURCE_CLONE_ID,
    SOURCE_MENU_ID, SOURCE_OPEN_ID, SOURCE_REMOTE_ID, STATUS_BAR_SELECTOR, TAB_CLOSE_ID,
    TAB_DASHBOARD_ID, TAB_LOCAL_SELECTOR, TAB_MENU_DASHBOARD_ID, TAB_MENU_ID,
    TAB_MENU_REPOSITORY_ID, TAB_NEW_ID, job_row_selector, shortcut_row_selector,
};
use gitvane_gpui::jobs::JobOutcome;
use gitvane_gpui::messages::{MessageCentre, MessageKey, MessageKind, MessageSeverity};
use gitvane_gpui::model::{ManagedPage, SettingsDestination, ShellPage, shell_entries};
use gitvane_gpui::runtime::{DashboardRuntime, OpenFuture, RepositoryActions, RuntimeFuture};
use gitvane_gpui::shortcuts::{OPEN_SHORTCUTS_ID, OpenShortcuts, REFRESH_REPOSITORY_ID};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};

mod shell_support;
mod support;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
use shared_errors::Error;
use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::{BranchRef, RepositoryStatus};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSource, RetryPolicy,
};
use workspace_runtime::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use workspace_runtime::operational_repository::RepositoryGrantList;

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

struct Mounted<'a> {
    dashboard: Entity<DashboardView>,
    messages: Entity<MessageCentre>,
    shell: Entity<AppShell>,
    cx: &'a mut VisualTestContext,
}

fn runtime(tokio: &Runtime) -> DashboardRuntime {
    let service = DashboardService::new(Arc::new(EmptySource), DashboardPolicy::STANDARD);
    let reopen = Arc::new(RemoteReopen::new(
        Arc::new(IdleReopener) as Arc<dyn RemoteReopener>,
        RetryPolicy::STANDARD,
    ));
    DashboardRuntime::new(tokio.handle().clone(), service, reopen, Arc::new(IdleActions))
}

fn mount<'a>(cx: &'a mut TestAppContext, runtime: DashboardRuntime) -> Mounted<'a> {
    let parts = shell_support::mount_shell(cx, runtime, Rc::new(|_| {}));
    Mounted {
        dashboard: parts.dashboard,
        messages: parts.messages,
        shell: parts.shell,
        cx: parts.cx,
    }
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn present(&mut self, selector: String) -> bool {
        support::bounds(self.cx, selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        support::click(self.cx, selector.to_owned());
    }

    fn footer_update<T>(
        &mut self,
        update: impl FnOnce(
            &mut gitvane_gpui::views::StatusFooter,
            &mut gpui::Context<gitvane_gpui::views::StatusFooter>,
        ) -> T,
    ) -> T {
        let footer = self.shell.read_with(&*self.cx, |shell, _| shell.footer().clone());
        footer.update(&mut *self.cx, update)
    }

    fn severities(&mut self) -> Vec<MessageSeverity> {
        self.messages.read_with(&*self.cx, |messages, _| {
            messages.entries().iter().map(|entry| entry.severity).collect()
        })
    }

    fn message_count(&mut self) -> usize {
        self.messages.read_with(&*self.cx, |messages, _| messages.entries().len())
    }
}

#[test]
fn jobs_indicator_follows_running_queued_and_finished_jobs() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    mounted.redraw();
    assert!(!mounted.present(FOOTER_JOBS_SELECTOR.to_owned()));
    let jobs = mounted.dashboard.read_with(&*mounted.cx, |view, _| view.jobs().clone());
    let (running, queued) = jobs.update(&mut *mounted.cx, |jobs, cx| {
        (jobs.start("Fetching", cx), jobs.enqueue("Indexing", cx))
    });
    mounted.redraw();
    assert_eq!(jobs.read_with(&*mounted.cx, |jobs, _| jobs.active_count()), 2);
    assert!(mounted.present(FOOTER_JOBS_SELECTOR.to_owned()));
    assert!(!mounted.present(JOBS_PANEL_SELECTOR.to_owned()));
    mounted.click(FOOTER_JOBS_SELECTOR);
    mounted.redraw();
    assert!(mounted.present(JOBS_PANEL_SELECTOR.to_owned()));
    assert!(mounted.present(job_row_selector(running)));
    assert!(mounted.present(job_row_selector(queued)));
    let reported = jobs.update(&mut *mounted.cx, |jobs, cx| jobs.report(running, 1, Some(4), cx));
    assert!(reported.is_ok());
    let percent =
        jobs.read_with(&*mounted.cx, |jobs, _| jobs.current().and_then(|job| job.percent()));
    assert_eq!(percent, Some(25));
    let finished = jobs.update(&mut *mounted.cx, |jobs, cx| {
        jobs.finish(running, JobOutcome::Finished, cx)
            .and_then(|_| jobs.finish(queued, JobOutcome::Failed, cx))
    });
    assert!(finished.is_ok());
    mounted.redraw();
    let (active, history) =
        jobs.read_with(&*mounted.cx, |jobs, _| (jobs.active_count(), jobs.finished().len()));
    assert_eq!(active, 0);
    assert_eq!(history, 2);
    assert!(mounted.present(job_row_selector(running)));
}

#[test]
fn finishing_an_untracked_job_is_a_typed_error() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mounted = mount(&mut cx, runtime(&tokio));
    let jobs = mounted.dashboard.read_with(&*mounted.cx, |view, _| view.jobs().clone());
    let outcome =
        jobs.update(&mut *mounted.cx, |jobs, cx| jobs.finish(u64::MAX, JobOutcome::Finished, cx));
    assert!(matches!(outcome, Err(Error::Validation { .. })));
}

#[test]
fn profile_writer_badge_reflects_the_derived_state() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    mounted.redraw();
    assert!(!mounted.present(FOOTER_PROFILE_WRITER_SELECTOR.to_owned()));
    mounted
        .footer_update(|footer, cx| footer.apply_profile_writer(Ok(ProfileWriterState::Alone), cx));
    mounted.redraw();
    assert!(mounted.present(FOOTER_PROFILE_WRITER_SELECTOR.to_owned()));
    assert_eq!(mounted.message_count(), 0);
    mounted.footer_update(|footer, cx| {
        footer.apply_profile_writer(Ok(ProfileWriterState::DaemonPeer), cx)
    });
    assert_eq!(
        mounted.footer_update(|footer, _| footer.profile_writer()),
        Some(ProfileWriterState::DaemonPeer)
    );
    assert_eq!(mounted.severities(), vec![MessageSeverity::Info]);
    let unknown = ProfileWriterState::Unknown { cause: ProfilePeerUnknownCause::ProbeTimedOut };
    mounted.footer_update(|footer, cx| footer.apply_profile_writer(Ok(unknown), cx));
    assert_eq!(mounted.severities(), vec![MessageSeverity::Warning]);
    mounted.footer_update(|footer, cx| footer.apply_profile_writer(Ok(unknown), cx));
    assert_eq!(mounted.severities(), vec![MessageSeverity::Warning]);
    mounted
        .footer_update(|footer, cx| footer.apply_profile_writer(Ok(ProfileWriterState::Alone), cx));
    assert_eq!(mounted.severities(), vec![MessageSeverity::Info]);
}

#[test]
fn profile_writer_refresh_failure_lands_in_the_message_centre_once() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    for _ in 0..2 {
        mounted.footer_update(|footer, cx| {
            footer.apply_profile_writer(Err(Error::Validation { reason: "probe".to_owned() }), cx)
        });
    }
    let summaries = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.to_string()).collect::<Vec<_>>()
    });
    assert_eq!(summaries, vec![copy::PROFILE_WRITER_REFRESH_FAILED.to_owned()]);
    mounted
        .footer_update(|footer, cx| footer.apply_profile_writer(Ok(ProfileWriterState::Alone), cx));
    assert_eq!(mounted.message_count(), 0);
}

const REPEATED_PUSHES: usize = 3;
const OTHER_TOAST: &str = "another failure";
const COALESCED_GROUP: &str = "coalesced";
const COALESCED_CODES: [&str; 2] = ["first", "second"];

#[test]
fn identical_toasts_coalesce_with_a_count_and_sit_bottom_right_above_the_status_bar() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    for _ in 0..REPEATED_PUSHES {
        mounted
            .messages
            .update(&mut *mounted.cx, |messages, cx| messages.push(copy::OPEN_FAILED, None, cx));
    }
    mounted.messages.update(&mut *mounted.cx, |messages, cx| messages.push(OTHER_TOAST, None, cx));
    let (summaries, counts) = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        (messages.toast_summaries(), messages.toast_counts())
    });
    assert_eq!(summaries.len(), 2);
    assert_eq!(counts, vec![REPEATED_PUSHES, 1]);
    assert_eq!(mounted.message_count(), REPEATED_PUSHES + 1);
    mounted.redraw();
    let toast = support::bounds(mounted.cx, MESSAGE_TOAST_SELECTOR.to_owned()).expect("toast");
    let status = support::bounds(mounted.cx, STATUS_BAR_SELECTOR.to_owned()).expect("status bar");
    let window = mounted.cx.update(|window, _| window.viewport_size());
    assert!(toast.right() > window.width / 2.0);
    assert!(toast.bottom() <= status.top());
}

#[test]
fn dismissing_covered_entries_shrinks_then_removes_the_coalesced_toast() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mounted = mount(&mut cx, runtime(&tokio));
    for _ in 0..REPEATED_PUSHES {
        mounted
            .messages
            .update(&mut *mounted.cx, |messages, cx| messages.push(copy::OPEN_FAILED, None, cx));
    }
    let ids = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.id).collect::<Vec<_>>()
    });
    assert_eq!(ids.len(), REPEATED_PUSHES);
    let (older, newest) = ids.split_at(REPEATED_PUSHES - 1);
    mounted.messages.update(&mut *mounted.cx, |messages, cx| messages.dismiss_entries(older, cx));
    let counts = mounted.messages.read_with(&*mounted.cx, |messages, _| messages.toast_counts());
    assert_eq!(counts, vec![newest.len()]);
    mounted.messages.update(&mut *mounted.cx, |messages, cx| messages.dismiss_entries(newest, cx));
    let toasts = mounted.messages.read_with(&*mounted.cx, |messages, _| messages.toast_counts());
    assert!(toasts.is_empty());
    for code in COALESCED_CODES {
        let key = MessageKey {
            group: COALESCED_GROUP.to_owned(),
            kind: MessageKind::SyncFailed,
            code: Some(code.to_owned()),
        };
        mounted.messages.update(&mut *mounted.cx, |messages, cx| {
            messages.push_keyed(key, copy::OPEN_FAILED, None, cx)
        });
    }
    let counts = mounted.messages.read_with(&*mounted.cx, |messages, _| messages.toast_counts());
    assert_eq!(counts, vec![COALESCED_CODES.len()]);
    mounted
        .messages
        .update(&mut *mounted.cx, |messages, cx| messages.dismiss_group(COALESCED_GROUP, cx));
    let toasts = mounted.messages.read_with(&*mounted.cx, |messages, _| messages.toast_counts());
    assert!(toasts.is_empty());
}

#[test]
fn shortcuts_button_opens_and_closes_the_modal_listing_every_binding() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    mounted.redraw();
    assert!(!mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
    mounted.click(FOOTER_SHORTCUTS_SELECTOR);
    mounted.redraw();
    assert!(mounted.footer_update(|footer, _| footer.shortcuts_open()));
    assert!(mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
    let ids = mounted.footer_update(|footer, _| {
        footer.registry().entries().iter().map(|entry| entry.id).collect::<Vec<_>>()
    });
    assert!(!ids.is_empty());
    for id in ids {
        assert!(mounted.present(shortcut_row_selector(id)), "no row for {id}");
    }
    mounted.click(SHORTCUTS_CLOSE_SELECTOR);
    mounted.redraw();
    assert!(!mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
}

#[test]
fn the_open_shortcuts_action_toggles_the_modal() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    mounted.redraw();
    let previous = mounted.footer_update(|footer, _| footer.trigger_focus().clone());
    mounted.cx.update(|window, cx| window.focus(&previous, cx));
    mounted.cx.dispatch_action(OpenShortcuts);
    mounted.redraw();
    assert!(mounted.footer_update(|footer, _| footer.shortcuts_open()));
    mounted.cx.simulate_keystrokes("escape");
    mounted.redraw();
    assert!(!mounted.footer_update(|footer, _| footer.shortcuts_open()));
    assert!(mounted.cx.update(|window, _| previous.is_focused(window)));
    mounted.cx.dispatch_action(OpenShortcuts);
    mounted.redraw();
    assert!(mounted.footer_update(|footer, _| footer.shortcuts_open()));
}

#[test]
fn typing_in_the_modal_filters_the_sections_and_shows_the_empty_state() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    mounted.redraw();
    mounted.click(FOOTER_SHORTCUTS_SELECTOR);
    mounted.redraw();
    mounted.cx.simulate_input("refresh");
    mounted.redraw();
    assert!(mounted.present(shortcut_row_selector(REFRESH_REPOSITORY_ID)));
    assert!(!mounted.present(shortcut_row_selector(OPEN_SHORTCUTS_ID)));
    assert!(!mounted.present(SHORTCUTS_EMPTY_SELECTOR.to_owned()));
    mounted.cx.simulate_input("zzz");
    mounted.redraw();
    assert!(mounted.present(SHORTCUTS_EMPTY_SELECTOR.to_owned()));
    assert!(!mounted.present(shortcut_row_selector(REFRESH_REPOSITORY_ID)));
}

fn open_jobs_panel(mounted: &mut Mounted<'_>) {
    let jobs = mounted.dashboard.read_with(&*mounted.cx, |view, _| view.jobs().clone());
    jobs.update(&mut *mounted.cx, |jobs, cx| {
        jobs.start("Fetching", cx);
        jobs.enqueue("Indexing", cx);
    });
    mounted.redraw();
    mounted.click(FOOTER_JOBS_SELECTOR);
    mounted.redraw();
    assert!(mounted.present(JOBS_PANEL_SELECTOR.to_owned()));
}

fn assert_modal_reopens_after_closing_with_jobs_open(close: impl FnOnce(&mut Mounted<'_>)) {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    open_jobs_panel(&mut mounted);
    mounted.cx.dispatch_action(OpenShortcuts);
    mounted.redraw();
    assert!(mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
    close(&mut mounted);
    mounted.redraw();
    assert!(!mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
    mounted.cx.dispatch_action(OpenShortcuts);
    mounted.redraw();
    assert!(mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
}

#[test]
fn the_close_button_with_a_popover_open_leaves_the_chord_working() {
    assert_modal_reopens_after_closing_with_jobs_open(|mounted| {
        mounted.click(SHORTCUTS_CLOSE_SELECTOR);
    });
}

#[test]
fn a_backdrop_click_with_a_popover_open_leaves_the_chord_working() {
    assert_modal_reopens_after_closing_with_jobs_open(|mounted| {
        mounted.cx.simulate_click(point(px(2.), px(2.)), Modifiers::none());
    });
}

#[test]
fn the_shortcuts_chord_closes_an_open_popover_and_escape_leaves_the_chord_working() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    open_jobs_panel(&mut mounted);
    mounted.cx.dispatch_action(OpenShortcuts);
    mounted.redraw();
    assert!(!mounted.present(JOBS_PANEL_SELECTOR.to_owned()));
    assert!(mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
    mounted.cx.simulate_keystrokes("escape");
    mounted.redraw();
    assert!(!mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
    mounted.cx.dispatch_action(OpenShortcuts);
    mounted.redraw();
    assert!(mounted.present(SHORTCUTS_MODAL_SELECTOR.to_owned()));
}

#[test]
fn escape_closes_the_jobs_popover_and_restores_trigger_focus() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    open_jobs_panel(&mut mounted);
    mounted.cx.simulate_keystrokes("escape");
    mounted.redraw();
    assert!(!mounted.present(JOBS_PANEL_SELECTOR.to_owned()));
    let footer = shell_support::footer(mounted.cx, &mounted.shell);
    let focus = footer.read_with(&*mounted.cx, |footer, _| footer.jobs_trigger_focus().clone());
    assert!(mounted.cx.update(|window, _| focus.is_focused(window)));
}

#[test]
fn an_outside_click_closes_the_jobs_popover() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    open_jobs_panel(&mut mounted);
    mounted.click(FOOTER_SHORTCUTS_SELECTOR);
    mounted.redraw();
    assert!(!mounted.present(JOBS_PANEL_SELECTOR.to_owned()));
}

#[test]
fn copying_an_unknown_message_reports_a_typed_failure() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    assert_eq!(mounted.message_count(), 0);
    mounted.messages.update(&mut *mounted.cx, |messages, cx| messages.copy_detail(u64::MAX, cx));
    let summaries = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.to_string()).collect::<Vec<_>>()
    });
    assert_eq!(summaries, vec![copy::COPY_UNAVAILABLE.to_owned()]);
}

#[test]
fn informational_notices_are_capped_while_errors_are_kept() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mounted = mount(&mut cx, runtime(&tokio));
    let pushed = theme::MESSAGE_LIMIT + 50;
    mounted.messages.update(&mut *mounted.cx, |messages, cx| {
        messages.push("failure", None, cx);
        for index in 0..pushed {
            messages.push_severity(
                MessageSeverity::Info,
                format!("notice {index}"),
                None,
                None,
                cx,
            );
        }
    });
    let (info, errors) = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        let count =
            |severity| messages.entries().iter().filter(|entry| entry.severity == severity).count();
        (count(MessageSeverity::Info), count(MessageSeverity::Error))
    });
    assert!(pushed > theme::MESSAGE_LIMIT);
    assert_eq!(info, theme::MESSAGE_LIMIT);
    assert_eq!(errors, 1);
}

#[test]
fn opening_settings_without_an_attached_view_reports_to_the_message_centre() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mounted = mount(&mut cx, runtime(&tokio));
    assert_eq!(mounted.messages.read_with(&*mounted.cx, |m, _| m.entries().len()), 0);
    mounted.shell.update(&mut *mounted.cx, |shell, cx| {
        shell.open_settings(SettingsDestination::Managed(ManagedPage::About), cx)
    });
    let summaries: Vec<String> = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
    });
    assert_eq!(summaries, vec![copy::SETTINGS_UNAVAILABLE.to_owned()]);
}

const CHROME_CONTROLS: [&str; 6] =
    [NAV_BACK_ID, NAV_FORWARD_ID, TAB_NEW_ID, TAB_MENU_ID, SOURCE_OPEN_ID, SOURCE_MENU_ID];

#[test]
fn the_top_bar_shows_the_dashboard_tab_and_every_chrome_control() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    mounted.redraw();
    assert!(mounted.present(TAB_DASHBOARD_ID.to_owned()));
    let present = CHROME_CONTROLS.iter().filter(|id| mounted.present((**id).to_owned())).count();
    assert_eq!(present, CHROME_CONTROLS.len());
    assert!(!mounted.present(TAB_CLOSE_ID.to_owned()));
    assert!(!mounted.present(TAB_LOCAL_SELECTOR.to_owned()));
}

#[test]
fn the_overflow_menu_lists_each_tab_and_closes_after_a_pick() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    mounted.redraw();
    let rows = [TAB_MENU_DASHBOARD_ID, TAB_MENU_REPOSITORY_ID];
    let listed =
        |mounted: &mut Mounted| rows.iter().filter(|id| mounted.present((**id).to_owned())).count();
    assert_eq!(listed(&mut mounted), 0);
    mounted.click(TAB_MENU_ID);
    mounted.redraw();
    assert_eq!(listed(&mut mounted), shell_entries(ShellPage::Dashboard, false).len());
    assert!(mounted.present(TAB_MENU_DASHBOARD_ID.to_owned()));
    mounted.click(TAB_MENU_DASHBOARD_ID);
    mounted.redraw();
    assert_eq!(listed(&mut mounted), 0);
}

#[test]
fn the_open_split_menu_toggles_and_offers_remote_and_clone() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, runtime(&tokio));
    mounted.redraw();
    let entries = [SOURCE_REMOTE_ID, SOURCE_CLONE_ID];
    let listed = |mounted: &mut Mounted| {
        entries.iter().filter(|id| mounted.present((**id).to_owned())).count()
    };
    assert_eq!(listed(&mut mounted), 0);
    mounted.click(SOURCE_MENU_ID);
    mounted.redraw();
    assert_eq!(listed(&mut mounted), entries.len());
    mounted.click(SOURCE_MENU_ID);
    mounted.redraw();
    assert_eq!(listed(&mut mounted), 0);
}
