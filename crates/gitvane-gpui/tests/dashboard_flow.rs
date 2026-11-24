use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod click_support;
mod shell_support;
mod support;

use gitvane_core::pr_fact_refresh::{PrFactRefreshEvent, PrFactRefreshOutcome};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    ATTENTION_CLEAR_SELECTOR, ATTENTION_FOOTER_SELECTOR, CONSENT_APPROVE_SELECTOR,
    CONSENT_DECLINE_SELECTOR, DASHBOARD_ASIDE_COLUMN_SELECTOR, DASHBOARD_RECENTS_COLUMN_SELECTOR,
    FOOTER_BRANCH_SELECTOR, FOOTER_CHANGES_SELECTOR, FOOTER_DETACHED_SELECTOR,
    FOOTER_MESSAGES_SELECTOR, FOOTER_SHORTCUTS_SELECTOR, FOOTER_SYNC_SELECTOR,
    FOOTER_UNAVAILABLE_SELECTOR, FOOTER_WARNING_ICON_SELECTOR, MESSAGE_CLEAR_SELECTOR,
    MESSAGE_EMPTY_SELECTOR, MESSAGE_LIST_SELECTOR, MESSAGE_TOAST_SELECTOR, NAV_BACK_ID,
    NAV_FORWARD_ID, RECENTS_EMPTY_SELECTOR, RECENTS_HEADER_SELECTOR, REFRESH_ACTION_SELECTOR,
    SCOPE_CLEAR_SELECTOR, SEARCH_FIELD_SELECTOR, SOURCE_OPEN_ID, STATUS_BAR_SELECTOR,
    TAB_DASHBOARD_ID, TAB_MENU_ID, TAB_RESTORING_BODY_ID, TAB_UNAVAILABLE_BODY_ID, WINDOW_CLOSE_ID,
    WINDOW_MAXIMIZE_ID, WINDOW_MINIMIZE_ID, attention_action_selector, column_label_selector,
    consent_detail_selector, footer_badge_selector, message_copy_selector, message_count_selector,
    message_dismiss_selector, message_entry_selector, message_time_selector,
    repository_action_selector, repository_card_selector, repository_current_selector,
    repository_menu_selector, row_cell_selector, summary_tab_selector, tab_close_id,
    tab_local_selector, tab_menu_repository_id, tab_remote_host_selector, tab_repository_id,
    tab_restoring_selector, tab_unavailable_selector, toast_action_selector,
    unavailable_state_selector,
};
use gitvane_gpui::instrumentation::StartupSink;
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::{MessageCentre, MessageKey, MessageKind, MessageSeverity};
use gitvane_gpui::model::{AttentionState, RemoteHealth, RowBody, TabStatus, WindowControlAction};
use gitvane_gpui::molecules::{
    TabRepository, WindowControlHandler, WorkspaceTab, window_controls, workspace_tab,
};
use gitvane_gpui::organisms::consent_dialog;
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::{
    DashboardRuntime, OpenFuture, RepositoryActions, RepositoryRuntime, RuntimeFuture,
};
use gitvane_gpui::theme::{self, TOAST_ERROR_DURATION, TOAST_SUCCESS_DURATION};
use gitvane_gpui::views::{
    AppShell, ConsentDialog, ConsentOutcome, DashboardView, PullRequestPanel, StatusFooter,
};
use gpui::{
    AppContext, BackgroundExecutor, ClickEvent, Context, Decorations, Entity, IntoElement,
    Modifiers, MouseButton, ParentElement, Render, Styled, TestAppContext, Tiling,
    VisualTestContext, Window, div,
};
use shared_errors::{Error, RemoteConnectError};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryEntry, RecentRepositoryProfile,
};
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
use shared_types::{
    BranchRef, RefKind, RepositoryStatus, WorkspaceReview, WorkspaceSession,
    WorkspaceTab as SessionTab,
};
use shell_support::RepositoryParts;
use store::SqlStore;
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSource, RetryPolicy,
    RowFailureSource,
};
use workspace_runtime::dashboard_actions::{AttentionActionKind, RecentAction};
use workspace_runtime::dashboard_filter::{EmptyReason, RecentScope};
use workspace_runtime::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::dashboard_view::ViewFilter;
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};
use workspace_runtime::operational_settings::update_app_settings;

const CONSENT_HOST: &str = "builder.test";
const CONSENT_USER: &str = "deploy";
const CONSENT_SSH_PORT: u16 = 22;
const CONSENT_PROXY_COMMAND_VALUE: &str = "nc -X 5 proxy.test %h %p";
const CONSENT_PROXY_JUMP_VALUE: &str = "jump.test";
const CONSENT_BINARY_VERSION: &str = "0.1.0";
const CONSENT_ARTIFACT_BYTES: u64 = 4096;
const SHA256_HEX_LENGTH: usize = 64;
const PROVIDER_ACCOUNT: &str = "account-1";
const SYNC_ERROR_CODE: &str = "rate_limited";
const NON_REMOTE_CONSENT_PATH: &str = "/work/not-remote";
const UNBOUND_KEYSTROKE: &str = "ctrl-j";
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
const LONG_BRANCH: &str = "feature/a-very-long-branch-name-that-cannot-fit-the-branch-column";
const SHA_LENGTH: usize = 40;
const GRANT_TIME: i64 = 1;
const TABLE_WINDOW_WIDTHS: [f32; 4] = [900., 1100., 1280., 1920.];
const WINDOW_HEIGHT: f32 = 800.;
const ONE_LINE_FROM_WIDTH: f32 = 1280.;
const TEXT_SM_REMS: f32 = 0.875;
const UPSTREAM: &str = "origin/main";
const SYNC_AHEAD: u32 = 154;
const SYNC_BEHIND: u32 = 344;
const CARD_BOUND_TOLERANCE: f32 = 0.5;

type RecentList = Arc<Mutex<Vec<RecentRepositoryEntry>>>;

struct FakeSource {
    recent: RecentList,
    present: HashSet<String>,
    head: HeadShape,
    recent_reads: Arc<AtomicUsize>,
    hold_recent: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq)]
enum HeadShape {
    Attached,
    Detached,
    Diverged,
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
            live_endpoint: None,
        }),
    }
}

impl DashboardSource for FakeSource {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>> {
        self.recent_reads.fetch_add(1, Ordering::SeqCst);
        let recent = self.recent.lock().expect("recent lock").clone();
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

    fn invalidate_reads(&self) {}

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        let present = self.present.contains(&path);
        Box::pin(async move { Ok(present) })
    }

    fn status(&self, _path: String) -> DashboardFuture<'_, RepositoryStatus> {
        let shape = self.head;
        let detached = shape == HeadShape::Detached;
        Box::pin(async move {
            Ok(RepositoryStatus {
                head: (!detached).then(|| LONG_BRANCH.to_owned()),
                head_sha: Some("a".repeat(SHA_LENGTH)),
                detached,
                merge_state: None,
                entries: Vec::new(),
            })
        })
    }

    fn operations(&self, _path: String) -> DashboardFuture<'_, git_engine::InProgressOperations> {
        Box::pin(async move { Ok(git_engine::InProgressOperations::default()) })
    }

    fn branches(&self, _path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        let diverged = self.head == HeadShape::Diverged;
        Box::pin(async move {
            Ok(diverged
                .then(|| BranchRef {
                    name: LONG_BRANCH.to_owned(),
                    full_name: format!("refs/heads/{LONG_BRANCH}"),
                    kind: RefKind::LocalBranch,
                    remote_name: None,
                    target_sha: "a".repeat(SHA_LENGTH),
                    is_head: true,
                    upstream: Some(UPSTREAM.to_owned()),
                    ahead: SYNC_AHEAD,
                    behind: SYNC_BEHIND,
                })
                .into_iter()
                .collect())
        })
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

struct FakeActions {
    fail_open: AtomicBool,
    opened: Mutex<Vec<PathBuf>>,
    restored: Mutex<Vec<RecentRepositoryEntry>>,
    recent: RecentList,
    service: DashboardService,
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
        let actions = Arc::clone(&self.0);
        Box::pin(async move {
            let removed = {
                let mut recent = actions.recent.lock().expect("recent lock");
                let position = recent
                    .iter()
                    .position(|entry| entry.path == path)
                    .ok_or_else(|| Error::RepositoryNotFound { path: PathBuf::from(&path) })?;
                recent.remove(position)
            };
            actions.service.refresh().await;
            Ok(removed)
        })
    }

    fn restore(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<()> {
        let actions = Arc::clone(&self.0);
        Box::pin(async move {
            actions.restored.lock().expect("restored lock").push(entry.clone());
            actions.recent.lock().expect("recent lock").push(entry);
            actions.service.refresh().await;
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
    fixture_with(recent, HeadShape::Attached)
}

fn fixture_with(recent: Vec<RecentRepositoryEntry>, head: HeadShape) -> Fixture {
    let tokio = Runtime::new().expect("tokio runtime");
    let present = HashSet::from([PRESENT.to_owned(), SECOND_PRESENT.to_owned()]);
    let recent_reads = Arc::new(AtomicUsize::new(0));
    let hold_recent = Arc::new(AtomicBool::new(false));
    let recent = Arc::new(Mutex::new(recent));
    let source = Arc::new(FakeSource {
        recent: Arc::clone(&recent),
        present,
        head,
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
    let actions = Arc::new(FakeActions {
        fail_open: AtomicBool::new(true),
        opened: Mutex::new(Vec::new()),
        restored: Mutex::new(Vec::new()),
        recent,
        service: service.clone(),
    });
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
    store: Option<Arc<SqlStore>>,
    cx: &'a mut VisualTestContext,
    startup_events: Rc<RefCell<Vec<Duration>>>,
    executor: BackgroundExecutor,
}

fn mount<'a>(cx: &'a mut TestAppContext, runtime: DashboardRuntime) -> Mounted<'a> {
    mount_with_repository(cx, runtime, None)
}

fn dashboard_session(fixture: &Fixture, store: &Arc<SqlStore>) -> Arc<DashboardSession> {
    let session = fixture
        ._tokio
        .block_on(async {
            DashboardSession::open(
                Arc::clone(store),
                RecentRepositoryProfile::Development,
                Arc::new(UnsupportedRemoteReopener),
            )
        })
        .expect("dashboard session");
    Arc::new(session)
}

fn repository_parts(fixture: &Fixture, store: Arc<SqlStore>, data: &Path) -> RepositoryParts {
    repository_parts_on(fixture, fixture._tokio.handle().clone(), store, data)
}

fn repository_parts_on(
    fixture: &Fixture,
    handle: tokio::runtime::Handle,
    store: Arc<SqlStore>,
    data: &Path,
) -> RepositoryParts {
    let environment = ProviderEnvironment::from_store(Arc::clone(&store)).expect("environment");
    let backend = ManagedBackend::new(
        fixture._tokio.handle().clone(),
        Arc::clone(&store),
        Arc::clone(environment.provider()),
        data.to_path_buf(),
    );
    let session = dashboard_session(fixture, &store);
    let runtime = RepositoryRuntime::new(handle, session);
    RepositoryParts { runtime, store, backend }
}

fn repository_runtime(fixture: &Fixture, data: &Path) -> RepositoryParts {
    let store = Arc::new(store::open_app_sql_store(data).expect("app store"));
    repository_parts(fixture, store, data)
}

fn mount_with_repository<'a>(
    cx: &'a mut TestAppContext,
    runtime: DashboardRuntime,
    repository: Option<RepositoryParts>,
) -> Mounted<'a> {
    let executor = cx.executor();
    executor.allow_parking();
    let startup_events = Rc::new(RefCell::new(Vec::new()));
    let sink_events = Rc::clone(&startup_events);
    let sink: StartupSink = Rc::new(move |elapsed| sink_events.borrow_mut().push(elapsed));
    let store = repository.as_ref().map(|parts| Arc::clone(&parts.store));
    let parts = shell_support::mount_shell(cx, runtime, sink, repository);
    Mounted {
        shell: parts.shell,
        dashboard: parts.dashboard,
        messages: parts.messages,
        store,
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

    fn open_repository_tab(&mut self, fixture: &Fixture) {
        fixture.runtime.activate();
        self.wait_until("rows loaded", |mounted| mounted.rows_loaded());
        fixture.actions.fail_open.store(false, Ordering::SeqCst);
        self.click(repository_action_selector(PRESENT, RecentAction::Open));
        self.wait_until("repository tab", |mounted| {
            mounted.bounds(tab_repository_id(0).to_string()).is_some()
        });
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

    fn attention(&mut self) -> AttentionState {
        self.dashboard.read_with(&*self.cx, |view, _| view.model().attention)
    }

    fn query(&mut self) -> String {
        self.dashboard.read_with(&*self.cx, |view, _| view.filter().query.clone())
    }

    fn recent_reads_settled(&mut self) -> bool {
        self.dashboard.read_with(&*self.cx, |view, _| !view.model().refreshing)
    }

    fn set_query(&mut self, query: &str) {
        self.dashboard.update(&mut *self.cx, |view, cx| view.set_query(query.to_owned(), cx));
        self.redraw();
    }

    fn bounds(&mut self, selector: String) -> Option<gpui::Bounds<gpui::Pixels>> {
        support::bounds(self.cx, selector)
    }

    fn click(&mut self, selector: String) {
        click_support::click(self.cx, selector);
    }

    fn footer(&mut self) -> Entity<StatusFooter> {
        self.shell.read_with(&*self.cx, |shell, _| shell.footer().clone())
    }

    fn footer_trigger_focused(&mut self) -> bool {
        let footer = self.footer();
        let focus = footer.read_with(&*self.cx, |footer, _| footer.trigger_focus().clone());
        self.cx.update(|window, _| focus.is_focused(window))
    }

    fn footer_shortcuts_focused(&mut self) -> bool {
        let footer = self.footer();
        let focus = footer.read_with(&*self.cx, |footer, _| footer.shortcuts_focus().clone());
        self.cx.update(|window, _| focus.is_focused(window))
    }

    fn push(&mut self, severity: MessageSeverity) {
        self.messages.update(&mut *self.cx, |messages, cx| {
            messages.push_severity(severity, copy::OPEN_FAILED, None, None, cx)
        });
        self.redraw();
    }

    fn push_message(&mut self, severity: MessageSeverity, summary: &str, detail: &str) {
        self.messages.update(&mut *self.cx, |messages, cx| {
            messages.push_severity(severity, summary.to_owned(), Some(detail.to_owned()), None, cx)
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
    mounted.wait_until("row leaves the list", |mounted| mounted.row_paths().is_empty());
    mounted.click(toast_action_selector(FIRST_TOAST));
    mounted.wait_until("entry restored", |_| fixture.actions.restored().len() == 1);
    mounted.wait_until("row returns to the list", |mounted| {
        mounted.row_paths() == vec![PRESENT.to_owned()]
    });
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
    let fixture = fixture_with(vec![local_entry(PRESENT)], HeadShape::Detached);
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
fn detached_head_shows_the_sans_detached_label_instead_of_a_branch_chip() {
    let fixture = fixture_with(vec![local_entry(PRESENT)], HeadShape::Detached);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert_eq!(mounted.row_paths().len(), 1);
    fixture.actions.fail_open.store(false, Ordering::SeqCst);
    mounted.click(repository_action_selector(PRESENT, RecentAction::Open));
    mounted.wait_until("detached label", |mounted| {
        mounted.bounds(FOOTER_DETACHED_SELECTOR.to_owned()).is_some()
    });
    assert!(mounted.bounds(FOOTER_BRANCH_SELECTOR.to_owned()).is_none());
    assert!(mounted.bounds(FOOTER_UNAVAILABLE_SELECTOR.to_owned()).is_none());
}

#[test]
fn diverged_branch_shows_the_amber_change_count_and_counters() {
    let fixture = fixture_with(vec![local_entry(PRESENT)], HeadShape::Diverged);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert!(mounted.bounds(FOOTER_CHANGES_SELECTOR.to_owned()).is_none());
    fixture.actions.fail_open.store(false, Ordering::SeqCst);
    mounted.click(repository_action_selector(PRESENT, RecentAction::Open));
    mounted.wait_until("change count", |mounted| {
        mounted.bounds(FOOTER_CHANGES_SELECTOR.to_owned()).is_some()
    });
    assert!(mounted.bounds(FOOTER_SYNC_SELECTOR.to_owned()).is_some());
    assert!(mounted.bounds(FOOTER_BRANCH_SELECTOR.to_owned()).is_some());
}

#[test]
fn attached_clean_branch_hides_the_change_count_span() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    fixture.actions.fail_open.store(false, Ordering::SeqCst);
    mounted.click(repository_action_selector(PRESENT, RecentAction::Open));
    mounted.wait_until("branch chip", |mounted| {
        mounted.bounds(FOOTER_BRANCH_SELECTOR.to_owned()).is_some()
    });
    assert!(mounted.bounds(FOOTER_SYNC_SELECTOR.to_owned()).is_some());
    assert!(mounted.bounds(FOOTER_CHANGES_SELECTOR.to_owned()).is_none());
}

#[test]
fn unavailable_current_repository_blanks_the_footer_location() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert!(mounted.bounds(FOOTER_UNAVAILABLE_SELECTOR.to_owned()).is_none());
    fixture.actions.fail_open.store(false, Ordering::SeqCst);
    mounted
        .dashboard
        .update(&mut *mounted.cx, |view, cx| view.open_path(PathBuf::from(VANISHED), cx));
    mounted.wait_until("unavailable footer", |mounted| {
        mounted.bounds(FOOTER_UNAVAILABLE_SELECTOR.to_owned()).is_some()
    });
    assert!(mounted.dashboard.read_with(&*mounted.cx, |view, _| view.footer_unavailable()));
    assert!(mounted.bounds(FOOTER_BRANCH_SELECTOR.to_owned()).is_none());
    assert!(mounted.bounds(FOOTER_SYNC_SELECTOR.to_owned()).is_none());
    assert!(mounted.bounds(FOOTER_DETACHED_SELECTOR.to_owned()).is_none());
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
fn message_panel_shows_the_empty_state_until_a_message_arrives() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    mounted.redraw();
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.redraw();
    assert!(mounted.message_ids().is_empty());
    assert!(mounted.bounds(MESSAGE_EMPTY_SELECTOR.to_owned()).is_some());
    assert!(mounted.bounds(MESSAGE_CLEAR_SELECTOR.to_owned()).is_none());
    mounted.push(MessageSeverity::Error);
    mounted.redraw();
    assert_eq!(mounted.message_ids().len(), 1);
    assert!(mounted.bounds(MESSAGE_EMPTY_SELECTOR.to_owned()).is_none());
    assert!(mounted.bounds(MESSAGE_CLEAR_SELECTOR.to_owned()).is_some());
}

#[test]
fn message_panel_height_is_bounded_by_the_space_above_the_footer_trigger() {
    const ROWS: usize = 40;
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    mounted.redraw();
    for index in 0..ROWS {
        mounted.push_message(MessageSeverity::Error, &format!("failure {index}"), "detail");
    }
    assert_eq!(mounted.message_ids().len(), ROWS);
    mounted.click(FOOTER_MESSAGES_SELECTOR.to_owned());
    mounted.redraw();
    let trigger = mounted.bounds(FOOTER_MESSAGES_SELECTOR.to_owned());
    let panel = mounted.bounds(MESSAGE_LIST_SELECTOR.to_owned());
    assert!(trigger.is_some() && panel.is_some());
    if let (Some(trigger), Some(panel)) = (trigger, panel) {
        let limit = trigger.top()
            - gpui::px(theme::MESSAGE_POPOVER_GAP_PX + theme::MESSAGE_VIEWPORT_MARGIN_PX);
        assert!(panel.size.height <= limit);
        assert!(panel.bottom() <= trigger.top());
    }
}

#[test]
fn message_source_names_the_operation_or_the_application() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    mounted.redraw();
    let key = |kind| MessageKey { group: "source-test".to_owned(), kind, code: None };
    mounted.messages.update(&mut *mounted.cx, |messages, cx| {
        messages.push(copy::OPEN_FAILED, None, cx);
        messages.push_keyed(key(MessageKind::SyncFailed), copy::RECENT_FAILED, None, cx);
        messages.push_keyed(key(MessageKind::SettingsFailed), copy::PICKER_FAILED, None, cx);
    });
    let sources: Vec<String> = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.source_line().to_string()).collect()
    });
    assert_eq!(
        sources,
        [
            copy::MESSAGE_SOURCE_OPERATION,
            copy::MESSAGE_SOURCE_OPERATION,
            copy::MESSAGE_SOURCE_APPLICATION
        ]
    );
}

#[test]
fn message_source_names_the_repository_when_the_failure_has_one() {
    const REPOSITORY: &str = "gitvane";
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    mounted.redraw();
    let key = |code: &str| MessageKey {
        group: "repository-source-test".to_owned(),
        kind: MessageKind::RepositoryTagsFailed,
        code: Some(code.to_owned()),
    };
    mounted.messages.update(&mut *mounted.cx, |messages, cx| {
        messages.push_keyed_in(
            key("scoped"),
            MessageSeverity::Error,
            Some(REPOSITORY.into()),
            copy::TAGS_LOAD_FAILED,
            None,
            cx,
        );
        messages.push_keyed(key("bare"), copy::TAGS_LOAD_FAILED, None, cx);
    });
    let sources: Vec<String> = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.source_line().to_string()).collect()
    });
    assert_eq!(sources.len(), 2);
    assert_eq!(
        sources,
        [
            copy::repository_source(copy::MESSAGE_SOURCE_OPERATION, REPOSITORY),
            copy::MESSAGE_SOURCE_OPERATION.to_owned()
        ]
    );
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

const DATA_LABELS: [&str; 3] = [copy::COLUMN_BRANCH, copy::COLUMN_CHANGES, copy::COLUMN_SYNC];

fn located(mounted: &mut Mounted<'_>, width: f32, selector: String) -> gpui::Bounds<gpui::Pixels> {
    let Some(found) = mounted.bounds(selector.clone()) else {
        panic!("{width}: no element for {selector}")
    };
    found
}

fn text_sm_width(mounted: &mut Mounted<'_>, text: &str) -> gpui::Pixels {
    mounted.cx.update(|window, _| {
        let font_size = gpui::rems(TEXT_SM_REMS).to_pixels(window.rem_size());
        let runs = [window.text_style().to_run(text.len())];
        window.text_system().layout_line(text, font_size, &runs, None).width
    })
}

fn assert_one_line(mounted: &mut Mounted<'_>, width: f32, label_line: gpui::Pixels) {
    let header = located(mounted, width, RECENTS_HEADER_SELECTOR.to_owned());
    assert!(header.size.height < label_line * 2., "{width}: header wraps");
    let cells = DATA_LABELS.map(|label| located(mounted, width, row_cell_selector(PRESENT, label)));
    assert!(cells.iter().all(|cell| cell.top() == cells[0].top()), "{width}: cells wrap");
    let padding =
        2. * theme::palette().row_padding_y_px + theme::PANEL_BORDER_PX + CARD_BOUND_TOLERANCE;
    let row_bound = cells[0].size.height * 2. + gpui::px(padding);
    for path in [PRESENT, VANISHED] {
        let row = located(mounted, width, repository_card_selector(path));
        assert!(row.size.height <= row_bound, "{width}: {path} row wraps");
    }
    let sync = format!("{} · {}", copy::ahead(SYNC_AHEAD), copy::behind(SYNC_BEHIND));
    for (cell, text) in cells[1..].iter().zip([copy::CLEAN, sync.as_str()]) {
        assert!(cell.size.width >= text_sm_width(mounted, text), "{width}: {text} truncated");
    }
}

fn assert_table_fits(mounted: &mut Mounted<'_>, width: f32) {
    let card = located(mounted, width, DASHBOARD_RECENTS_COLUMN_SELECTOR.to_owned());
    let aside = located(mounted, width, DASHBOARD_ASIDE_COLUMN_SELECTOR.to_owned());
    let apart = aside.left() >= card.right() || aside.top() >= card.bottom();
    assert!(apart, "{width}: aside overlaps recents");
    let labels = [copy::COLUMN_REPOSITORY, copy::COLUMN_ACTION].into_iter().chain(DATA_LABELS);
    let actions = [
        repository_action_selector(PRESENT, RecentAction::Open),
        repository_menu_selector(PRESENT),
        repository_menu_selector(VANISHED),
    ];
    for selector in labels.map(column_label_selector).chain(actions) {
        let found = located(mounted, width, selector.clone());
        let inside_card = found.left() >= card.left()
            && found.right() <= card.right() + gpui::px(CARD_BOUND_TOLERANCE);
        assert!(inside_card, "{width}: {selector} outside card");
        assert!(found.right() <= gpui::px(width), "{width}: {selector} past window");
    }
    let branch = located(mounted, width, column_label_selector(copy::COLUMN_BRANCH));
    let unavailable = located(mounted, width, unavailable_state_selector(VANISHED));
    assert_eq!(unavailable.left(), branch.left(), "{width}: unavailable off the Branch column");
    if width >= ONE_LINE_FROM_WIDTH {
        assert_one_line(mounted, width, branch.size.height);
    }
}

#[test]
fn recents_table_is_one_line_from_1280_and_inside_the_window_from_900() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(VANISHED)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    for width in TABLE_WINDOW_WIDTHS {
        mounted.cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(WINDOW_HEIGHT)));
        mounted.redraw();
        assert_table_fits(&mut mounted, width);
    }
}

#[test]
fn all_clean_local_rows_show_the_clear_state_and_checking_hides_it() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.wait_until("clear state", |mounted| mounted.attention() == AttentionState::Clear);
    assert_eq!(mounted.row_paths(), vec![PRESENT.to_owned()]);
    assert!(mounted.bounds(ATTENTION_CLEAR_SELECTOR.to_owned()).is_some());
    fixture.hold_recent.store(true, Ordering::SeqCst);
    mounted.click(REFRESH_ACTION_SELECTOR.to_owned());
    mounted.wait_until("checking state", |mounted| mounted.attention() == AttentionState::Checking);
    assert!(mounted.bounds(ATTENTION_CLEAR_SELECTOR.to_owned()).is_none());
    fixture.hold_recent.store(false, Ordering::SeqCst);
    mounted.wait_until("clear again", |mounted| mounted.attention() == AttentionState::Clear);
    assert!(mounted.bounds(ATTENTION_CLEAR_SELECTOR.to_owned()).is_some());
}

#[test]
fn typing_in_the_focused_search_field_narrows_rows_and_backspace_widens_them() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(EXTRA_MISSING)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert_eq!(mounted.row_paths().len(), 2);
    mounted.click(SEARCH_FIELD_SELECTOR.to_owned());
    mounted.cx.simulate_input("extra");
    mounted.redraw();
    assert_eq!(mounted.query(), "extra");
    assert_eq!(mounted.row_paths(), vec![EXTRA_MISSING.to_owned()]);
    mounted.cx.simulate_keystrokes("backspace");
    mounted.redraw();
    assert_eq!(mounted.query(), "extr");
    assert_eq!(mounted.row_paths(), vec![EXTRA_MISSING.to_owned()]);
    mounted.cx.simulate_keystrokes(UNBOUND_KEYSTROKE);
    mounted.redraw();
    assert_eq!(mounted.query(), "extr");
    mounted.cx.simulate_keystrokes("backspace backspace backspace backspace");
    mounted.redraw();
    assert_eq!(mounted.query(), "");
    assert_eq!(mounted.row_paths().len(), 2);
}

#[test]
fn empty_recent_list_reports_loading_until_the_first_read_returns() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    fixture.hold_recent.store(true, Ordering::SeqCst);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("first read started", |_| fixture.recent_reads.load(Ordering::SeqCst) > 0);
    mounted.wait_until("loading state", |mounted| {
        mounted.empty_reason() == Some(EmptyReason::Loading)
    });
    assert!(mounted.row_paths().is_empty());
    assert!(mounted.bounds(RECENTS_EMPTY_SELECTOR.to_owned()).is_none());
    fixture.hold_recent.store(false, Ordering::SeqCst);
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert_eq!(mounted.empty_reason(), None);
    assert!(mounted.bounds(RECENTS_EMPTY_SELECTOR.to_owned()).is_none());
}

#[test]
fn status_issues_scope_over_clean_rows_is_empty_with_a_clearing_scope_control() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.wait_until("refresh settled", |mounted| mounted.recent_reads_settled());
    assert_eq!(mounted.row_paths(), vec![PRESENT.to_owned()]);
    mounted
        .dashboard
        .update(&mut *mounted.cx, |view, cx| view.show_scope(RecentScope::StatusIssues, cx));
    mounted.redraw();
    assert_eq!(mounted.empty_reason(), Some(EmptyReason::StatusFilterClear));
    assert!(mounted.row_paths().is_empty());
    assert!(mounted.bounds(RECENTS_EMPTY_SELECTOR.to_owned()).is_some());
    assert!(mounted.bounds(SCOPE_CLEAR_SELECTOR.to_owned()).is_some());
    mounted.click(SCOPE_CLEAR_SELECTOR.to_owned());
    assert_eq!(mounted.empty_reason(), None);
    assert_eq!(mounted.row_paths(), vec![PRESENT.to_owned()]);
}

#[test]
fn pull_request_tabs_are_disabled_and_clicking_them_keeps_the_selected_filter() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.wait_until("refresh settled", |mounted| mounted.recent_reads_settled());
    let enabled: Vec<ViewFilter> = mounted.dashboard.read_with(&*mounted.cx, |view, _| {
        view.model().tabs.iter().filter(|tab| tab.enabled).map(|tab| tab.filter).collect()
    });
    assert_eq!(enabled, vec![ViewFilter::Repositories]);
    for filter in [ViewFilter::AwaitingReview, ViewFilter::Authored] {
        mounted.click(summary_tab_selector(filter));
        let selected = mounted.dashboard.read_with(&*mounted.cx, |view, _| view.filter().view);
        assert_eq!(selected, ViewFilter::Repositories);
    }
}

#[test]
fn window_activation_refreshes_the_recent_list_and_deactivation_does_not() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.wait_until("refresh settled", |mounted| mounted.recent_reads_settled());
    let before = fixture.recent_reads.load(Ordering::SeqCst);
    assert!(before > 0);
    mounted.cx.deactivate_window();
    mounted.redraw();
    assert_eq!(fixture.recent_reads.load(Ordering::SeqCst), before);
    mounted.cx.update(|window, _| window.activate_window());
    mounted.wait_until("refresh after activation", |_| {
        fixture.recent_reads.load(Ordering::SeqCst) > before
    });
}

#[test]
fn deactivating_the_runtime_stops_refreshing_and_later_refreshes_read_nothing() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    fixture.hold_recent.store(true, Ordering::SeqCst);
    fixture.runtime.activate();
    let deadline = POLL_ATTEMPTS;
    let mut attempts = 0;
    while fixture.recent_reads.load(Ordering::SeqCst) == 0 {
        attempts += 1;
        assert!(attempts < deadline, "first read never started");
        std::thread::sleep(POLL_INTERVAL);
    }
    let snapshots = fixture.runtime.subscribe();
    assert!(snapshots.borrow().refreshing);
    let stopped = fixture.runtime.deactivate();
    fixture._tokio.block_on(stopped).expect("deactivate task");
    assert!(!snapshots.borrow().refreshing);
    let reads = fixture.recent_reads.load(Ordering::SeqCst);
    fixture.runtime.refresh();
    std::thread::sleep(POLL_INTERVAL * 10);
    assert_eq!(fixture.recent_reads.load(Ordering::SeqCst), reads);
    assert!(!snapshots.borrow().refreshing);
}

struct ConsentHost {
    request: Option<RemoteDeploymentConsentRequest>,
    deciding: bool,
    approvals: Rc<Cell<usize>>,
    declines: Rc<Cell<usize>>,
}

impl Render for ConsentHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let approvals = Rc::clone(&self.approvals);
        let declines = Rc::clone(&self.declines);
        div().child(consent_dialog(
            self.request.as_ref(),
            self.deciding,
            Box::new(move |_: &ClickEvent, _, _| approvals.set(approvals.get() + 1)),
            Box::new(move |_: &ClickEvent, _, _| declines.set(declines.get() + 1)),
        ))
    }
}

fn consent_request(
    proxy_command: Option<&str>,
    proxy_jump: Option<&str>,
) -> RemoteDeploymentConsentRequest {
    let target = RemoteDeploymentTarget::new(
        CONSENT_HOST.to_owned(),
        Some(CONSENT_USER.to_owned()),
        CONSENT_SSH_PORT,
    )
    .and_then(|target| target.with_proxy_command(proxy_command.map(str::to_owned)))
    .and_then(|target| target.with_proxy_jump(proxy_jump.map(str::to_owned)))
    .expect("valid target");
    let artifact = RemoteConsentArtifact {
        target: DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        binary_version: CONSENT_BINARY_VERSION.to_owned(),
        protocol_version: REMOTE_PROTOCOL_VERSION,
        sha256: "a".repeat(SHA256_HEX_LENGTH),
        byte_length: CONSENT_ARTIFACT_BYTES,
    };
    RemoteDeploymentConsentRequest::new(target, vec![artifact]).expect("valid request")
}

struct MountedConsent {
    host: Entity<ConsentHost>,
    approvals: Rc<Cell<usize>>,
    declines: Rc<Cell<usize>>,
}

fn mount_consent(
    cx: &mut TestAppContext,
    request: Option<RemoteDeploymentConsentRequest>,
    deciding: bool,
) -> (MountedConsent, &mut VisualTestContext) {
    let approvals = Rc::new(Cell::new(0));
    let declines = Rc::new(Cell::new(0));
    let host_approvals = Rc::clone(&approvals);
    let host_declines = Rc::clone(&declines);
    let (host, window_cx) = cx.add_window_view(move |_, _| ConsentHost {
        request,
        deciding,
        approvals: host_approvals,
        declines: host_declines,
    });
    support::redraw(window_cx);
    (MountedConsent { host, approvals, declines }, window_cx)
}

#[test]
fn consent_dialog_shows_the_proxy_command_row_only_when_the_request_has_one() {
    let mut cx = TestAppContext::single();
    let (_, window) = mount_consent(
        &mut cx,
        Some(consent_request(Some(CONSENT_PROXY_COMMAND_VALUE), None)),
        false,
    );
    assert!(support::bounds(window, consent_detail_selector(copy::CONSENT_HOST)).is_some());
    assert!(
        support::bounds(window, consent_detail_selector(copy::CONSENT_PROXY_COMMAND)).is_some()
    );
    assert!(support::bounds(window, consent_detail_selector(copy::CONSENT_PROXY_JUMP)).is_none());
}

#[test]
fn consent_dialog_shows_the_proxy_jump_row_only_when_the_request_has_one() {
    let mut cx = TestAppContext::single();
    let (_, window) =
        mount_consent(&mut cx, Some(consent_request(None, Some(CONSENT_PROXY_JUMP_VALUE))), false);
    assert!(support::bounds(window, consent_detail_selector(copy::CONSENT_PROXY_JUMP)).is_some());
    assert!(
        support::bounds(window, consent_detail_selector(copy::CONSENT_PROXY_COMMAND)).is_none()
    );
}

#[test]
fn consent_dialog_without_a_request_declines_but_cannot_approve() {
    let mut cx = TestAppContext::single();
    let (consent, window) = mount_consent(&mut cx, None, false);
    assert!(support::bounds(window, consent_detail_selector(copy::CONSENT_HOST)).is_none());
    click_support::click(window, CONSENT_APPROVE_SELECTOR.to_owned());
    assert_eq!(consent.approvals.get(), 0);
    click_support::click(window, CONSENT_DECLINE_SELECTOR.to_owned());
    assert_eq!(consent.declines.get(), 1);
    assert!(consent.host.read_with(&*window, |host, _| host.request.is_none()));
}

#[test]
fn consent_dialog_disables_both_buttons_while_a_decision_is_in_flight() {
    let mut cx = TestAppContext::single();
    let (consent, window) = mount_consent(&mut cx, Some(consent_request(None, None)), true);
    click_support::click(window, CONSENT_APPROVE_SELECTOR.to_owned());
    click_support::click(window, CONSENT_DECLINE_SELECTOR.to_owned());
    assert_eq!(consent.approvals.get(), 0);
    assert_eq!(consent.declines.get(), 0);
}

#[test]
fn consent_dialog_with_a_request_approves_and_declines_through_its_handlers() {
    let mut cx = TestAppContext::single();
    let (consent, window) = mount_consent(&mut cx, Some(consent_request(None, None)), false);
    click_support::click(window, CONSENT_APPROVE_SELECTOR.to_owned());
    click_support::click(window, CONSENT_DECLINE_SELECTOR.to_owned());
    assert_eq!(consent.approvals.get(), 1);
    assert_eq!(consent.declines.get(), 1);
}

#[test]
fn declining_before_the_preview_arrives_closes_at_once_and_a_failed_prepare_is_reported() {
    let tokio = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data dir");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let remote = Arc::new(RemoteRuntime::build(tokio.handle().clone(), store).expect("remote"));
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let messages = cx.new(|_| MessageCentre::new());
    let closed = Rc::new(Cell::new(0));
    let approved = Rc::new(Cell::new(0));
    let dialog_messages = messages.clone();
    let dialog = cx.new(|cx| {
        ConsentDialog::new(remote, dialog_messages, NON_REMOTE_CONSENT_PATH.to_owned(), cx)
    });
    let observed_closed = Rc::clone(&closed);
    let observed_approved = Rc::clone(&approved);
    let _subscription = cx.update(|cx| {
        cx.subscribe(&dialog, move |_, outcome: &ConsentOutcome, _| match outcome {
            ConsentOutcome::Closed => observed_closed.set(observed_closed.get() + 1),
            ConsentOutcome::Approved(_) => observed_approved.set(observed_approved.get() + 1),
        })
    });
    dialog.update(&mut cx, |dialog, cx| dialog.decline(cx));
    assert_eq!(closed.get(), 1);
    for _ in 0..POLL_ATTEMPTS {
        cx.run_until_parked();
        let reported = messages.read_with(&cx, |messages, _| {
            messages
                .entries()
                .iter()
                .any(|entry| entry.summary.as_ref() == copy::CONSENT_PREPARE_FAILED)
        });
        if reported {
            break;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    let summaries = messages.read_with(&cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.to_string()).collect::<Vec<_>>()
    });
    assert!(summaries.contains(&copy::CONSENT_PREPARE_FAILED.to_owned()), "{summaries:?}");
    assert!(closed.get() >= 1);
    assert_eq!(approved.get(), 0);
}

struct PanelHarness {
    _tokio: Runtime,
    _data: tempfile::TempDir,
    runtime: Arc<PullRequestRuntime>,
    messages: Entity<MessageCentre>,
    _panel: Entity<PullRequestPanel>,
}

fn mount_panel(cx: &mut TestAppContext) -> PanelHarness {
    let tokio = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data dir");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let environment = Arc::new(ProviderEnvironment::from_store(store).expect("environment"));
    let runtime = Arc::new(PullRequestRuntime::new(tokio.handle().clone(), environment));
    cx.executor().allow_parking();
    let messages = cx.new(|_| MessageCentre::new());
    let panel_runtime = Arc::clone(&runtime);
    let panel_messages = messages.clone();
    let panel = cx.new(|cx| PullRequestPanel::new(panel_runtime, panel_messages, cx));
    PanelHarness { _tokio: tokio, _data: data, runtime, messages, _panel: panel }
}

fn emit_refresh(harness: &PanelHarness, outcome: PrFactRefreshOutcome) {
    let emitter = harness.runtime.emitter();
    emitter(PrFactRefreshEvent { provider_account_id: PROVIDER_ACCOUNT.to_owned(), outcome })
        .expect("refresh delivered");
}

fn wait_for_summaries(
    cx: &mut TestAppContext,
    harness: &PanelHarness,
    ready: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let mut summaries = Vec::new();
    for _ in 0..POLL_ATTEMPTS {
        cx.run_until_parked();
        summaries = harness.messages.read_with(cx, |messages, _| {
            messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
        });
        if ready(&summaries) {
            return summaries;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    summaries
}

#[test]
fn fact_refresh_sync_failure_reaches_the_message_centre_through_the_forwarder() {
    let mut cx = TestAppContext::single();
    let harness = mount_panel(&mut cx);
    emit_refresh(
        &harness,
        PrFactRefreshOutcome::SyncFailed {
            error_code: Some(SYNC_ERROR_CODE.to_owned()),
            reason: None,
        },
    );
    let summaries = wait_for_summaries(&mut cx, &harness, |summaries| {
        summaries.iter().any(|summary| summary == copy::PR_SYNC_FAILED)
    });
    assert!(summaries.contains(&copy::PR_SYNC_FAILED.to_owned()), "{summaries:?}");
}

#[test]
fn fact_refresh_target_listing_failure_reaches_the_message_centre() {
    let mut cx = TestAppContext::single();
    let harness = mount_panel(&mut cx);
    emit_refresh(&harness, PrFactRefreshOutcome::TargetListingFailed);
    let summaries = wait_for_summaries(&mut cx, &harness, |summaries| {
        summaries.iter().any(|summary| summary == copy::PR_TARGET_LISTING_FAILED)
    });
    assert!(summaries.contains(&copy::PR_TARGET_LISTING_FAILED.to_owned()), "{summaries:?}");
}

#[test]
fn fact_refresh_success_dismisses_the_accounts_earlier_failures() {
    let mut cx = TestAppContext::single();
    let harness = mount_panel(&mut cx);
    emit_refresh(&harness, PrFactRefreshOutcome::SyncFailed { error_code: None, reason: None });
    let failed = wait_for_summaries(&mut cx, &harness, |summaries| {
        summaries.iter().any(|summary| summary == copy::PR_SYNC_FAILED)
    });
    assert!(failed.contains(&copy::PR_SYNC_FAILED.to_owned()), "{failed:?}");
    emit_refresh(&harness, PrFactRefreshOutcome::Succeeded { skipped: 0 });
    let cleared = wait_for_summaries(&mut cx, &harness, |summaries| {
        !summaries.iter().any(|summary| summary == copy::PR_SYNC_FAILED)
    });
    assert!(!cleared.contains(&copy::PR_SYNC_FAILED.to_owned()), "{cleared:?}");
}

#[test]
fn the_repository_tab_shows_the_local_badge_and_a_close_control() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let parts = repository_runtime(&fixture, data.path());
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), Some(parts));
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert!(mounted.bounds(tab_local_selector(0)).is_none());
    assert!(mounted.bounds(tab_close_id(0).to_string()).is_none());
    mounted.open_repository_tab(&fixture);
    assert!(mounted.bounds(tab_local_selector(0)).is_some());
    assert!(mounted.bounds(tab_close_id(0).to_string()).is_some());
    assert!(mounted.bounds(TAB_DASHBOARD_ID.to_owned()).is_some());
}

#[test]
fn clicking_the_close_control_closes_the_repository_tab() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let parts = repository_runtime(&fixture, data.path());
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), Some(parts));
    mounted.open_repository_tab(&fixture);
    mounted.click(tab_close_id(0).to_string());
    mounted.wait_until("repository tab closed", |mounted| {
        mounted.bounds(tab_repository_id(0).to_string()).is_none()
    });
    assert!(mounted.bounds(tab_close_id(0).to_string()).is_none());
    assert!(mounted.bounds(tab_local_selector(0)).is_none());
    assert!(mounted.bounds(TAB_DASHBOARD_ID.to_owned()).is_some());
    assert!(mounted.bounds(RECENTS_HEADER_SELECTOR.to_owned()).is_some());
}

#[test]
fn the_repository_tab_menu_lists_only_repository_tabs() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let parts = repository_runtime(&fixture, data.path());
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), Some(parts));
    mounted.open_repository_tab(&fixture);
    let rows = [tab_menu_repository_id(0).to_string()];
    let listed = |mounted: &mut Mounted| {
        rows.iter().filter(|id| mounted.bounds((*id).clone()).is_some()).count()
    };
    mounted.click(TAB_DASHBOARD_ID.to_owned());
    mounted.redraw();
    assert!(mounted.bounds(RECENTS_HEADER_SELECTOR.to_owned()).is_some());
    assert_eq!(listed(&mut mounted), 0);
    mounted.click(TAB_MENU_ID.to_owned());
    mounted.redraw();
    assert_eq!(listed(&mut mounted), rows.len());
    mounted.click(tab_menu_repository_id(0).to_string());
    mounted.redraw();
    assert_eq!(listed(&mut mounted), 0);
    assert!(mounted.bounds(RECENTS_HEADER_SELECTOR.to_owned()).is_none());
}

#[test]
fn the_overflow_menu_closes_on_an_outside_click() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let parts = repository_runtime(&fixture, data.path());
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), Some(parts));
    mounted.open_repository_tab(&fixture);
    mounted.click(TAB_MENU_ID.to_owned());
    mounted.redraw();
    assert!(mounted.bounds(tab_menu_repository_id(0).to_string()).is_some());
    mounted.click(STATUS_BAR_SELECTOR.to_owned());
    mounted.redraw();
    assert!(mounted.bounds(tab_menu_repository_id(0).to_string()).is_none());
}

#[test]
fn navigation_buttons_step_through_the_visited_pages() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let parts = repository_runtime(&fixture, data.path());
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), Some(parts));
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    let on_dashboard = |mounted: &mut Mounted| {
        mounted.redraw();
        mounted.bounds(RECENTS_HEADER_SELECTOR.to_owned()).is_some()
    };
    mounted.click(NAV_BACK_ID.to_owned());
    mounted.click(NAV_FORWARD_ID.to_owned());
    assert!(on_dashboard(&mut mounted));
    mounted.open_repository_tab(&fixture);
    assert!(!on_dashboard(&mut mounted));
    mounted.click(NAV_FORWARD_ID.to_owned());
    assert!(!on_dashboard(&mut mounted));
    mounted.click(NAV_BACK_ID.to_owned());
    assert!(on_dashboard(&mut mounted));
    mounted.click(NAV_BACK_ID.to_owned());
    assert!(on_dashboard(&mut mounted));
    mounted.click(NAV_FORWARD_ID.to_owned());
    assert!(!on_dashboard(&mut mounted));
}

const REMOTE_PATH: &str = "remote://1-a-0/grant";
const LOCAL_PATH: &str = "/repositories/project";
const SCHEME_UPPER_PATH: &str = "REMOTE://1-a-0/grant";
const REMOTE_HOST: &str = "build-host";
const SHORT_HOST: &str = "a";
const LONG_HOST: &str = "build-host.example.internal";
const EMPTY_HOST_PATH: &str = "remote:///grant";
const UNSUPPORTED_SCHEME_PATH: &str = "ftp://host/grant";
const TAB_LABEL: &str = "project";
const REMOVED_DASHBOARD_OPEN_SELECTOR: &str = "open-repository";
const WINDOW_CONTROL_IDS: [&str; 3] = [WINDOW_MINIMIZE_ID, WINDOW_MAXIMIZE_ID, WINDOW_CLOSE_ID];

struct TabHost {
    status: Option<TabStatus>,
}

impl Render for TabHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(gpui::px(400.0)).h(gpui::px(theme::CHROME_BUTTON_PX)).child(workspace_tab(
            WorkspaceTab {
                id: tab_repository_id(0),
                icon: gitvane_gpui::atoms::IconName::Folder,
                label: TAB_LABEL.into(),
                current: true,
                repository: self.status.clone().map(|status| TabRepository { index: 0, status }),
                offset_px: 0.0,
                compact: false,
            },
            |_, _, _| {},
            |_, _, _| {},
            |_, _, _| {},
        ))
    }
}

fn mount_tab(cx: &mut TestAppContext, status: Option<TabStatus>) -> &mut VisualTestContext {
    let (_, window) = cx.add_window_view(move |_, _| TabHost { status });
    support::redraw(window);
    window
}

fn pills_present(window: &mut VisualTestContext) -> [bool; 3] {
    [tab_local_selector(0), tab_remote_host_selector(0), tab_close_id(0).to_string()]
        .map(|selector| support::bounds(window, selector).is_some())
}

#[test]
fn a_local_tab_shows_only_the_local_pill_and_a_close_control() {
    let mut cx = TestAppContext::single();
    let window = mount_tab(&mut cx, Some(TabStatus::Local));
    assert_eq!(pills_present(window), [true, false, true]);
}

#[test]
fn a_remote_tab_shows_the_host_chip() {
    let mut cx = TestAppContext::single();
    let status =
        TabStatus::Remote { host: "build-host".to_owned(), health: RemoteHealth::Connected };
    let window = mount_tab(&mut cx, Some(status));
    assert_eq!(pills_present(window), [false, true, true]);
}

#[test]
fn an_unresolved_tab_shows_no_pill_and_keeps_the_close_control() {
    let mut cx = TestAppContext::single();
    let window = mount_tab(&mut cx, Some(TabStatus::Unresolved));
    assert_eq!(pills_present(window), [false, false, true]);
}

#[test]
fn a_tab_without_a_status_shows_no_pills_and_no_close_control() {
    let mut cx = TestAppContext::single();
    let window = mount_tab(&mut cx, None);
    assert_eq!(pills_present(window), [false, false, false]);
}

fn resolver(host: &'static str) -> impl FnOnce(&str) -> shared_errors::Result<String> {
    move |_| Ok(host.to_owned())
}

fn missing_session(_: &str) -> shared_errors::Result<String> {
    Err(Error::RemoteSessionUnavailable)
}

#[test]
fn the_tab_status_is_derived_from_the_repository_path() {
    assert_eq!(TabStatus::for_path(Path::new(LOCAL_PATH), missing_session), TabStatus::Local);
    for path in [REMOTE_PATH, SCHEME_UPPER_PATH] {
        assert_eq!(
            TabStatus::for_path(Path::new(path), resolver(REMOTE_HOST)),
            TabStatus::Remote { host: REMOTE_HOST.to_owned(), health: RemoteHealth::Connected },
            "{path}"
        );
    }
    for path in [EMPTY_HOST_PATH, UNSUPPORTED_SCHEME_PATH] {
        assert_eq!(
            TabStatus::for_path(Path::new(path), resolver(REMOTE_HOST)),
            TabStatus::Unresolved,
            "{path}"
        );
    }
}

#[test]
fn a_remote_tab_without_a_live_session_is_disconnected() {
    assert_eq!(
        TabStatus::for_path(Path::new(REMOTE_PATH), missing_session),
        TabStatus::Remote {
            host: copy::TAB_REMOTE_FALLBACK_HOST.to_owned(),
            health: RemoteHealth::Disconnected
        }
    );
}

fn chip_width(host: &str) -> f32 {
    let mut cx = TestAppContext::single();
    let window = mount_tab(
        &mut cx,
        Some(TabStatus::Remote { host: host.to_owned(), health: RemoteHealth::Connected }),
    );
    let bounds = support::bounds(window, tab_remote_host_selector(0));
    f32::from(bounds.expect("host chip").size.width)
}

#[test]
fn the_remote_chip_width_follows_the_host_text() {
    let widths = [chip_width(SHORT_HOST), chip_width(LONG_HOST)];
    assert!(widths[0] > 0.0);
    assert!(widths[0] < widths[1], "{widths:?}");
}

struct ControlsHost {
    maximized: bool,
    recorded: Rc<RefCell<Vec<WindowControlAction>>>,
}

impl Render for ControlsHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let recorded = Rc::clone(&self.recorded);
        let handler: WindowControlHandler =
            Rc::new(move |action, _, _| recorded.borrow_mut().push(action));
        div().h(gpui::px(theme::CHROME_BUTTON_PX)).children(window_controls(
            Decorations::Client { tiling: Tiling::default() },
            self.maximized,
            &handler,
        ))
    }
}

fn mount_controls(
    cx: &mut TestAppContext,
    maximized: bool,
) -> (&mut VisualTestContext, Rc<RefCell<Vec<WindowControlAction>>>) {
    let recorded = Rc::new(RefCell::new(Vec::new()));
    let host = ControlsHost { maximized, recorded: Rc::clone(&recorded) };
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    (window, recorded)
}

#[test]
fn each_window_control_reports_its_action_when_clicked() {
    let mut cx = TestAppContext::single();
    let (window, recorded) = mount_controls(&mut cx, false);
    let controls = [
        (WINDOW_MINIMIZE_ID, WindowControlAction::Minimize),
        (WINDOW_MAXIMIZE_ID, WindowControlAction::ToggleMaximize),
        (WINDOW_CLOSE_ID, WindowControlAction::Close),
    ];
    for (id, _) in controls {
        click_support::click(window, id.to_owned());
    }
    let expected: Vec<WindowControlAction> = controls.iter().map(|(_, action)| *action).collect();
    assert_eq!(*recorded.borrow(), expected);
}

#[test]
fn the_window_controls_are_36_pixels_wide_in_both_maximize_states() {
    for maximized in [false, true] {
        let mut cx = TestAppContext::single();
        let (window, _) = mount_controls(&mut cx, maximized);
        let widths: Vec<f32> = WINDOW_CONTROL_IDS
            .iter()
            .filter_map(|id| support::bounds(window, (*id).to_owned()))
            .map(|bounds| f32::from(bounds.size.width))
            .collect();
        assert_eq!(widths.len(), WINDOW_CONTROL_IDS.len(), "{maximized}");
        assert!(widths.iter().all(|width| *width == theme::WINDOW_CONTROL_WIDTH_PX), "{widths:?}");
    }
}

#[test]
fn the_tab_strip_hides_the_in_app_window_controls_under_server_decorations() {
    let mut cx = TestAppContext::single();
    let fixture = fixture(Vec::new());
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), None);
    mounted.redraw();
    assert!(mounted.bounds(TAB_DASHBOARD_ID.to_owned()).is_some());
    let present = WINDOW_CONTROL_IDS.map(|id| mounted.bounds(id.to_owned()).is_some());
    assert_eq!(present, [false; WINDOW_CONTROL_IDS.len()]);
}

#[test]
fn the_dashboard_offers_exactly_one_open_control() {
    let mut cx = TestAppContext::single();
    let fixture = fixture(Vec::new());
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), None);
    mounted.redraw();
    let controls = [SOURCE_OPEN_ID, REMOVED_DASHBOARD_OPEN_SELECTOR];
    let present: Vec<bool> =
        controls.iter().map(|id| mounted.bounds((*id).to_owned()).is_some()).collect();
    assert_eq!(present, [true, false]);
}

const NULL_DEVICE: &str = "/dev/null";
const THIRD_PATH: &str = "/work/gone-third";
const SESSION_SURFACE: &str = "graph";
const DRAG_STEP_PX: f32 = 12.0;
const DRAG_STEPS: usize = 40;
const RESIZED_WIDTH_PX: f32 = 900.0;
const RESIZED_HEIGHT_PX: f32 = 600.0;

impl Mounted<'_> {
    fn open_second_repository_tab(&mut self, fixture: &Fixture) {
        self.click(TAB_DASHBOARD_ID.to_owned());
        self.wait_until("dashboard", |mounted| {
            mounted.bounds(repository_action_selector(SECOND_PRESENT, RecentAction::Open)).is_some()
        });
        self.click(repository_action_selector(SECOND_PRESENT, RecentAction::Open));
        self.wait_until("second repository tab", |mounted| {
            mounted.bounds(tab_repository_id(1).to_string()).is_some()
        });
        assert!(!fixture.actions.fail_open.load(Ordering::SeqCst));
    }

    fn persisted(&self) -> WorkspaceSession {
        saved_session(self.store.as_ref().expect("session store"))
    }

    fn persisted_paths(&self) -> Vec<Option<String>> {
        self.persisted().tabs.into_iter().map(|tab| tab.repository_path).collect()
    }

    fn active_tab(&self) -> Option<usize> {
        let session = self.persisted();
        session.tabs.iter().position(|tab| Some(&tab.id) == session.active_tab_id.as_ref())
    }

    fn tab_count(&mut self) -> usize {
        (0..)
            .take_while(|index| self.bounds(tab_repository_id(*index).to_string()).is_some())
            .count()
    }

    fn draw_without_running_tasks(&mut self) {
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn jobs_idle(&mut self) -> bool {
        self.dashboard.read_with(&*self.cx, |view, cx| view.jobs().read(cx).active_count() == 0)
    }

    fn settle_launch_jobs(&mut self) {
        self.redraw();
        self.wait_until("launch jobs settled", |mounted| mounted.jobs_idle());
        self.redraw();
    }

    fn press_and_drag(&mut self, from: String, to: String) -> gpui::Point<gpui::Pixels> {
        let start = self.bounds(from).expect("dragged tab").center();
        let target = self.bounds(to).expect("target tab");
        let distance = f32::from(target.origin.x - start.x);
        self.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        for step in 1..=DRAG_STEPS {
            let travelled = (step as f32 * DRAG_STEP_PX).min(distance.abs());
            let position = gpui::point(start.x + gpui::px(distance.signum() * travelled), start.y);
            self.cx.simulate_mouse_move(position, Some(MouseButton::Left), Modifiers::none());
            self.redraw();
        }
        gpui::point(target.origin.x, start.y)
    }

    fn release(&mut self, at: gpui::Point<gpui::Pixels>) {
        self.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.redraw();
    }

    fn drag_tab(&mut self, from: String, to: String) {
        let release = self.press_and_drag(from, to);
        self.release(release);
    }
}

fn saved_session(store: &SqlStore) -> WorkspaceSession {
    store::get_workspace_session(store).expect("read session").expect("saved session")
}

fn texts(paths: &[&str]) -> Vec<Option<String>> {
    paths.iter().map(|path| Some((*path).to_owned())).collect()
}

fn two_open_repositories<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
    data: &Path,
) -> Mounted<'a> {
    let store = Arc::new(store::open_app_sql_store(data).expect("app store"));
    two_open_repositories_on(cx, fixture, store, data)
}

fn two_open_repositories_on<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
    store: Arc<SqlStore>,
    data: &Path,
) -> Mounted<'a> {
    let parts = repository_parts(fixture, store, data);
    let mut mounted = mount_with_repository(cx, fixture.runtime.clone(), Some(parts));
    mounted.open_repository_tab(fixture);
    mounted.open_second_repository_tab(fixture);
    mounted
}

#[test]
fn two_repositories_open_as_tabs_switch_and_close() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let mut mounted = two_open_repositories(&mut cx, &fixture, data.path());
    assert_eq!(mounted.persisted_paths(), texts(&[PRESENT, SECOND_PRESENT]));
    assert_eq!(mounted.active_tab(), Some(1));
    mounted.click(tab_repository_id(0).to_string());
    assert_eq!(mounted.active_tab(), Some(0));
    mounted.click(tab_close_id(0).to_string());
    mounted.wait_until("first tab closed", |mounted| {
        mounted.bounds(tab_repository_id(1).to_string()).is_none()
    });
    assert_eq!(mounted.persisted_paths(), texts(&[SECOND_PRESENT]));
    assert_eq!(mounted.active_tab(), Some(0));
    mounted.click(tab_close_id(0).to_string());
    mounted.wait_until("last tab closed", |mounted| {
        mounted.bounds(tab_repository_id(0).to_string()).is_none()
    });
    assert!(mounted.persisted_paths().is_empty());
    assert!(mounted.bounds(TAB_DASHBOARD_ID.to_owned()).is_some());
}

#[test]
fn opening_an_open_repository_again_activates_its_tab() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let mut mounted = two_open_repositories(&mut cx, &fixture, data.path());
    mounted.click(TAB_DASHBOARD_ID.to_owned());
    mounted.wait_until("dashboard", |mounted| {
        mounted.bounds(repository_action_selector(PRESENT, RecentAction::Open)).is_some()
    });
    mounted.click(repository_action_selector(PRESENT, RecentAction::Open));
    mounted.redraw();
    assert_eq!(mounted.tab_count(), 2);
    assert_eq!(mounted.active_tab(), Some(0));
}

#[test]
fn dragging_a_repository_tab_over_its_neighbour_reorders_and_persists_the_tabs() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let mut mounted = two_open_repositories(&mut cx, &fixture, data.path());
    assert_eq!(mounted.tab_count(), 2);
    mounted.drag_tab(tab_repository_id(1).to_string(), tab_repository_id(0).to_string());
    assert_eq!(mounted.persisted_paths(), texts(&[SECOND_PRESENT, PRESENT]));
    assert_eq!(mounted.active_tab(), Some(0));
}

#[test]
fn escape_during_a_drag_cancels_the_reorder_and_still_swallows_the_release_click() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let mut mounted = two_open_repositories(&mut cx, &fixture, data.path());
    let before = mounted.persisted_paths();
    let release =
        mounted.press_and_drag(tab_repository_id(1).to_string(), tab_repository_id(0).to_string());
    mounted.cx.simulate_keystrokes("escape");
    mounted.release(release);
    assert_eq!(mounted.persisted_paths(), before);
    assert_eq!(mounted.active_tab(), Some(1));
}

#[test]
fn resizing_the_window_during_a_drag_cancels_the_reorder() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let mut mounted = two_open_repositories(&mut cx, &fixture, data.path());
    let before = mounted.persisted_paths();
    let release =
        mounted.press_and_drag(tab_repository_id(1).to_string(), tab_repository_id(0).to_string());
    mounted.cx.simulate_resize(gpui::size(gpui::px(RESIZED_WIDTH_PX), gpui::px(RESIZED_HEIGHT_PX)));
    mounted.redraw();
    mounted.release(release);
    assert_eq!(mounted.persisted_paths(), before);
    assert_eq!(mounted.active_tab(), Some(1));
}

#[test]
fn losing_window_focus_during_a_drag_cancels_the_reorder() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let mut mounted = two_open_repositories(&mut cx, &fixture, data.path());
    let before = mounted.persisted_paths();
    assert_eq!(before.len(), 2);
    mounted.cx.update(|window, _| window.activate_window());
    let release =
        mounted.press_and_drag(tab_repository_id(1).to_string(), tab_repository_id(0).to_string());
    mounted.cx.deactivate_window();
    mounted.redraw();
    mounted.release(release);
    assert_eq!(mounted.persisted_paths(), before);
    assert_eq!(mounted.active_tab(), Some(1));
}

#[test]
fn a_press_on_a_tab_without_movement_does_not_reorder() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let mut mounted = two_open_repositories(&mut cx, &fixture, data.path());
    mounted.click(tab_repository_id(0).to_string());
    assert_eq!(mounted.persisted_paths(), texts(&[PRESENT, SECOND_PRESENT]));
    assert_eq!(mounted.active_tab(), Some(0));
}

#[test]
fn the_dashboard_tab_cannot_be_dragged_or_displaced() {
    let fixture = fixture(vec![local_entry(PRESENT), local_entry(SECOND_PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let mut cx = TestAppContext::single();
    let mut mounted = two_open_repositories(&mut cx, &fixture, data.path());
    let before = mounted.bounds(TAB_DASHBOARD_ID.to_owned()).expect("dashboard tab");
    let first = mounted.bounds(tab_repository_id(0).to_string()).expect("first tab");
    assert!(first.origin.x > before.origin.x);
    mounted.drag_tab(tab_repository_id(1).to_string(), TAB_DASHBOARD_ID.to_owned());
    let after = mounted.bounds(TAB_DASHBOARD_ID.to_owned()).expect("dashboard tab");
    assert_eq!(after.origin.x, before.origin.x);
    assert_eq!(mounted.persisted_paths(), texts(&[SECOND_PRESENT, PRESENT]));
    let strip_first = mounted.bounds(tab_repository_id(0).to_string()).expect("first tab");
    assert!(strip_first.origin.x > after.origin.x);
}

fn session_tab(path: &str) -> SessionTab {
    SessionTab {
        id: path.to_owned(),
        title: path.to_owned(),
        repository_path: Some(path.to_owned()),
        surface: SESSION_SURFACE.to_owned(),
        review: None,
    }
}

fn vue_tab(id: &str, path: Option<&str>, surface: &str) -> SessionTab {
    SessionTab {
        id: id.to_owned(),
        title: id.to_owned(),
        repository_path: path.map(str::to_owned),
        surface: surface.to_owned(),
        review: None,
    }
}

fn vue_review_tab(id: &str) -> SessionTab {
    SessionTab {
        review: Some(WorkspaceReview {
            connection_id: "connection-1".to_owned(),
            remote_id: "remote-1".to_owned(),
            full_path: "owner/project".to_owned(),
            number: 7,
        }),
        ..vue_tab(id, None, SESSION_SURFACE)
    }
}

fn enable_session_restore(store: &SqlStore) {
    update_app_settings(store, |settings| {
        settings.general.restore_session_on_launch = true;
        Ok(())
    })
    .expect("enable restore");
}

fn seed_session(store: &SqlStore, tabs: Vec<SessionTab>, active: &str) {
    let session = WorkspaceSession { tabs, active_tab_id: Some(active.to_owned()) };
    store::put_workspace_session(store, &session).expect("seed session");
}

fn restored<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
    store: Arc<SqlStore>,
    data: &Path,
) -> Mounted<'a> {
    let parts = repository_parts(fixture, store, data);
    mount_with_repository(cx, fixture.runtime.clone(), Some(parts))
}

fn message_count(mounted: &mut Mounted<'_>) -> usize {
    mounted.messages.read_with(&*mounted.cx, |messages, _| messages.entries().len())
}

#[test]
fn restoring_a_session_keeps_unopenable_paths_as_unavailable_tabs_with_one_message() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    enable_session_restore(&store);
    let paths = [PRESENT, THIRD_PATH];
    seed_session(&store, paths.iter().map(|path| session_tab(path)).collect(), THIRD_PATH);
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    mounted.wait_until("unavailable tabs", |mounted| {
        mounted.bounds(tab_unavailable_selector(1)).is_some()
    });
    assert_eq!(mounted.tab_count(), paths.len());
    assert!(mounted.bounds(TAB_UNAVAILABLE_BODY_ID.to_owned()).is_some());
    mounted.wait_until("one restore report", |mounted| message_count(mounted) > 0);
    assert_eq!(message_count(&mut mounted), 1);
    let kept = saved_session(&store);
    let kept_ids: Vec<String> = kept.tabs.iter().map(|tab| tab.id.clone()).collect();
    assert_eq!(kept_ids, paths);
    assert_eq!(kept.active_tab_id.as_deref(), Some(THIRD_PATH));
}

#[test]
fn a_session_is_not_restored_while_restore_on_launch_is_off() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    seed_session(&store, vec![session_tab(PRESENT), session_tab(THIRD_PATH)], PRESENT);
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    mounted.settle_launch_jobs();
    assert_eq!(mounted.tab_count(), 0);
    assert_eq!(saved_session(&store).tabs.len(), 2);
}

#[test]
fn launching_without_a_saved_session_does_not_write_one() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    enable_session_restore(&store);
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    mounted.settle_launch_jobs();
    assert!(store::get_workspace_session(&store).expect("read session").is_none());
}

#[test]
fn a_vue_written_session_restores_without_losing_review_or_unshown_tabs() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    enable_session_restore(&store);
    let review = vue_review_tab("tab-2");
    let local_review = vue_tab("tab-4", Some(PRESENT), "localReview:feature");
    let tabs = vec![
        vue_tab("tab-1", Some(PRESENT), SESSION_SURFACE),
        review.clone(),
        vue_tab("tab-3", Some(THIRD_PATH), SESSION_SURFACE),
        local_review.clone(),
    ];
    seed_session(&store, tabs.clone(), "tab-3");
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    mounted.wait_until("restored tabs", |mounted| mounted.tab_count() == 2);
    assert_eq!(saved_session(&store).tabs, tabs);
    assert_eq!(mounted.active_tab(), Some(2));
    mounted.click(tab_repository_id(0).to_string());
    mounted.redraw();
    let kept = saved_session(&store);
    assert_eq!(kept.tabs.len(), tabs.len());
    assert_eq!(kept.tabs[1], review);
    assert_eq!(kept.tabs[3], local_review);
    let kept_ids: Vec<&str> = kept.tabs.iter().map(|tab| tab.id.as_str()).collect();
    assert_eq!(kept_ids, ["tab-1", "tab-2", "tab-3", "tab-4"]);
    assert_eq!(kept.active_tab_id.as_deref(), Some("tab-1"));
}

fn git(directory: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(directory)
        .args(args)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn grant_repository(fixture: &Fixture, store: &Arc<SqlStore>, directory: &Path) -> PathBuf {
    git(directory, &["init", "-b", "main"]);
    std::fs::write(directory.join("file.txt"), "content").expect("write file");
    git(directory, &["add", "."]);
    git(directory, &["commit", "-m", "seed"]);
    let first = dashboard_session(fixture, store);
    let canonical =
        fixture._tokio.block_on(first.open_repository(directory.to_path_buf())).expect("grant");
    drop(first);
    canonical
}

#[test]
fn a_granted_repository_reopens_its_view_after_a_restart() {
    let fixture = fixture(Vec::new());
    let data = tempfile::tempdir().expect("data directory");
    let repository = tempfile::tempdir().expect("repository directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let canonical = grant_repository(&fixture, &store, repository.path());
    enable_session_restore(&store);
    let path = canonical.to_str().expect("utf-8 path");
    seed_session(&store, vec![vue_tab("tab-1", Some(path), SESSION_SURFACE)], "tab-1");
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    mounted.wait_until("restored repository view", |mounted| {
        mounted.shell.read_with(&*mounted.cx, |shell, _| shell.repository_view().is_some())
    });
    assert_eq!(mounted.tab_count(), 1);
    assert_eq!(mounted.persisted_paths(), vec![canonical.to_str().map(str::to_owned)]);
}

#[test]
fn a_restoring_tab_is_pending_until_its_access_settles() {
    let fixture = fixture(Vec::new());
    let data = tempfile::tempdir().expect("data directory");
    let repository = tempfile::tempdir().expect("repository directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let canonical = grant_repository(&fixture, &store, repository.path());
    enable_session_restore(&store);
    let path = canonical.to_str().expect("utf-8 path");
    seed_session(&store, vec![vue_tab("tab-1", Some(path), SESSION_SURFACE)], "tab-1");
    let held =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("held runtime");
    let parts =
        repository_parts_on(&fixture, held.handle().clone(), Arc::clone(&store), data.path());
    let mut cx = TestAppContext::single();
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), Some(parts));
    mounted.draw_without_running_tasks();
    assert!(mounted.bounds(tab_restoring_selector(0)).is_some());
    assert!(mounted.bounds(TAB_RESTORING_BODY_ID.to_owned()).is_some());
    assert!(mounted.bounds(tab_unavailable_selector(0)).is_none());
    assert!(mounted.bounds(TAB_UNAVAILABLE_BODY_ID.to_owned()).is_none());
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let driver = std::thread::spawn(move || {
        held.block_on(async {
            let _ = released.await;
        })
    });
    mounted.wait_until("settled tab", |mounted| {
        mounted.shell.read_with(&*mounted.cx, |shell, _| shell.repository_view().is_some())
    });
    release.send(()).expect("driver alive");
    driver.join().expect("driver thread");
    assert!(mounted.bounds(tab_restoring_selector(0)).is_none());
    assert!(mounted.bounds(tab_local_selector(0)).is_some());
    assert!(mounted.bounds(TAB_RESTORING_BODY_ID.to_owned()).is_none());
    assert_eq!(message_count(&mut mounted), 0);
}

#[test]
fn a_failed_access_job_leaves_unavailable_tabs_and_one_message() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    enable_session_restore(&store);
    seed_session(&store, vec![session_tab(PRESENT), session_tab(THIRD_PATH)], PRESENT);
    let stopped = Runtime::new().expect("tokio runtime");
    let handle = stopped.handle().clone();
    drop(stopped);
    let parts = repository_parts_on(&fixture, handle, Arc::clone(&store), data.path());
    let mut cx = TestAppContext::single();
    let mut mounted = mount_with_repository(&mut cx, fixture.runtime.clone(), Some(parts));
    mounted.wait_until("unavailable tabs", |mounted| {
        mounted.bounds(tab_unavailable_selector(1)).is_some()
    });
    assert!(mounted.bounds(tab_unavailable_selector(0)).is_some());
    assert!(mounted.bounds(tab_restoring_selector(0)).is_none());
    assert!(mounted.bounds(tab_restoring_selector(1)).is_none());
    mounted.settle_launch_jobs();
    assert_eq!(message_count(&mut mounted), 1);
    assert_eq!(saved_session(&store).tabs.len(), 2);
}

#[test]
fn a_saved_active_review_tab_builds_no_repository_view() {
    let fixture = fixture(Vec::new());
    let data = tempfile::tempdir().expect("data directory");
    let repository = tempfile::tempdir().expect("repository directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let canonical = grant_repository(&fixture, &store, repository.path());
    enable_session_restore(&store);
    let path = canonical.to_str().expect("utf-8 path");
    let tabs = vec![vue_tab("tab-1", Some(path), SESSION_SURFACE), vue_review_tab("tab-2")];
    seed_session(&store, tabs, "tab-2");
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    mounted.settle_launch_jobs();
    assert_eq!(mounted.tab_count(), 1);
    assert!(mounted.shell.read_with(&*mounted.cx, |shell, _| shell.repository_view().is_none()));
    assert_eq!(saved_session(&store).active_tab_id.as_deref(), Some("tab-2"));
}

#[test]
fn a_stored_tab_id_at_the_integer_limit_fails_opening_with_one_message() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    enable_session_restore(&store);
    let exhausted = format!("tab-{}", u64::MAX);
    seed_session(&store, vec![vue_review_tab(&exhausted)], &exhausted);
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    fixture.actions.fail_open.store(false, Ordering::SeqCst);
    mounted.click(repository_action_selector(PRESENT, RecentAction::Open));
    mounted.wait_until("open failure", |mounted| message_count(mounted) > 0);
    assert_eq!(message_count(&mut mounted), 1);
    assert_eq!(mounted.tab_count(), 0);
}
