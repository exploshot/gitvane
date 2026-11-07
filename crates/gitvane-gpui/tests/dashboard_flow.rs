use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitvane_gpui::copy;
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, StartupSink};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{RowAction, RowBody};
use gitvane_gpui::runtime::{DashboardRuntime, OpenFuture, RepositoryOpener};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_errors::{Error, RemoteConnectError};
use shared_types::recent_repositories::{RecentRemoteRepository, RecentRepositoryEntry};
use shared_types::{BranchRef, RepositoryStatus};
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSource, RetryPolicy,
};
use workspace_runtime::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};

const PRESENT: &str = "/work/present";
const VANISHED: &str = "/work/vanished";
const REMOTE: &str = "ssh://builder.test/srv/remote";
const REMOTE_LABEL: &str = "remote";
const POLL_ATTEMPTS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAIN: &str = "main";
const SHA_LENGTH: usize = 40;
const GRANT_TIME: i64 = 1;

struct FakeSource {
    recent: Vec<RecentRepositoryEntry>,
    present: HashSet<String>,
}

fn local_entry(path: &str) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_owned(), opened_at: 1, availability: None, remote: None }
}

fn remote_entry() -> RecentRepositoryEntry {
    RecentRepositoryEntry {
        path: REMOTE.to_owned(),
        opened_at: 1,
        availability: None,
        remote: Some(RecentRemoteRepository {
            host: "builder.test".to_owned(),
            port: None,
            remote_path: "/srv/remote".to_owned(),
            label: REMOTE_LABEL.to_owned(),
        }),
    }
}

impl DashboardSource for FakeSource {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>> {
        let recent = self.recent.clone();
        Box::pin(async move { Ok(recent) })
    }

    fn grants(&self) -> DashboardFuture<'_, RepositoryGrantList> {
        let grants = self
            .present
            .iter()
            .map(|path| RepositoryGrantView {
                identity: format!("identity:{path}"),
                canonical_path: path.clone(),
                granted_at_unix_seconds: GRANT_TIME,
                active: true,
                identity_changed: false,
            })
            .collect();
        Box::pin(async move { Ok(RepositoryGrantList { grants, unreadable_count: 0 }) })
    }

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        let present = self.present.contains(&path);
        Box::pin(async move { Ok(present) })
    }

    fn status(&self, _path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move {
            Ok(RepositoryStatus {
                head: Some(MAIN.to_owned()),
                head_sha: Some("a".repeat(SHA_LENGTH)),
                detached: false,
                merge_state: None,
                entries: Vec::new(),
            })
        })
    }

    fn branches(&self, _path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        Box::pin(async move { Ok(Vec::new()) })
    }
}

struct HeldReopener {
    gate: Semaphore,
    connects: AtomicUsize,
}

impl RemoteReopener for HeldReopener {
    fn connect(&self, _path: String) -> ConnectFuture<'_> {
        self.connects.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let _permit = self.gate.acquire().await;
            Err(RemoteConnectError::Cancelled)
        })
    }

    fn open(&self, _endpoint: String) -> DashboardFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }
}

struct FailingOpener;

impl RepositoryOpener for FailingOpener {
    fn open(&self, path: PathBuf) -> OpenFuture {
        Box::pin(async move { Err(Error::RepositoryNotFound { path }) })
    }
}

struct Fixture {
    _tokio: Runtime,
    reopener: Arc<HeldReopener>,
    runtime: DashboardRuntime,
}

fn fixture(recent: Vec<RecentRepositoryEntry>) -> Fixture {
    let tokio = Runtime::new().expect("tokio runtime");
    let present = HashSet::from([PRESENT.to_owned()]);
    let source = Arc::new(FakeSource { recent, present });
    let service = DashboardService::new(source, DashboardPolicy::STANDARD);
    let reopener =
        Arc::new(HeldReopener { gate: Semaphore::new(0), connects: AtomicUsize::new(0) });
    let reopen = Arc::new(RemoteReopen::new(
        Arc::clone(&reopener) as Arc<dyn RemoteReopener>,
        RetryPolicy::STANDARD,
    ));
    let runtime =
        DashboardRuntime::new(tokio.handle().clone(), service, reopen, Arc::new(FailingOpener));
    Fixture { _tokio: tokio, reopener, runtime }
}

struct Mounted<'a> {
    dashboard: Entity<DashboardView>,
    messages: Entity<MessageCentre>,
    cx: &'a mut VisualTestContext,
    startup_events: Rc<RefCell<Vec<Duration>>>,
}

fn mount<'a>(cx: &'a mut TestAppContext, runtime: DashboardRuntime) -> Mounted<'a> {
    cx.executor().allow_parking();
    let startup_events = Rc::new(RefCell::new(Vec::new()));
    let sink_events = Rc::clone(&startup_events);
    let sink: StartupSink = Rc::new(move |elapsed| sink_events.borrow_mut().push(elapsed));
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), sink);
    let dashboard = cx.new(|cx| DashboardView::new(runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let shell_messages = messages.clone();
    let (_shell, window_cx) =
        cx.add_window_view(move |_, _| AppShell::new(shell_dashboard, shell_messages));
    Mounted { dashboard, messages, cx: window_cx, startup_events }
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn wait_until(&mut self, description: &str, ready: impl Fn(&mut Self) -> bool) {
        for _ in 0..POLL_ATTEMPTS {
            self.redraw();
            if ready(self) {
                return;
            }
            std::thread::sleep(POLL_INTERVAL);
        }
        panic!("timed out waiting for {description}");
    }

    fn rows_loaded(&mut self) -> bool {
        self.dashboard.read_with(&*self.cx, |view, _| view.model().rows_loaded)
    }

    fn rows_present(&mut self) -> bool {
        self.dashboard.read_with(&*self.cx, |view, _| !view.model().rows.is_empty())
    }

    fn bounds(&mut self, selector: String) -> Option<gpui::Bounds<gpui::Pixels>> {
        let leaked: &'static str = Box::leak(selector.into_boxed_str());
        self.cx.debug_bounds(leaked)
    }
}

#[test]
fn rows_render_from_the_runtime_source() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    let row_count = mounted.dashboard.read_with(&*mounted.cx, |view, _| view.model().rows.len());
    assert!(row_count > 0);
    assert_eq!(row_count, 2);
    let present = mounted
        .dashboard
        .read_with(&*mounted.cx, |view, _| view.model().row(PRESENT).map(|row| row.body.clone()));
    assert!(matches!(present, Some(RowBody::Ready(_))));
    let card = mounted.bounds(format!("repository-card-{PRESENT}"));
    assert!(card.is_some());
}

#[test]
fn unavailable_repository_renders_a_typed_state() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    let body = mounted
        .dashboard
        .read_with(&*mounted.cx, |view, _| view.model().row(VANISHED).map(|row| row.body.clone()));
    assert_eq!(body, Some(RowBody::Unavailable(copy::MISSING_PATH)));
    assert!(mounted.bounds(format!("unavailable-state-{VANISHED}")).is_some());
    assert!(mounted.bounds(format!("unavailable-state-{PRESENT}")).is_none());
}

#[test]
fn open_failure_goes_to_the_message_surface_not_inline() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted
        .dashboard
        .update(&mut *mounted.cx, |view, cx| view.open_path(PathBuf::from(VANISHED), cx));
    mounted.wait_until("a message", |mounted| {
        mounted.messages.read_with(&*mounted.cx, |messages, _| !messages.entries().is_empty())
    });
    let entries =
        mounted.messages.read_with(&*mounted.cx, |messages, _| messages.entries().to_vec());
    assert!(!entries.is_empty());
    assert_eq!(entries[0].summary.as_ref(), copy::OPEN_FAILED);
    assert!(mounted.bounds("message-toast".to_owned()).is_some());
    assert!(mounted.bounds(format!("message-entry-{}", entries[0].id)).is_some());
    let inline_failure =
        mounted.dashboard.read_with(&*mounted.cx, |view, _| view.model().recent_failure.clone());
    assert_eq!(inline_failure, None);
    assert!(mounted.bounds(format!("unavailable-state-{VANISHED}")).is_none());
}

#[test]
fn reopen_in_flight_disables_the_action() {
    let fixture = fixture(vec![remote_entry()]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows present", |mounted| mounted.rows_present());
    let action = mounted
        .dashboard
        .read_with(&*mounted.cx, |view, _| view.model().row(REMOTE).and_then(|row| row.action));
    assert_eq!(action, Some(RowAction::ReopenRemote));
    let button = mounted.bounds(format!("reopen-{REMOTE}"));
    assert!(button.is_some());
    mounted
        .dashboard
        .update(&mut *mounted.cx, |view, cx| view.reopen_remote(REMOTE.to_owned(), cx));
    mounted.wait_until("reopen in flight", |mounted| {
        mounted.dashboard.read_with(&*mounted.cx, |view, _| view.is_reopening(REMOTE))
            && fixture.reopener.connects.load(Ordering::SeqCst) == 1
    });
    let center = button.map(|bounds| bounds.center());
    assert!(center.is_some());
    if let Some(center) = center {
        mounted.cx.simulate_click(center, gpui::Modifiers::none());
    }
    mounted
        .dashboard
        .update(&mut *mounted.cx, |view, cx| view.reopen_remote(REMOTE.to_owned(), cx));
    mounted.redraw();
    assert_eq!(fixture.reopener.connects.load(Ordering::SeqCst), 1);
    assert!(mounted.dashboard.read_with(&*mounted.cx, |view, _| view.is_reopening(REMOTE)));
}

#[test]
fn startup_event_fires_exactly_once_after_rows_load() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    mounted.redraw();
    assert_eq!(mounted.startup_events.borrow().len(), 0);
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.wait_until("first frame event", |mounted| !mounted.startup_events.borrow().is_empty());
    for _ in 0..POLL_ATTEMPTS / 10 {
        mounted.redraw();
        fixture.runtime.refresh();
        std::thread::sleep(POLL_INTERVAL);
    }
    mounted.redraw();
    assert_eq!(mounted.startup_events.borrow().len(), 1);
}

#[test]
fn remote_only_profile_does_not_fire_the_startup_event() {
    let fixture = fixture(vec![remote_entry()]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows present", |mounted| mounted.rows_present());
    for _ in 0..POLL_ATTEMPTS / 10 {
        mounted.redraw();
        std::thread::sleep(POLL_INTERVAL);
    }
    assert!(!mounted.rows_loaded());
    assert_eq!(mounted.startup_events.borrow().len(), 0);
}

#[test]
fn mixed_profile_fires_only_after_local_rows_settle() {
    let fixture = fixture(vec![remote_entry(), local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    mounted.redraw();
    assert_eq!(mounted.startup_events.borrow().len(), 0);
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.wait_until("first frame event", |mounted| !mounted.startup_events.borrow().is_empty());
    let local_settled = mounted.dashboard.read_with(&*mounted.cx, |view, _| {
        matches!(view.model().row(PRESENT).map(|row| &row.body), Some(RowBody::Ready(_)))
    });
    assert!(local_settled);
    assert_eq!(mounted.startup_events.borrow().len(), 1);
}
