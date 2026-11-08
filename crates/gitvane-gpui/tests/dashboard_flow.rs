use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod support;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    ATTENTION_FOOTER_SELECTOR, DASHBOARD_RECENTS_COLUMN_SELECTOR, FOOTER_BRANCH_SELECTOR,
    FOOTER_MESSAGES_SELECTOR, FOOTER_SHORTCUTS_SELECTOR, FOOTER_SYNC_SELECTOR,
    FOOTER_WARNING_ICON_SELECTOR, MESSAGE_CLEAR_SELECTOR, MESSAGE_LIST_SELECTOR,
    MESSAGE_TOAST_SELECTOR, RECENTS_EMPTY_SELECTOR, REFRESH_ACTION_SELECTOR, SCOPE_CLEAR_SELECTOR,
    SEARCH_FIELD_SELECTOR, STATUS_BAR_SELECTOR, attention_action_selector, column_label_selector,
    footer_badge_selector, message_copy_selector, message_count_selector, message_dismiss_selector,
    message_entry_selector, message_time_selector, repository_action_selector,
    repository_card_selector, repository_current_selector, repository_menu_selector,
    row_cell_selector, summary_tab_selector, toast_action_selector, unavailable_state_selector,
};
use gitvane_gpui::instrumentation::StartupSink;
use gitvane_gpui::messages::{MessageCentre, MessageSeverity};
use gitvane_gpui::model::RowBody;
use gitvane_gpui::runtime::{DashboardRuntime, OpenFuture, RepositoryActions, RuntimeFuture};
use gitvane_gpui::theme::{
    ACTION_WIDTH_PX, BRANCH_WIDTH_PX, CHANGES_WIDTH_PX, RECENTS_MIN_WIDTH_PX, SYNC_WIDTH_PX,
    TOAST_ERROR_DURATION, TOAST_SUCCESS_DURATION,
};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{BackgroundExecutor, Entity, TestAppContext, VisualTestContext};
use shared_errors::{Error, RemoteConnectError};
use shared_types::recent_repositories::{RecentRemoteRepository, RecentRepositoryEntry};
use shared_types::{BranchRef, RepositoryStatus};
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSource, RetryPolicy,
    RowFailureSource,
};
use workspace_runtime::dashboard_actions::{AttentionActionKind, RecentAction};
use workspace_runtime::dashboard_filter::EmptyReason;
use workspace_runtime::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use workspace_runtime::dashboard_view::ViewFilter;
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};

const PRESENT: &str = "/work/present";
const SECOND_PRESENT: &str = "/work/second-present";
const FIRST_TOAST: u64 = 0;
const SECOND_TOAST: u64 = 1;
const EXTRA_MISSING: &str = "/work/extra-missing";
const VANISHED: &str = "/work/vanished";
const REMOTE: &str = "ssh://builder.test/srv/remote";
const REMOTE_LABEL: &str = "remote";
const POLL_ATTEMPTS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAIN: &str = "main";
const SHA_LENGTH: usize = 40;
const GRANT_TIME: i64 = 1;
const NARROW_WINDOW_WIDTH: f32 = 1280.;
const WIDE_WINDOW_WIDTH: f32 = 1920.;
const WINDOW_HEIGHT: f32 = 800.;
const SINGLE_LINE_MAX_HEIGHT: f32 = 24.;
const CARD_BOUND_TOLERANCE: f32 = 0.5;

struct FakeSource {
    recent: Vec<RecentRepositoryEntry>,
    present: HashSet<String>,
    detached: bool,
    recent_reads: Arc<AtomicUsize>,
    hold_recent: Arc<AtomicBool>,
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
        self.recent_reads.fetch_add(1, Ordering::SeqCst);
        let recent = self.recent.clone();
        let hold = Arc::clone(&self.hold_recent);
        Box::pin(async move {
            while hold.load(Ordering::SeqCst) {
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            Ok(recent)
        })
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
        let detached = self.detached;
        Box::pin(async move {
            Ok(RepositoryStatus {
                head: Some(MAIN.to_owned()),
                head_sha: Some("a".repeat(SHA_LENGTH)),
                detached,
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

#[derive(Default)]
struct FakeActions {
    fail_open: AtomicBool,
    opened: Mutex<Vec<PathBuf>>,
    restored: Mutex<Vec<RecentRepositoryEntry>>,
}

impl FakeActions {
    fn opened(&self) -> Vec<PathBuf> {
        self.opened.lock().expect("opened lock").clone()
    }

    fn restored(&self) -> Vec<RecentRepositoryEntry> {
        self.restored.lock().expect("restored lock").clone()
    }
}

struct SharedActions(Arc<FakeActions>);

impl RepositoryActions for SharedActions {
    fn open(&self, path: PathBuf) -> OpenFuture {
        let actions = Arc::clone(&self.0);
        Box::pin(async move {
            actions.opened.lock().expect("opened lock").push(path.clone());
            if actions.fail_open.load(Ordering::SeqCst) {
                return Err(Error::RepositoryNotFound { path });
            }
            Ok(path)
        })
    }

    fn remove(&self, path: String) -> RuntimeFuture<RecentRepositoryEntry> {
        Box::pin(async move { Ok(local_entry(&path)) })
    }

    fn restore(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<()> {
        let actions = Arc::clone(&self.0);
        Box::pin(async move {
            actions.restored.lock().expect("restored lock").push(entry);
            Ok(())
        })
    }
}

struct Fixture {
    _tokio: Runtime,
    reopener: Arc<HeldReopener>,
    actions: Arc<FakeActions>,
    recent_reads: Arc<AtomicUsize>,
    hold_recent: Arc<AtomicBool>,
    runtime: DashboardRuntime,
}

fn fixture(recent: Vec<RecentRepositoryEntry>) -> Fixture {
    fixture_with(recent, false)
}

fn fixture_with(recent: Vec<RecentRepositoryEntry>, detached: bool) -> Fixture {
    let tokio = Runtime::new().expect("tokio runtime");
    let present = HashSet::from([PRESENT.to_owned(), SECOND_PRESENT.to_owned()]);
    let recent_reads = Arc::new(AtomicUsize::new(0));
    let hold_recent = Arc::new(AtomicBool::new(false));
    let source = Arc::new(FakeSource {
        recent,
        present,
        detached,
        recent_reads: Arc::clone(&recent_reads),
        hold_recent: Arc::clone(&hold_recent),
    });
    let service = DashboardService::new(source, DashboardPolicy::STANDARD);
    let reopener =
        Arc::new(HeldReopener { gate: Semaphore::new(0), connects: AtomicUsize::new(0) });
    let reopen = Arc::new(RemoteReopen::new(
        Arc::clone(&reopener) as Arc<dyn RemoteReopener>,
        RetryPolicy::STANDARD,
    ));
    let actions =
        Arc::new(FakeActions { fail_open: AtomicBool::new(true), ..FakeActions::default() });
    let runtime = DashboardRuntime::new(
        tokio.handle().clone(),
        service,
        reopen,
        Arc::new(SharedActions(Arc::clone(&actions))),
    );
    Fixture { _tokio: tokio, reopener, actions, recent_reads, hold_recent, runtime }
}

struct Mounted<'a> {
    shell: Entity<AppShell>,
    dashboard: Entity<DashboardView>,
    messages: Entity<MessageCentre>,
    cx: &'a mut VisualTestContext,
    startup_events: Rc<RefCell<Vec<Duration>>>,
    executor: BackgroundExecutor,
}

fn mount<'a>(cx: &'a mut TestAppContext, runtime: DashboardRuntime) -> Mounted<'a> {
    let executor = cx.executor();
    executor.allow_parking();
    let startup_events = Rc::new(RefCell::new(Vec::new()));
    let sink_events = Rc::clone(&startup_events);
    let sink: StartupSink = Rc::new(move |elapsed| sink_events.borrow_mut().push(elapsed));
    let parts = support::mount_shell(cx, runtime, sink);
    Mounted {
        shell: parts.shell,
        dashboard: parts.dashboard,
        messages: parts.messages,
        cx: parts.cx,
        startup_events,
        executor,
    }
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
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

    fn row_paths(&mut self) -> Vec<String> {
        self.dashboard.read_with(&*self.cx, |view, _| {
            view.model().rows.iter().map(|row| row.path.clone()).collect()
        })
    }

    fn empty_reason(&mut self) -> Option<EmptyReason> {
        self.dashboard.read_with(&*self.cx, |view, _| view.model().empty)
    }

    fn set_query(&mut self, query: &str) {
        self.dashboard.update(&mut *self.cx, |view, cx| view.set_query(query.to_owned(), cx));
        self.redraw();
    }

    fn bounds(&mut self, selector: String) -> Option<gpui::Bounds<gpui::Pixels>> {
        support::bounds(self.cx, selector)
    }

    fn click(&mut self, selector: String) {
        support::click(self.cx, selector);
    }

    fn footer_trigger_focused(&mut self) -> bool {
        let footer = support::footer(self.cx, &self.shell);
        let focus = footer.read_with(&*self.cx, |footer, _| footer.trigger_focus().clone());
        self.cx.update(|window, _| focus.is_focused(window))
    }

    fn footer_shortcuts_focused(&mut self) -> bool {
        let footer = support::footer(self.cx, &self.shell);
        let focus = footer.read_with(&*self.cx, |footer, _| footer.shortcuts_focus().clone());
        self.cx.update(|window, _| focus.is_focused(window))
    }

    fn push(&mut self, severity: MessageSeverity) {
        self.messages.update(&mut *self.cx, |messages, cx| {
            messages.push_severity(severity, copy::OPEN_FAILED, None, cx)
        });
        self.redraw();
    }

    fn push_message(&mut self, severity: MessageSeverity, summary: &str, detail: &str) {
        self.messages.update(&mut *self.cx, |messages, cx| {
            messages.push_severity(severity, summary.to_owned(), Some(detail.to_owned()), cx)
        });
        self.redraw();
    }

    fn message_ids(&mut self) -> Vec<u64> {
        self.messages.read_with(&*self.cx, |messages, _| {
            messages.entries().iter().map(|entry| entry.id).collect()
        })
    }

    fn row_failure(&mut self, path: &str) -> Option<RowFailureSource> {
        self.dashboard
            .read_with(&*self.cx, |view, _| view.model().row(path).and_then(|row| row.failure))
    }

    fn toast_summaries(&mut self) -> Vec<String> {
        self.messages.read_with(&*self.cx, |messages, _| {
            messages.toast_summaries().iter().map(|summary| summary.to_string()).collect()
        })
    }

    fn message_summaries(&mut self) -> Vec<String> {
        self.messages.read_with(&*self.cx, |messages, _| {
            messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
        })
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
    let card = mounted.bounds(repository_card_selector(PRESENT));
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
    assert!(mounted.bounds(unavailable_state_selector(VANISHED)).is_some());
    assert!(mounted.bounds(unavailable_state_selector(PRESENT)).is_none());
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
    assert!(mounted.bounds(MESSAGE_TOAST_SELECTOR.to_owned()).is_some());
    assert!(mounted.bounds(message_entry_selector(entries[0].id)).is_none());
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    assert!(mounted.bounds(message_entry_selector(entries[0].id)).is_some());
    let inline_failure =
        mounted.dashboard.read_with(&*mounted.cx, |view, _| view.model().recent_failure.clone());
    assert_eq!(inline_failure, None);
    assert!(mounted.bounds(unavailable_state_selector(VANISHED)).is_none());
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
        .read_with(&*mounted.cx, |view, _| view.model().row(REMOTE).map(|row| row.actions.primary));
    assert_eq!(action, Some(RecentAction::ReopenRemote));
    let button = mounted.bounds(repository_action_selector(REMOTE, RecentAction::ReopenRemote));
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

#[test]
fn every_rendered_row_action_has_a_button() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED), remote_entry()]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    let row_count = mounted.dashboard.read_with(&*mounted.cx, |view, _| view.model().rows.len());
    assert!(row_count > 0);
    let actions: Vec<(String, RecentAction)> =
        mounted.dashboard.read_with(&*mounted.cx, |view, _| {
            view.model()
                .rows
                .iter()
                .flat_map(|row| row.actions.all().map(|action| (row.path.clone(), action)))
                .collect()
        });
    assert_eq!(actions.len(), row_count * 2);
    for (path, action) in actions.iter().filter(|(_, action)| *action != RecentAction::Remove) {
        assert!(mounted.bounds(repository_action_selector(path, *action)).is_some());
    }
    for (path, _) in actions.iter().filter(|(_, action)| *action == RecentAction::Remove) {
        assert!(mounted.bounds(repository_action_selector(path, RecentAction::Remove)).is_none());
        mounted.click(repository_menu_selector(path));
        assert!(mounted.bounds(repository_action_selector(path, RecentAction::Remove)).is_some());
        mounted.click(repository_menu_selector(path));
        assert!(mounted.bounds(repository_action_selector(path, RecentAction::Remove)).is_none());
    }
    let primaries = mounted.dashboard.read_with(&*mounted.cx, |view, _| {
        [PRESENT, VANISHED, REMOTE]
            .map(|path| view.model().row(path).map(|row| row.actions.primary))
    });
    assert_eq!(
        primaries,
        [Some(RecentAction::Open), Some(RecentAction::Regrant), Some(RecentAction::ReopenRemote)]
    );
}

#[test]
fn regrant_click_opens_through_the_runtime_and_sets_then_clears_the_row_failure() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.click(repository_action_selector(VANISHED, RecentAction::Regrant));
    mounted.wait_until("row failure", |mounted| mounted.row_failure(VANISHED).is_some());
    assert_eq!(fixture.actions.opened(), vec![PathBuf::from(VANISHED)]);
    assert_eq!(mounted.row_failure(VANISHED), Some(RowFailureSource::Open));
    assert_eq!(mounted.message_summaries(), vec![copy::OPEN_FAILED.to_owned()]);
    assert!(mounted.bounds(unavailable_state_selector(VANISHED)).is_some());
    fixture.actions.fail_open.store(false, Ordering::SeqCst);
    mounted.click(repository_action_selector(VANISHED, RecentAction::Regrant));
    mounted.wait_until("row failure cleared", |mounted| mounted.row_failure(VANISHED).is_none());
    assert_eq!(fixture.actions.opened().len(), 2);
}

#[test]
fn refresh_click_reads_the_recent_list_again() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.wait_until("refresh settled", |mounted| {
        mounted.dashboard.read_with(&*mounted.cx, |view, _| !view.model().refreshing)
    });
    let before = fixture.recent_reads.load(Ordering::SeqCst);
    assert!(before > 0);
    mounted.click(REFRESH_ACTION_SELECTOR.to_owned());
    mounted.wait_until("another recent read", |_| {
        fixture.recent_reads.load(Ordering::SeqCst) > before
    });
}

#[test]
fn remove_then_undo_restores_the_removed_entry() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert!(mounted.bounds(toast_action_selector(FIRST_TOAST)).is_none());
    mounted.click(repository_menu_selector(PRESENT));
    mounted.click(repository_action_selector(PRESENT, RecentAction::Remove));
    mounted.wait_until("undo action on the toast", |mounted| {
        mounted.bounds(toast_action_selector(FIRST_TOAST)).is_some()
    });
    assert_eq!(mounted.toast_summaries(), vec![copy::REMOVED_FROM_RECENTS.to_owned()]);
    assert!(mounted.message_summaries().is_empty());
    mounted.click(toast_action_selector(FIRST_TOAST));
    mounted.wait_until("entry restored", |_| fixture.actions.restored().len() == 1);
    let restored = fixture.actions.restored();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].path, PRESENT);
    assert!(mounted.message_summaries().is_empty());
    assert!(mounted.toast_summaries().is_empty());
}

#[test]
fn undo_on_the_first_toast_restores_the_first_removed_entry_only() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.click(repository_menu_selector(PRESENT));
    mounted.click(repository_action_selector(PRESENT, RecentAction::Remove));
    mounted.wait_until("first undo toast", |mounted| {
        mounted.bounds(toast_action_selector(FIRST_TOAST)).is_some()
    });
    mounted.click(repository_menu_selector(SECOND_PRESENT));
    mounted.click(repository_action_selector(SECOND_PRESENT, RecentAction::Remove));
    mounted.wait_until("second undo toast", |mounted| {
        mounted.bounds(toast_action_selector(SECOND_TOAST)).is_some()
    });
    mounted.click(toast_action_selector(FIRST_TOAST));
    mounted.wait_until("first entry restored", |_| fixture.actions.restored().len() == 1);
    let restored = fixture.actions.restored();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].path, PRESENT);
    mounted.redraw();
    assert!(mounted.bounds(toast_action_selector(FIRST_TOAST)).is_none());
    assert!(mounted.bounds(toast_action_selector(SECOND_TOAST)).is_some());
}

#[test]
fn removed_toast_expires_and_survives_a_later_failure_until_then() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.click(repository_menu_selector(PRESENT));
    mounted.click(repository_action_selector(PRESENT, RecentAction::Remove));
    mounted.wait_until("undo action on the toast", |mounted| {
        mounted.bounds(toast_action_selector(FIRST_TOAST)).is_some()
    });
    mounted
        .messages
        .update(&mut *mounted.cx, |messages, cx| messages.push(copy::OPEN_FAILED, None, cx));
    mounted.redraw();
    assert_eq!(
        mounted.toast_summaries(),
        vec![copy::REMOVED_FROM_RECENTS.to_owned(), copy::OPEN_FAILED.to_owned()]
    );
    assert!(mounted.bounds(toast_action_selector(FIRST_TOAST)).is_some());
    mounted.executor.advance_clock(TOAST_SUCCESS_DURATION);
    mounted.redraw();
    assert_eq!(mounted.toast_summaries(), vec![copy::OPEN_FAILED.to_owned()]);
    assert!(mounted.bounds(toast_action_selector(FIRST_TOAST)).is_none());
    mounted.executor.advance_clock(TOAST_ERROR_DURATION);
    mounted.redraw();
    assert!(mounted.toast_summaries().is_empty());
}

#[test]
fn attention_click_dispatches_by_kind_and_reports_an_attention_failure() {
    let fixture = fixture_with(vec![local_entry(PRESENT)], true);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("attention item", |mounted| {
        mounted.dashboard.read_with(&*mounted.cx, |view, _| !view.model().groups.is_empty())
    });
    let kinds: Vec<AttentionActionKind> = mounted.dashboard.read_with(&*mounted.cx, |view, _| {
        view.model()
            .groups
            .iter()
            .flat_map(|group| group.items.iter().map(|item| item.kind))
            .collect()
    });
    assert_eq!(kinds, vec![AttentionActionKind::Branches]);
    mounted.click(attention_action_selector(PRESENT));
    mounted.wait_until("attention failure", |mounted| mounted.row_failure(PRESENT).is_some());
    assert_eq!(fixture.actions.opened(), vec![PathBuf::from(PRESENT)]);
    assert_eq!(mounted.row_failure(PRESENT), Some(RowFailureSource::Attention));
    assert_eq!(mounted.message_summaries(), vec![copy::ATTENTION_OPEN_FAILED.to_owned()]);
}

#[test]
fn search_scope_and_tabs_narrow_the_recent_list() {
    let fixture =
        fixture(vec![local_entry(PRESENT), local_entry(VANISHED), local_entry(EXTRA_MISSING)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert_eq!(mounted.row_paths(), vec![PRESENT, VANISHED, EXTRA_MISSING]);
    assert!(mounted.bounds(SEARCH_FIELD_SELECTOR.to_owned()).is_some());
    mounted.set_query("no-such-repository");
    assert!(mounted.row_paths().is_empty());
    assert!(mounted.bounds(RECENTS_EMPTY_SELECTOR.to_owned()).is_some());
    assert_eq!(mounted.empty_reason(), Some(EmptyReason::NoMatches));
    mounted.set_query("EXTRA");
    assert_eq!(mounted.row_paths(), vec![EXTRA_MISSING]);
    mounted.set_query("");
    mounted.click(ATTENTION_FOOTER_SELECTOR.to_owned());
    mounted.wait_until("status issue scope", |mounted| {
        mounted.row_paths() == vec![VANISHED, EXTRA_MISSING]
    });
    mounted.click(SCOPE_CLEAR_SELECTOR.to_owned());
    mounted.wait_until("scope cleared", |mounted| mounted.row_paths().len() == 3);
    mounted.click(summary_tab_selector(ViewFilter::Attention));
    mounted.wait_until("attention view settled", |mounted| {
        mounted.row_paths() == vec![VANISHED, EXTRA_MISSING]
    });
    assert!(mounted.bounds(attention_action_selector(VANISHED)).is_some());
    assert!(mounted.bounds(attention_action_selector(EXTRA_MISSING)).is_some());
    assert!(mounted.bounds(SCOPE_CLEAR_SELECTOR.to_owned()).is_some());
}

#[test]
fn opened_repository_is_current_sorts_first_and_offers_resume() {
    let fixture = fixture(vec![local_entry(SECOND_PRESENT), local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert_eq!(mounted.row_paths(), vec![SECOND_PRESENT, PRESENT]);
    assert!(mounted.bounds(repository_current_selector(PRESENT)).is_none());
    assert!(mounted.bounds(repository_action_selector(PRESENT, RecentAction::Resume)).is_none());
    fixture.actions.fail_open.store(false, Ordering::SeqCst);
    mounted.click(repository_action_selector(PRESENT, RecentAction::Open));
    mounted.wait_until("current row first", |mounted| {
        mounted.row_paths() == vec![PRESENT, SECOND_PRESENT]
    });
    assert!(mounted.bounds(repository_current_selector(PRESENT)).is_some());
    assert!(mounted.bounds(repository_action_selector(PRESENT, RecentAction::Resume)).is_some());
    assert!(mounted.bounds(repository_action_selector(PRESENT, RecentAction::Open)).is_none());
    assert!(mounted.bounds(repository_current_selector(SECOND_PRESENT)).is_none());
    assert!(
        mounted.bounds(repository_action_selector(SECOND_PRESENT, RecentAction::Open)).is_some()
    );
    mounted.click(repository_action_selector(PRESENT, RecentAction::Resume));
    mounted.wait_until("resume opens", |_| fixture.actions.opened().len() == 2);
    assert_eq!(fixture.actions.opened(), vec![PathBuf::from(PRESENT), PathBuf::from(PRESENT)]);
}

#[test]
fn attention_footer_sets_the_scope_instead_of_toggling() {
    let fixture =
        fixture(vec![local_entry(PRESENT), local_entry(VANISHED), local_entry(EXTRA_MISSING)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.click(ATTENTION_FOOTER_SELECTOR.to_owned());
    mounted.wait_until("status issue scope", |mounted| {
        mounted.row_paths() == vec![VANISHED, EXTRA_MISSING]
    });
    mounted.click(ATTENTION_FOOTER_SELECTOR.to_owned());
    mounted.redraw();
    let narrowed = mounted.row_paths();
    assert_eq!(narrowed, vec![VANISHED, EXTRA_MISSING]);
    assert!(!narrowed.is_empty());
    assert!(mounted.bounds(SCOPE_CLEAR_SELECTOR.to_owned()).is_some());
}

#[test]
fn open_menu_is_dropped_when_its_row_is_filtered_out() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.click(repository_menu_selector(PRESENT));
    mounted.redraw();
    assert!(mounted.bounds(repository_action_selector(PRESENT, RecentAction::Remove)).is_some());
    mounted.set_query("vanished");
    assert_eq!(mounted.row_paths(), vec![VANISHED]);
    mounted.set_query("");
    assert_eq!(mounted.row_paths(), vec![PRESENT, VANISHED]);
    assert!(mounted.bounds(repository_action_selector(PRESENT, RecentAction::Remove)).is_none());
}

#[test]
fn attention_footer_is_hidden_while_the_snapshot_is_checking() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.wait_until("refresh settled", |mounted| {
        mounted.dashboard.read_with(&*mounted.cx, |view, _| !view.model().refreshing)
    });
    assert!(mounted.bounds(ATTENTION_FOOTER_SELECTOR.to_owned()).is_some());
    fixture.hold_recent.store(true, Ordering::SeqCst);
    mounted.click(REFRESH_ACTION_SELECTOR.to_owned());
    mounted.wait_until("refreshing", |mounted| {
        mounted.dashboard.read_with(&*mounted.cx, |view, _| view.model().refreshing)
    });
    let unavailable_groups = mounted.dashboard.read_with(&*mounted.cx, |view, _| {
        view.model().groups.iter().map(|group| group.items.len()).sum::<usize>()
    });
    assert!(unavailable_groups > 0);
    assert!(mounted.bounds(ATTENTION_FOOTER_SELECTOR.to_owned()).is_none());
    fixture.hold_recent.store(false, Ordering::SeqCst);
    mounted.wait_until("footer back", |mounted| {
        mounted.bounds(ATTENTION_FOOTER_SELECTOR.to_owned()).is_some()
    });
}

#[test]
fn footer_badge_tracks_unread_messages_and_clears_when_the_list_opens() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    mounted.redraw();
    assert!(mounted.bounds(STATUS_BAR_SELECTOR.to_owned()).is_some());
    assert!(mounted.bounds(FOOTER_SHORTCUTS_SELECTOR.to_owned()).is_some());
    assert!(mounted.bounds(footer_badge_selector(MessageSeverity::Error)).is_none());
    mounted
        .messages
        .update(&mut *mounted.cx, |messages, cx| messages.push(copy::OPEN_FAILED, None, cx));
    mounted.redraw();
    assert_eq!(mounted.message_summaries().len(), 1);
    assert!(mounted.bounds(footer_badge_selector(MessageSeverity::Error)).is_some());
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.redraw();
    assert!(mounted.bounds(footer_badge_selector(MessageSeverity::Error)).is_none());
}

#[test]
fn footer_branch_chip_is_hidden_until_a_repository_is_open() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert_eq!(mounted.row_paths().len(), 1);
    assert!(mounted.bounds(FOOTER_BRANCH_SELECTOR.to_owned()).is_none());
    assert!(mounted.bounds(FOOTER_SYNC_SELECTOR.to_owned()).is_none());
    fixture.actions.fail_open.store(false, Ordering::SeqCst);
    mounted.click(repository_action_selector(PRESENT, RecentAction::Open));
    mounted.wait_until("branch chip", |mounted| {
        mounted.bounds(FOOTER_BRANCH_SELECTOR.to_owned()).is_some()
    });
    assert!(mounted.bounds(FOOTER_SYNC_SELECTOR.to_owned()).is_some());
}

#[test]
fn footer_badges_split_unread_by_severity() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    mounted.redraw();
    assert!(mounted.bounds(FOOTER_WARNING_ICON_SELECTOR.to_owned()).is_some());
    let hidden = MessageSeverity::ALL
        .iter()
        .filter(|severity| mounted.bounds(footer_badge_selector(**severity)).is_none())
        .count();
    assert!(hidden > 0);
    assert_eq!(hidden, MessageSeverity::ALL.len());
    mounted.push(MessageSeverity::Warning);
    assert!(mounted.bounds(footer_badge_selector(MessageSeverity::Warning)).is_some());
    assert!(mounted.bounds(footer_badge_selector(MessageSeverity::Error)).is_none());
    mounted.push(MessageSeverity::Info);
    mounted.push(MessageSeverity::Error);
    let shown = MessageSeverity::ALL
        .iter()
        .filter(|severity| mounted.bounds(footer_badge_selector(**severity)).is_some())
        .count();
    assert!(shown > 0);
    assert_eq!(shown, MessageSeverity::ALL.len());
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.redraw();
    for severity in MessageSeverity::ALL {
        assert!(mounted.bounds(footer_badge_selector(severity)).is_none());
    }
    mounted.push(MessageSeverity::Info);
    assert!(mounted.bounds(footer_badge_selector(MessageSeverity::Info)).is_none());
}

#[test]
fn message_popover_floats_closes_on_escape_and_outside_click_and_returns_focus() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.push(MessageSeverity::Error);
    let content = mounted.bounds(DASHBOARD_RECENTS_COLUMN_SELECTOR.to_owned());
    assert!(content.is_some());
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.redraw();
    assert!(mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned()).is_some());
    assert_eq!(mounted.bounds(DASHBOARD_RECENTS_COLUMN_SELECTOR.to_owned()), content);
    mounted.cx.simulate_keystrokes("escape");
    mounted.redraw();
    assert!(mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned()).is_none());
    assert!(mounted.footer_trigger_focused());
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.redraw();
    assert!(mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned()).is_some());
    mounted.click(FOOTER_SHORTCUTS_SELECTOR.to_owned());
    mounted.redraw();
    assert!(mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned()).is_none());
    assert!(mounted.footer_shortcuts_focused());
    assert!(!mounted.footer_trigger_focused());
    mounted.cx.simulate_keystrokes("escape");
    mounted.redraw();
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.redraw();
    assert!(mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned()).is_none());
}

#[test]
fn message_list_groups_dismisses_copies_and_clears() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.push_message(MessageSeverity::Error, copy::OPEN_FAILED, "first detail");
    mounted.push_message(MessageSeverity::Error, copy::OPEN_FAILED, "first detail");
    mounted.push_message(MessageSeverity::Warning, copy::RECENT_FAILED, "second detail");
    let ids = mounted.message_ids();
    assert_eq!(ids.len(), 3);
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.redraw();
    let (grouped_head, grouped_member, single) = (ids[1], ids[0], ids[2]);
    assert!(mounted.bounds(message_entry_selector(grouped_head)).is_some());
    assert!(mounted.bounds(message_entry_selector(single)).is_some());
    assert!(mounted.bounds(message_entry_selector(grouped_member)).is_none());
    assert!(mounted.bounds(message_count_selector(grouped_head)).is_some());
    assert!(mounted.bounds(message_count_selector(single)).is_none());
    assert!(mounted.bounds(message_time_selector(grouped_head)).is_some());
    assert!(mounted.bounds(MESSAGE_CLEAR_SELECTOR.to_owned()).is_some());
    mounted.click(message_copy_selector(grouped_head));
    let copied = mounted.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("first detail"));
    mounted.click(message_dismiss_selector(grouped_head));
    mounted.redraw();
    assert_eq!(mounted.message_ids(), [single]);
    assert!(mounted.bounds(message_entry_selector(grouped_head)).is_none());
    assert!(mounted.bounds(message_entry_selector(single)).is_some());
    mounted.click(MESSAGE_CLEAR_SELECTOR.to_owned());
    mounted.redraw();
    assert!(mounted.message_ids().is_empty());
    assert!(mounted.bounds(message_entry_selector(single)).is_none());
    assert!(mounted.bounds(MESSAGE_CLEAR_SELECTOR.to_owned()).is_none());
    assert!(mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned()).is_some());
}

#[test]
fn message_popover_stays_inside_a_narrow_window() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.push(MessageSeverity::Error);
    let widths = [gpui::px(560.), gpui::px(700.), gpui::px(1000.)];
    let mut verified = 0;
    for width in widths {
        mounted.cx.simulate_resize(gpui::size(width, gpui::px(600.)));
        mounted.redraw();
        if mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned()).is_none() {
            mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
            mounted.redraw();
        }
        let panel = mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned());
        assert!(panel.is_some());
        if let Some(panel) = panel {
            assert!(panel.left() >= gpui::px(0.));
            assert!(panel.right() <= width);
            assert!(panel.top() >= gpui::px(0.));
            assert!(panel.bottom() <= gpui::px(600.));
            verified += 1;
        }
    }
    assert!(verified > 0);
    assert_eq!(verified, widths.len());
}

const TABLE_LABELS: [&str; 5] = [
    copy::COLUMN_REPOSITORY,
    copy::COLUMN_BRANCH,
    copy::COLUMN_CHANGES,
    copy::COLUMN_SYNC,
    copy::COLUMN_ACTION,
];
const DATA_LABELS: [&str; 3] = [copy::COLUMN_BRANCH, copy::COLUMN_CHANGES, copy::COLUMN_SYNC];
const MID_RANGE_WIDTHS: [f32; 4] = [900., 1000., 1100., 1239.];

fn mount_table<'a>(cx: &'a mut TestAppContext, fixture: &Fixture, width: f32) -> Mounted<'a> {
    let mut mounted = mount(cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(WINDOW_HEIGHT)));
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.redraw();
    mounted
}

fn assert_table_fits(mounted: &mut Mounted<'_>) {
    let card = mounted.bounds(DASHBOARD_RECENTS_COLUMN_SELECTOR.to_owned());
    assert!(card.is_some());
    let Some(card) = card else { return };
    assert!(card.size.width >= gpui::px(RECENTS_MIN_WIDTH_PX));
    let tolerance = gpui::px(CARD_BOUND_TOLERANCE);
    let mut measured = 0;
    let mut selectors: Vec<String> =
        TABLE_LABELS.iter().map(|label| column_label_selector(label)).collect();
    selectors.extend([
        repository_action_selector(PRESENT, RecentAction::Open),
        repository_menu_selector(PRESENT),
        repository_menu_selector(VANISHED),
    ]);
    for selector in &selectors {
        let found = mounted.bounds(selector.clone());
        assert!(found.is_some(), "no element for {selector}");
        if let Some(found) = found {
            assert!(found.left() >= card.left(), "{selector} left of card");
            assert!(found.right() <= card.right() + tolerance, "{selector} clips");
            measured += 1;
        }
    }
    assert_eq!(measured, selectors.len());
    let wrapped = selectors.iter().take(TABLE_LABELS.len()).any(|selector| {
        mounted
            .bounds(selector.clone())
            .is_some_and(|b| b.size.height > gpui::px(SINGLE_LINE_MAX_HEIGHT))
    });
    assert!(!wrapped, "a header wrapped");
    let branch_left = mounted.bounds(column_label_selector(copy::COLUMN_BRANCH)).map(|b| b.left());
    let span = mounted.bounds(unavailable_state_selector(VANISHED));
    assert!(span.is_some());
    assert_eq!(span.map(|b| b.left()), branch_left);
    assert!(mounted.bounds(repository_card_selector(VANISHED)).is_some());
}

#[test]
fn recents_table_fits_the_card_at_1280() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount_table(&mut cx, &fixture, NARROW_WINDOW_WIDTH);
    assert_table_fits(&mut mounted);
}

#[test]
fn recents_table_fits_the_card_between_900_and_1239() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount_table(&mut cx, &fixture, MID_RANGE_WIDTHS[0]);
    for width in MID_RANGE_WIDTHS {
        mounted.cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(WINDOW_HEIGHT)));
        mounted.redraw();
        assert_table_fits(&mut mounted);
    }
}

#[test]
fn recents_table_cells_keep_full_width_and_one_line_at_1920() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount_table(&mut cx, &fixture, WIDE_WINDOW_WIDTH);
    let widths = [BRANCH_WIDTH_PX, CHANGES_WIDTH_PX, SYNC_WIDTH_PX];
    let mut measured = 0;
    for (label, width) in DATA_LABELS.into_iter().zip(widths) {
        let cell = mounted.bounds(row_cell_selector(PRESENT, label));
        assert!(cell.is_some(), "no row cell for {label}");
        if let Some(cell) = cell {
            assert!(cell.size.width >= gpui::px(width), "{label} narrowed");
            assert!(cell.size.height <= gpui::px(SINGLE_LINE_MAX_HEIGHT), "{label} wrapped");
            measured += 1;
        }
    }
    assert_eq!(measured, DATA_LABELS.len());
    let action = mounted.bounds(column_label_selector(copy::COLUMN_ACTION));
    assert!(action.is_some_and(|b| b.size.width >= gpui::px(ACTION_WIDTH_PX)));
}
