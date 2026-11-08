use std::collections::BTreeMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    FOOTER_JOBS_SELECTOR, FOOTER_PROFILE_WRITER_SELECTOR, FOOTER_SHORTCUTS_SELECTOR,
    JOBS_PANEL_SELECTOR, SHORTCUTS_CLOSE_SELECTOR, SHORTCUTS_MODAL_SELECTOR, job_row_selector,
    shortcut_row_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, StartupSink};
use gitvane_gpui::jobs::JobOutcome;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, OpenFuture, RepositoryActions, RuntimeFuture};
use gitvane_gpui::shortcuts::{
    Chord, OPEN_SHORTCUTS_ID, OpenShortcuts, Platform, ShortcutRegistry,
};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_errors::Error;
use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::{BranchRef, RepositoryStatus};
use std::rc::Rc;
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
    let sink: StartupSink = Rc::new(|_| {});
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), sink);
    let dashboard = cx.new(|cx| DashboardView::new(runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let shell_messages = messages.clone();
    let (shell, window_cx) =
        cx.add_window_view(move |_, cx| AppShell::new(shell_dashboard, shell_messages, cx));
    Mounted { dashboard, messages, shell, cx: window_cx }
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn present(&mut self, selector: String) -> bool {
        let leaked: &'static str = Box::leak(selector.into_boxed_str());
        self.cx.debug_bounds(leaked).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        let bounds = self.cx.debug_bounds(selector);
        assert!(bounds.is_some(), "no element for {selector}");
        if let Some(bounds) = bounds {
            self.cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        }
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
    let mut mounted = mount(&mut cx, runtime(&tokio));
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
    assert_eq!(mounted.message_count(), 0);
    let unknown = ProfileWriterState::Unknown { cause: ProfilePeerUnknownCause::ProbeTimedOut };
    mounted.footer_update(|footer, cx| footer.apply_profile_writer(Ok(unknown), cx));
    mounted.footer_update(|footer, cx| footer.apply_profile_writer(Ok(unknown), cx));
    assert_eq!(mounted.message_count(), 1);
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
    mounted.cx.dispatch_action(OpenShortcuts);
    mounted.redraw();
    assert!(mounted.footer_update(|footer, _| footer.shortcuts_open()));
}

#[test]
fn chord_labels_resolve_per_platform() {
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    assert_eq!(registry.open_shortcuts_label().as_ref(), "⌘/");
    let other = ShortcutRegistry::defaults(Platform::Other);
    assert_eq!(other.open_shortcuts_label().as_ref(), "Ctrl+/");
    let chord = Chord::parse("Mod+Shift+KeyF");
    assert!(chord.is_ok());
    if let Ok(chord) = chord {
        assert_eq!(chord.keystroke(Platform::Mac), "cmd-shift-f");
        assert_eq!(chord.keystroke(Platform::Other), "ctrl-shift-f");
        assert_eq!(chord.label(Platform::Mac).as_ref(), "⇧⌘F");
        assert_eq!(chord.label(Platform::Other).as_ref(), "Ctrl+Shift+F");
    }
}

#[test]
fn overrides_replace_the_default_chord_and_invalid_ones_fail() {
    let overrides = BTreeMap::from([(OPEN_SHORTCUTS_ID.to_owned(), "Mod+KeyK".to_owned())]);
    let registry = ShortcutRegistry::with_overrides(Platform::Other, &overrides);
    assert!(registry.is_ok());
    if let Ok(registry) = registry {
        assert_eq!(registry.open_shortcuts_label().as_ref(), "Ctrl+K");
        let identifiers = registry.entries().iter().map(|entry| entry.id).collect::<HashSet<_>>();
        assert!(identifiers.contains(OPEN_SHORTCUTS_ID));
    }
    let invalid = BTreeMap::from([(OPEN_SHORTCUTS_ID.to_owned(), "Hyper+KeyK".to_owned())]);
    assert!(ShortcutRegistry::with_overrides(Platform::Other, &invalid).is_err());
}
