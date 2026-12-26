use providers::transport::SpendCaller;
use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::click_support;
use crate::shell_support;
use crate::support;

use crate::git_fixture::git;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    DASHBOARD_ASIDE_COLUMN_SELECTOR, DASHBOARD_QUEUE_COLUMN_SELECTOR, FOOTER_MESSAGES_SELECTOR,
    MESSAGE_TOAST_SELECTOR, PR_NAV_SELECTOR, QUEUE_CONNECT_ID, QUEUE_FOOTER_ID, RAIL_DASHBOARD_ID,
    TAB_UNAVAILABLE_BODY_ID, message_entry_selector, repository_action_selector, tab_close_id,
    tab_local_selector, tab_remote_host_selector, tab_repository_id, tab_unavailable_selector,
    toast_action_selector, unavailable_state_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::clone_offers_accounts;
use gitvane_gpui::model::{RemoteHealth, TabStatus};
use gitvane_gpui::molecules::{TabRepository, WorkspaceTab, workspace_tab};
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::{
    DashboardRuntime, OpenFuture, RepositoryActions, RepositoryRuntime, RuntimeFuture,
};
use gitvane_gpui::theme;
use gitvane_gpui::views::{
    AppShell, ConsentDialog, ConsentOutcome, DashboardEvent, DashboardView, PullRequestPanel,
};
use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div,
};
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneJobUpdate,
    CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_clone::{CloneFailure, CloneTransport};
use shared_types::{BranchRef, RepositoryStatus, WorkspaceSession, WorkspaceTab as SessionTab};
use shell_support::RepositoryParts;
use store::SqlStore;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSource, RetryPolicy,
};
use workspace_runtime::dashboard_actions::RecentAction;
use workspace_runtime::dashboard_reopen::RemoteReopen;
use workspace_runtime::dashboard_session::{
    DashboardSession, RemovedRecent, UnsupportedRemoteReopener,
};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};
use workspace_runtime::operational_settings::update_app_settings;
use workspace_runtime::repository_watch_hub::RepositoryWatchHub;

const NON_REMOTE_CONSENT_PATH: &str = "/work/not-remote";
const PRESENT: &str = "/work/present";
const VANISHED: &str = "/work/vanished";
const POLL_ATTEMPTS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const LONG_BRANCH: &str = "feature/a-very-long-branch-name-that-cannot-fit-the-branch-column";
const SHA_LENGTH: usize = 40;
const FIRST_TOAST: u64 = 0;
const GRANT_TIME: i64 = 1;
const SHORT_WINDOW_HEIGHT: f32 = 360.;
const CROWDED_REPOSITORIES: usize = 24;

type RecentList = Arc<Mutex<Vec<RecentRepositoryEntry>>>;

struct FakeSource {
    recent: RecentList,
    present: HashSet<String>,
}

fn local_entry(path: &str) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_owned(), opened_at: 1, availability: None, remote: None }
}

impl DashboardSource for FakeSource {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>> {
        let recent = self.recent.lock().expect("recent lock").clone();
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

    fn invalidate_reads(&self) -> shared_errors::Result<()> {
        Ok(())
    }

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        let present = self.present.contains(&path);
        Box::pin(async move { Ok(present) })
    }

    fn status(&self, _path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(async move {
            Ok(RepositoryStatus {
                head: Some(LONG_BRANCH.to_owned()),
                head_sha: Some("a".repeat(SHA_LENGTH)),
                detached: false,
                merge_state: None,
                entries: Vec::new(),
            })
        })
    }

    fn operations(&self, _path: String) -> DashboardFuture<'_, git_engine::InProgressOperations> {
        Box::pin(async move { Ok(git_engine::InProgressOperations::default()) })
    }

    fn branches(&self, _path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        Box::pin(async move { Ok(Vec::new()) })
    }
}

struct FakeActions {
    restored: Mutex<Vec<RecentRepositoryEntry>>,
    recent: RecentList,
    service: DashboardService,
}

impl FakeActions {
    fn restored(&self) -> Vec<RecentRepositoryEntry> {
        self.restored.lock().expect("restored lock").clone()
    }
}

struct SharedActions(Arc<FakeActions>);

impl RepositoryActions for SharedActions {
    fn open(&self, path: PathBuf) -> OpenFuture {
        Box::pin(async move { Err(Error::RepositoryNotFound { path }) })
    }

    fn remove(&self, path: String) -> RuntimeFuture<RemovedRecent> {
        let actions = Arc::clone(&self.0);
        Box::pin(async move {
            let entry = {
                let mut recent = actions.recent.lock().expect("recent lock");
                let position = recent
                    .iter()
                    .position(|entry| entry.path == path)
                    .ok_or_else(|| Error::RepositoryNotFound { path: PathBuf::from(&path) })?;
                recent.remove(position)
            };
            actions.service.refresh().await;
            Ok(RemovedRecent { entry, answers_kept: None })
        })
    }

    fn relocate(&self, path: String, _to: PathBuf) -> RuntimeFuture<()> {
        let actions = Arc::clone(&self.0);
        Box::pin(async move {
            actions.recent.lock().expect("recent lock").retain(|entry| entry.path != path);
            actions.service.refresh().await;
            Ok(())
        })
    }

    fn restore(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<Option<String>> {
        let actions = Arc::clone(&self.0);
        Box::pin(async move {
            actions.restored.lock().expect("restored lock").push(entry.clone());
            actions.recent.lock().expect("recent lock").push(entry);
            actions.service.refresh().await;
            Ok(None)
        })
    }

    fn pinned(&self) -> RuntimeFuture<HashSet<String>> {
        Box::pin(async move { Ok(HashSet::new()) })
    }

    fn set_pinned(&self, _path: String, _pinned: bool) -> RuntimeFuture<HashSet<String>> {
        Box::pin(async move { Ok(HashSet::new()) })
    }
}

struct Fixture {
    _tokio: Runtime,
    actions: Arc<FakeActions>,
    runtime: DashboardRuntime,
}

fn fixture(recent: Vec<RecentRepositoryEntry>) -> Fixture {
    let tokio = Runtime::new().expect("tokio runtime");
    let present = HashSet::from([PRESENT.to_owned()]);
    let recent = Arc::new(Mutex::new(recent));
    let source = Arc::new(FakeSource { recent: Arc::clone(&recent), present });
    let service = DashboardService::new(source, DashboardPolicy::STANDARD);
    let reopen =
        Arc::new(RemoteReopen::new(Arc::new(UnsupportedRemoteReopener), RetryPolicy::STANDARD));
    let actions = Arc::new(FakeActions {
        restored: Mutex::new(Vec::new()),
        recent,
        service: service.clone(),
    });
    let runtime = DashboardRuntime::new(
        tokio.handle().clone(),
        service,
        reopen,
        Arc::new(SharedActions(Arc::clone(&actions))),
        RepositoryWatchHub::new(tokio.handle().clone()),
    );
    Fixture { _tokio: tokio, actions, runtime }
}

struct Mounted<'a> {
    shell: Entity<AppShell>,
    dashboard: Entity<DashboardView>,
    messages: Entity<MessageCentre>,
    cx: &'a mut VisualTestContext,
}

fn mount<'a>(cx: &'a mut TestAppContext, runtime: DashboardRuntime) -> Mounted<'a> {
    mount_with_repository(cx, runtime, None)
}

fn dashboard_session(fixture: &Fixture, store: &Arc<SqlStore>) -> Arc<DashboardSession> {
    crate::support::open_session(&fixture._tokio, Arc::clone(store))
}

fn repository_parts(fixture: &Fixture, store: Arc<SqlStore>, data: &Path) -> RepositoryParts {
    let environment =
        ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("environment");
    let backend = ManagedBackend::new(
        fixture._tokio.handle().clone(),
        Arc::clone(&store),
        Arc::clone(environment.provider()),
        data.to_path_buf(),
    );
    let session = dashboard_session(fixture, &store);
    let runtime = RepositoryRuntime::new(fixture._tokio.handle().clone(), session);
    RepositoryParts { runtime, store, backend }
}

fn mount_with_repository<'a>(
    cx: &'a mut TestAppContext,
    runtime: DashboardRuntime,
    repository: Option<RepositoryParts>,
) -> Mounted<'a> {
    cx.executor().allow_parking();
    let parts = shell_support::mount_shell(cx, runtime, Rc::new(|_| {}), repository);
    Mounted {
        shell: parts.shell,
        dashboard: parts.dashboard,
        messages: parts.messages,
        cx: parts.cx,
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

    fn row_paths(&mut self) -> Vec<String> {
        self.dashboard.read_with(&*self.cx, |view, _| {
            view.model().rows.iter().map(|row| row.path.clone()).collect()
        })
    }

    fn bounds(&mut self, selector: String) -> Option<gpui::Bounds<gpui::Pixels>> {
        support::bounds(self.cx, selector)
    }

    fn click(&mut self, selector: String) {
        click_support::click(self.cx, selector);
    }

    fn message_summaries(&mut self) -> Vec<String> {
        self.messages.read_with(&*self.cx, |messages, _| {
            messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
        })
    }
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
fn remove_then_undo_restores_the_removed_entry() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    assert!(mounted.bounds(toast_action_selector(FIRST_TOAST)).is_none());
    mounted.click(repository_action_selector(PRESENT, RecentAction::Remove));
    mounted.wait_until("undo action on the toast", |mounted| {
        mounted.bounds(toast_action_selector(FIRST_TOAST)).is_some()
    });
    assert!(mounted.bounds(MESSAGE_TOAST_SELECTOR.to_owned()).is_some());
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
    assert!(mounted.bounds(MESSAGE_TOAST_SELECTOR.to_owned()).is_none());
}

fn located(mounted: &mut Mounted<'_>, width: f32, selector: String) -> gpui::Bounds<gpui::Pixels> {
    let Some(found) = mounted.bounds(selector.clone()) else {
        panic!("{width}: no element for {selector}")
    };
    found
}

#[test]
fn dashboard_page_stays_inside_a_short_window_and_scrolls_its_panels() {
    let entries = (0..CROWDED_REPOSITORIES)
        .map(|index| local_entry(&format!("/work/crowded-{index}")))
        .collect();
    let fixture = fixture(entries);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, fixture.runtime.clone());
    fixture.runtime.activate();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    mounted.cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(SHORT_WINDOW_HEIGHT)));
    mounted.redraw();
    for selector in [DASHBOARD_QUEUE_COLUMN_SELECTOR, DASHBOARD_ASIDE_COLUMN_SELECTOR] {
        let column = located(&mut mounted, SHORT_WINDOW_HEIGHT, selector.to_owned());
        assert!(
            column.bottom() <= gpui::px(SHORT_WINDOW_HEIGHT),
            "{selector} grew past the window"
        );
    }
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

const THIRD_PATH: &str = "/work/gone-third";
const SESSION_SURFACE: &str = "graph";

impl Mounted<'_> {
    fn tab_count(&mut self) -> usize {
        (0..)
            .take_while(|index| self.bounds(tab_repository_id(*index).to_string()).is_some())
            .count()
    }

    fn jobs_idle(&mut self) -> bool {
        self.dashboard.read_with(&*self.cx, |view, cx| view.jobs().read(cx).active_count() == 0)
    }

    fn settle_launch_jobs(&mut self) {
        self.redraw();
        self.wait_until("launch jobs settled", |mounted| mounted.jobs_idle());
        self.redraw();
    }
}

fn saved_session(store: &SqlStore) -> WorkspaceSession {
    store::get_workspace_session(store).expect("read session").expect("saved session")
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

fn enable_session_restore(store: &SqlStore) {
    update_app_settings(store, |settings| {
        settings.general.restore_session_on_launch = true;
        Ok(())
    })
    .expect("enable restore");
}

fn seed_session(store: &SqlStore, tabs: Vec<SessionTab>, active: &str) {
    let session = WorkspaceSession {
        tabs,
        active_tab_id: Some(active.to_owned()),
        ..WorkspaceSession::default()
    };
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

fn summary_count(mounted: &mut Mounted<'_>, summary: &str) -> usize {
    mounted.message_summaries().iter().filter(|candidate| candidate.as_str() == summary).count()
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
    mounted.wait_until("one restore report", |mounted| {
        summary_count(mounted, copy::TAB_RESTORE_UNAVAILABLE) > 0
    });
    assert_eq!(summary_count(&mut mounted, copy::TAB_RESTORE_UNAVAILABLE), 1);
    let kept = saved_session(&store);
    let kept_ids: Vec<String> = kept.tabs.iter().map(|tab| tab.id.clone()).collect();
    assert_eq!(kept_ids, paths);
    assert_eq!(kept.active_tab_id.as_deref(), Some(THIRD_PATH));
}

#[test]
fn the_dashboard_of_an_app_start_lists_a_repository_recorded_afterwards() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, store, data.path());
    fixture.runtime.activate();
    mounted.settle_launch_jobs();
    mounted.wait_until("rows loaded", |mounted| mounted.rows_loaded());
    fixture.actions.recent.lock().expect("recent lock").push(local_entry(THIRD_PATH));
    fixture.runtime.refresh();
    mounted.wait_until("the recorded repository", |mounted| {
        mounted.row_paths() == vec![PRESENT.to_owned(), THIRD_PATH.to_owned()]
    });
}

#[test]
fn an_app_clone_creates_the_missing_destination_folder() {
    let tokio = Runtime::new().expect("tokio runtime");
    let root = tempfile::tempdir().expect("root directory");
    let base = root.path().canonicalize().expect("canonical root");
    let source = base.join("source");
    let data = base.join("data");
    std::fs::create_dir(&source).expect("source directory");
    std::fs::create_dir(&data).expect("data directory");
    seed_repository(&source);
    let store = Arc::new(store::open_app_sql_store(&data).expect("app store"));
    let session = crate::support::open_session(&tokio, store);
    let runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let destination = base.join("Development/clone");
    let request = RemoteCloneRequest::new(
        CloneUrl::try_from(source.display().to_string()).expect("source url"),
        CloneDestination::try_from(destination.display().to_string()).expect("destination"),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .expect("clone request");
    let (_, mut updates) = tokio.block_on(runtime.start_clone(request, None)).expect("clone start");
    let completion = tokio.block_on(async {
        loop {
            match updates.recv().await.expect("clone update") {
                CloneJobUpdate::Finished(completion) => break completion,
                CloneJobUpdate::Progress(_) => {}
            }
        }
    });
    assert!(matches!(completion, CloneCompletion::Succeeded { .. }), "{completion:?}");
    assert!(destination.join("file.txt").is_file());
}

#[test]
fn dragging_the_first_repository_tab_uses_repository_indexes() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    enable_session_restore(&store);
    seed_session(&store, vec![session_tab(PRESENT), session_tab(THIRD_PATH)], PRESENT);
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    mounted.settle_launch_jobs();
    assert_eq!(mounted.tab_count(), 2);
    let first = mounted.bounds(tab_repository_id(0).to_string()).expect("first tab");
    let second = mounted.bounds(tab_repository_id(1).to_string()).expect("second tab");
    let mut target = second.center();
    target.x = second.right();
    mounted.cx.simulate_mouse_down(
        first.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::none(),
    );
    mounted.cx.simulate_mouse_move(target, gpui::MouseButton::Left, gpui::Modifiers::none());
    mounted.redraw();
    mounted.cx.simulate_mouse_up(target, gpui::MouseButton::Left, gpui::Modifiers::none());
    mounted.redraw();
    let reordered = saved_session(&store);
    let ids: Vec<_> = reordered.tabs.iter().map(|tab| tab.id.as_str()).collect();
    assert_eq!(ids, [THIRD_PATH, PRESENT]);
    assert_eq!(reordered.active_tab_id.as_deref(), Some(PRESENT));
}

#[test]
fn a_session_left_on_the_dashboard_reopens_there_with_its_tabs() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    enable_session_restore(&store);
    seed_session(&store, vec![session_tab(PRESENT), session_tab(THIRD_PATH)], THIRD_PATH);
    let mut first = TestAppContext::single();
    let mut mounted = restored(&mut first, &fixture, Arc::clone(&store), data.path());
    mounted.settle_launch_jobs();
    mounted.click(RAIL_DASHBOARD_ID.to_owned());
    mounted.redraw();
    assert_eq!(saved_session(&store).active_tab_id, None);
    drop(mounted);
    let mut second = TestAppContext::single();
    let mut mounted = restored(&mut second, &fixture, Arc::clone(&store), data.path());
    mounted.settle_launch_jobs();
    assert_eq!(mounted.tab_count(), 2);
    assert!(mounted.bounds(TAB_UNAVAILABLE_BODY_ID.to_owned()).is_none());
    mounted.click(tab_repository_id(1).to_string());
    mounted.redraw();
    assert_eq!(saved_session(&store).active_tab_id.as_deref(), Some(THIRD_PATH));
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

fn seed_repository(directory: &Path) {
    git(directory, &["init", "-b", "main"]);
    std::fs::write(directory.join("file.txt"), "content").expect("write file");
    git(directory, &["add", "."]);
    git(directory, &["commit", "-m", "seed"]);
}

fn grant_repository(fixture: &Fixture, store: &Arc<SqlStore>, directory: &Path) -> PathBuf {
    seed_repository(directory);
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
    seed_session(&store, vec![session_tab(path)], path);
    let mut cx = TestAppContext::single();
    let mut mounted = restored(&mut cx, &fixture, Arc::clone(&store), data.path());
    mounted.wait_until("restored repository view", |mounted| {
        mounted.shell.read_with(&*mounted.cx, |shell, _| shell.repository_view().is_some())
    });
    assert_eq!(mounted.tab_count(), 1);
    let kept: Vec<_> =
        saved_session(&store).tabs.into_iter().map(|tab| tab.repository_path).collect();
    assert_eq!(kept, vec![Some(path.to_owned())]);
    let dashboard = mounted.dashboard.clone();
    for _ in 0..2 {
        mounted.click(RAIL_DASHBOARD_ID.to_owned());
        mounted.redraw();
        assert_eq!(saved_session(&store).active_tab_id, None);
        dashboard
            .update(&mut *mounted.cx, |_, cx| cx.emit(DashboardEvent::Opened(canonical.clone())));
        mounted.redraw();
        assert!(saved_session(&store).active_tab_id.is_some());
    }
}

fn assert_remote_health_is_mounted(health: RemoteHealth, color: u32) {
    let mut cx = TestAppContext::single();
    let window = mount_tab(&mut cx, TabStatus::Remote { host: REMOTE_HOST.to_owned(), health });
    assert_eq!(pills_present(window), [false, true, true]);
    let dot =
        support::bounds(window, gitvane_gpui::element_ids::tab_remote_health_selector(0)).unwrap();
    let scale = window.update(|window, _| window.scale_factor());
    let quads = window.update(|window, _| window.painted_quads());
    assert!(!quads.is_empty());
    let painted = quads
        .iter()
        .find(|quad| {
            let close = |scaled: f32, expected: gpui::Pixels| {
                (scaled - f32::from(expected) * scale).abs() <= 1.5
            };
            close(quad.bounds.origin.x.0, dot.origin.x)
                && close(quad.bounds.origin.y.0, dot.origin.y)
                && close(quad.bounds.size.width.0, dot.size.width)
                && close(quad.bounds.size.height.0, dot.size.height)
        })
        .expect("painted health dot");
    assert_eq!(painted.background.as_solid(), Some(gpui::Hsla::from(gpui::rgb(color))));
}

#[test]
fn a_reconnecting_tab_keeps_its_host_health_and_close_controls() {
    assert_remote_health_is_mounted(RemoteHealth::Reconnecting, theme::palette().warning);
}

#[test]
fn a_disconnected_tab_keeps_its_host_health_and_close_controls() {
    assert_remote_health_is_mounted(RemoteHealth::Disconnected, theme::palette().danger);
}

#[test]
fn a_not_watching_tab_keeps_its_host_health_and_close_controls() {
    assert_remote_health_is_mounted(RemoteHealth::NotWatching, theme::palette().warning);
}

const REMOTE_HOST: &str = "build-host";

const TAB_LABEL: &str = "project";

struct TabHost {
    status: TabStatus,
}

fn mount_tab(cx: &mut TestAppContext, status: TabStatus) -> &mut VisualTestContext {
    let (_, window) = cx.add_window_view(move |_, _| TabHost { status });
    support::redraw(window);
    window
}

fn pills_present(window: &mut VisualTestContext) -> [bool; 3] {
    [tab_local_selector(0), tab_remote_host_selector(0), tab_close_id(0).to_string()]
        .map(|selector| support::bounds(window, selector).is_some())
}

impl Render for TabHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(gpui::px(400.0)).h(gpui::px(theme::CONTROL_H_LG_PX)).child(workspace_tab(
            WorkspaceTab {
                id: tab_repository_id(0),
                icon: gitvane_gpui::atoms::IconName::Folder,
                label: TAB_LABEL.into(),
                current: true,
                repository: TabRepository { index: 0, status: self.status.clone(), agents: 0 },
                offset_px: 0.0,
                width_px: f32::MAX,
            },
            |_, _, _| {},
            |_, _, _| {},
            |_, _, _| {},
        ))
    }
}

fn mount_queue<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
    store: Arc<SqlStore>,
) -> &'a mut VisualTestContext {
    let session = dashboard_session(fixture, &store);
    let repository_runtime = RepositoryRuntime::new(fixture._tokio.handle().clone(), session);
    let environment = Arc::new(
        ProviderEnvironment::from_store(store, SpendCaller::ManualRefresh).expect("environment"),
    );
    let pr_runtime =
        Arc::new(PullRequestRuntime::new(fixture._tokio.handle().clone(), environment));
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let messages = cx.new(|_| MessageCentre::new());
    let panel = cx.new(|cx| PullRequestPanel::new(pr_runtime, messages.clone(), cx));
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| {
        DashboardView::new(fixture.runtime.clone(), messages.clone(), probe, cx)
            .with_pull_requests(panel, cx)
    });
    let (_shell, window) = cx.add_window_view(move |_, cx| {
        AppShell::new(dashboard, messages, cx).with_repository(repository_runtime, cx)
    });
    support::redraw(window);
    window
}

#[test]
fn clicking_the_queue_pull_requests_link_shows_the_pull_requests_view() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let mut cx = TestAppContext::single();
    let window = mount_queue(&mut cx, &fixture, store);
    assert!(support::bounds(window, PR_NAV_SELECTOR.to_owned()).is_none());
    click_support::click(window, QUEUE_FOOTER_ID.to_owned());
    support::redraw(window);
    assert!(
        support::bounds(window, PR_NAV_SELECTOR.to_owned()).is_some(),
        "the pull requests view never showed after the queue link was clicked"
    );
}

#[test]
fn without_an_account_the_queue_footer_offers_to_connect_one() {
    let fixture = fixture(vec![local_entry(PRESENT)]);
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let mut cx = TestAppContext::single();
    let window = mount_queue(&mut cx, &fixture, store);
    let offered = (0..POLL_ATTEMPTS).any(|_| {
        std::thread::sleep(POLL_INTERVAL);
        support::redraw(window);
        support::bounds(window, QUEUE_CONNECT_ID.to_owned()).is_some()
    });
    assert!(offered, "no connect action in the queue footer");
}

#[test]
fn an_unknown_host_key_is_explained_in_the_visible_clone_message() {
    let (summary, detail) = copy::clone_failure_message(
        CloneFailure::HostKeyUntrusted,
        CloneTransport::Ssh,
        Some("Connect once in a terminal.".to_owned()),
    );
    assert_eq!(summary, "The clone did not finish. Connect once in a terminal.");
    assert_eq!(detail, None);
}

#[test]
fn a_rejected_ssh_key_offers_no_accounts() {
    let rejected = CloneFailure::AuthenticationRejected;
    assert!(clone_offers_accounts(rejected, CloneTransport::Https));
    assert!(!clone_offers_accounts(rejected, CloneTransport::Ssh));
}
