use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::remote_consent::DeploymentConsentService;
use gitvane_core::remote_reopen::{
    CloneProgressReceiver, RemoteSession, RemoteSessionConnector, RequestFuture, SessionFuture,
    SessionRemoteReopener,
};
use gitvane_core::remote_workers::{
    OutputOwner, RemoteWorkerOrigin, RemoteWorkerOutputEvent, RemoteWorkerOutputUpdate,
    RemoteWorkerStream, RemoteWorkerSubscription, SendOutput,
};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    GRAPH_BRANCH_NAME_ID, REPOSITORY_SIDEBAR_SELECTOR, SLUG_BRANCHES, WORKER_INPUT_SELECTOR,
    WORKER_LAUNCH_SELECTOR, commit_row_selector, toolbar_action_id, uncommitted_row_selector,
};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{CommitDrafts, RowBody, RowView, StatusTone};
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::shortcuts::APP_SHELL_CONTEXT;
use gitvane_gpui::views::{RepositoryHeader, RepositoryView};
use gpui::prelude::*;
use gpui::{
    ClipboardItem, Context, Entity, Render, TestAppContext, VisualTestContext, Window, div,
};
use providers::transport::SpendCaller;
use providers_remote::Cancellation;
use shared_errors::{Error, Result};
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_consent::ResourceBundleStatus;
use shared_types::remote_leases::{LeaseControlResult, RemoteLeaseId, RemoteLeaseList};
use shared_types::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcResponse, RpcSuccess,
};
use shared_types::remote_workers::{
    WorkerControlOperation, WorkerControlResult, WorkerProfile, WorkerProfileId,
    WorkerProfileLabel, WorkerProfileList, WorkerTaskId,
};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_actions::{RecentAction, RecentActions};
use workspace_runtime::dashboard_reopen::RemoteReopener;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

use crate::click_support;
use crate::support;
use crate::wait_support;

const RECENT: &str = "remote://consent.example.test:2222/srv/repo.git?user=operator";
const ENDPOINT: &str =
    "remote://20-fixture-session-0000-fixture-incarnation-0001/fixture-grant-0001";
const SESSION_ID: &str = "fixture-session-0000";
const INCARNATION_ID: &str = "fixture-incarnation-0001";
const GRANT_ID: &str = "fixture-grant-0001";
const PROFILE: &str = "codex";
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const OUTPUT_TEXT: &str = "worker output";
const TYPED_INPUT: &str = "go";
const SETTLE_DESCRIPTION: &str = "the view condition";

struct ScriptedSession {
    owner: Mutex<OutputOwner>,
    subscriptions: AtomicUsize,
    lease_requests: AtomicUsize,
    launches: AtomicUsize,
    tasks: Mutex<Vec<String>>,
    acknowledged: AtomicUsize,
}

fn origin() -> RemoteWorkerOrigin {
    RemoteWorkerOrigin {
        endpoint: ENDPOINT.to_owned(),
        session_id: SESSION_ID.to_owned(),
        incarnation: INCARNATION_ID.to_owned(),
        grant_id: GRANT_ID.to_owned(),
    }
}

fn success(result: RepositoryResult) -> RpcResponse<RepositoryResult> {
    RpcResponse::Success(RpcSuccess {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        result,
    })
}

fn profiles() -> RepositoryResult {
    let profile = WorkerProfile {
        profile_id: WorkerProfileId::try_from(PROFILE.to_owned()).unwrap(),
        label: WorkerProfileLabel::try_from(PROFILE.to_owned()).unwrap(),
    };
    RepositoryResult::WorkerControl(WorkerControlResult::ProfilesListed {
        profiles: WorkerProfileList::try_from(vec![profile]).unwrap(),
    })
}

fn launched(profile_id: WorkerProfileId, task_id: WorkerTaskId) -> RepositoryResult {
    RepositoryResult::WorkerControl(WorkerControlResult::Launched {
        profile_id,
        task_id,
        lease_id: RemoteLeaseId::try_from(LEASE.to_owned()).unwrap(),
    })
}

fn no_leases() -> RepositoryResult {
    RepositoryResult::LeaseControl(LeaseControlResult::Listed {
        leases: RemoteLeaseList::try_from(Vec::<shared_types::AgentWorktreeLease>::new()).unwrap(),
    })
}

const DAEMON_VERSION: &str = "test-daemon";

impl RemoteSession for ScriptedSession {
    fn endpoints(&self) -> Result<Vec<String>> {
        Ok(vec![ENDPOINT.to_owned()])
    }

    fn daemon_version(&self) -> String {
        DAEMON_VERSION.to_owned()
    }

    fn request_cancellable(
        &self,
        _endpoint: String,
        operation: RepositoryOperation,
        _cancellation: Cancellation,
    ) -> RequestFuture<'_> {
        let result = match operation {
            RepositoryOperation::WorkerControl(WorkerControlOperation::Launch {
                profile_id,
                task_id,
                input,
            }) => {
                self.tasks.lock().unwrap().push(input.as_str().to_owned());
                self.launches.fetch_add(1, Ordering::SeqCst);
                Ok(success(launched(profile_id, task_id)))
            }
            RepositoryOperation::WorkerControl(_) => Ok(success(profiles())),
            RepositoryOperation::LeaseControl(_) => {
                self.lease_requests.fetch_add(1, Ordering::SeqCst);
                Ok(success(no_leases()))
            }
            _ => Err(Error::RemoteSessionUnavailable),
        };
        Box::pin(async move { result })
    }

    fn shutdown(&self) -> SessionFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn worker_origin(&self, _endpoint: &str) -> Result<RemoteWorkerOrigin> {
        Ok(origin())
    }

    fn resource_bundle_status(&self) -> ResourceBundleStatus {
        ResourceBundleStatus::Available
    }

    fn subscribe_worker_output(&self, send: SendOutput) -> Result<RemoteWorkerSubscription> {
        let subscription = self.owner.lock().unwrap().subscribe_channel(send)?;
        self.subscriptions.fetch_add(1, Ordering::SeqCst);
        Ok(subscription)
    }

    fn acknowledge_worker_output(&self, subscription: u64, delivered: u64) -> Result<()> {
        self.owner.lock().unwrap().acknowledge(subscription, delivered)?;
        self.acknowledged.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn release_worker_output(&self, subscription: u64) -> Result<()> {
        self.owner.lock().unwrap().unsubscribe(subscription);
        Ok(())
    }

    fn worker_output_ended(&self) -> Result<Option<String>> {
        Ok(self.owner.lock().unwrap().ended().map(str::to_owned))
    }

    fn subscribe_clone_progress(&self) -> Result<CloneProgressReceiver> {
        Err(Error::RemoteSessionUnavailable)
    }
}

struct ScriptedConnector(Arc<ScriptedSession>);

impl RemoteSessionConnector for ScriptedConnector {
    fn connect(&self, _intent: RemoteConnectIntent) -> SessionFuture<'_, Arc<dyn RemoteSession>> {
        let session = Arc::clone(&self.0) as Arc<dyn RemoteSession>;
        Box::pin(async move { Ok(session) })
    }
}

struct Fixture {
    _tokio: Runtime,
    _root: tempfile::TempDir,
    session: Arc<ScriptedSession>,
    runtime: RepositoryRuntime,
}

fn provider_wired(
    runtime: RepositoryRuntime,
    database: &Arc<store::SqlStore>,
    data: &Path,
) -> RepositoryRuntime {
    let environment = Arc::new(
        ProviderEnvironment::from_store(Arc::clone(database), SpendCaller::ManualRefresh).unwrap(),
    );
    let cache = Arc::new(store::open_gui_cache_store(data).unwrap());
    runtime.with_providers(environment, cache, data.to_path_buf())
}

fn fixture() -> Fixture {
    let tokio = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let session = Arc::new(ScriptedSession {
        owner: Mutex::new(OutputOwner::default()),
        subscriptions: AtomicUsize::new(0),
        lease_requests: AtomicUsize::new(0),
        launches: AtomicUsize::new(0),
        tasks: Mutex::new(Vec::new()),
        acknowledged: AtomicUsize::new(0),
    });
    let reopener =
        Arc::new(SessionRemoteReopener::new(Arc::new(ScriptedConnector(Arc::clone(&session)))));
    let connected = tokio.block_on(reopener.connect(RECENT.to_owned())).unwrap();
    assert_eq!(connected, ENDPOINT);
    let consent = Arc::new(DeploymentConsentService::new(
        Arc::clone(&database),
        Vec::new(),
        None,
        store::DurableGrantee::Gui,
    ));
    let remote = Arc::new(RemoteRuntime::with_reopener(
        tokio.handle().clone(),
        consent,
        reopener,
        Arc::new(|_| Box::pin(async { Err(Error::RemoteSessionUnavailable) })),
        None,
    ));
    let dashboard = crate::support::open_session(&tokio, Arc::clone(&database));
    let runtime = provider_wired(
        RepositoryRuntime::new(tokio.handle().clone(), dashboard).with_remote(remote),
        &database,
        root.path(),
    );
    Fixture { _tokio: tokio, _root: root, session, runtime }
}

struct Mounted {
    view: Entity<RepositoryView>,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
}

fn output_event() -> RemoteWorkerOutputEvent {
    RemoteWorkerOutputEvent {
        origin: origin(),
        lease_id: LEASE.to_owned(),
        sequence: 0,
        update: RemoteWorkerOutputUpdate::Chunk {
            stream: RemoteWorkerStream::Stdout,
            text: OUTPUT_TEXT.to_owned(),
        },
    }
}

struct ShellFrame {
    child: Entity<RepositoryView>,
}

impl Render for ShellFrame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().key_context(APP_SHELL_CONTEXT).child(self.child.clone())
    }
}

fn mount(
    cx: &mut TestAppContext,
    runtime: RepositoryRuntime,
    path: PathBuf,
) -> (Mounted, &mut VisualTestContext) {
    cx.executor().allow_parking();
    crate::support::install_shortcuts(cx);
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let drafts = Rc::new(RefCell::new(CommitDrafts::default()));
    let shared_messages = messages.clone();
    cx.update(gpui_component::init);
    let (frame, window) = cx.add_window_view(|_, cx| ShellFrame {
        child: cx.new(|cx| {
            RepositoryView::new(
                runtime,
                path,
                RepositoryHeader {
                    label: "repository".into(),
                    location: None,
                    recents: Vec::new(),
                },
                shared_messages,
                jobs.clone(),
                drafts,
                cx,
            )
        }),
    });
    let view = frame.read_with(window, |frame, _| frame.child.clone());
    (Mounted { view, messages, jobs }, window)
}

#[track_caller]
fn settle(cx: &mut VisualTestContext, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    let background = cx.executor();
    let foreground = cx.foreground_executor().clone();
    wait_support::block_until(&background, &foreground, SETTLE_DESCRIPTION, || {
        support::draw(cx);
        ready(cx)
    });
}

fn summaries(mounted: &Mounted, cx: &VisualTestContext) -> Vec<String> {
    mounted.messages.read_with(cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
    })
}

#[test]
fn delivered_output_is_acknowledged() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount(&mut cx, fixture.runtime.clone(), ENDPOINT.into());
    settle(window, |_| fixture.session.subscriptions.load(Ordering::SeqCst) > 0);
    fixture.session.owner.lock().unwrap().deliver(output_event()).unwrap();
    settle(window, |_| fixture.session.acknowledged.load(Ordering::SeqCst) > 0);
    assert_eq!(fixture.session.acknowledged.load(Ordering::SeqCst), 1);
    let shown = summaries(&mounted, window);
    assert!(!shown.iter().any(|summary| summary == copy::WORKER_ACKNOWLEDGE_FAILED));
    drop(mounted.view);
}

#[test]
fn launching_through_the_mounted_panel_reaches_the_session() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount(&mut cx, fixture.runtime.clone(), ENDPOINT.into());
    mounted.view.update(window, |view, cx| view.open_workers(cx));
    settle(window, |cx| {
        support::bounds(cx, WORKER_LAUNCH_SELECTOR.to_owned()).is_some()
            && fixture.session.lease_requests.load(Ordering::SeqCst) > 0
    });
    assert_eq!(fixture.session.launches.load(Ordering::SeqCst), 0);
    click_support::click(window, WORKER_INPUT_SELECTOR.to_owned());
    window.simulate_input(TYPED_INPUT);
    settle(window, |cx| {
        click_support::click(cx, WORKER_LAUNCH_SELECTOR.to_owned());
        fixture.session.launches.load(Ordering::SeqCst) > 0
    });
    assert_eq!(fixture.session.launches.load(Ordering::SeqCst), 1);
    let shown = summaries(&mounted, window);
    assert!(!shown.iter().any(|summary| summary == copy::WORKER_LAUNCH_FAILED));
    drop(mounted.view);
}

struct LocalFixture {
    _tokio: Runtime,
    _root: tempfile::TempDir,
    repository: tempfile::TempDir,
    runtime: RepositoryRuntime,
}

fn local_fixture() -> LocalFixture {
    let tokio = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let repository = tempfile::tempdir().unwrap();
    assert!(Command::new("git").arg("init").arg(repository.path()).status().unwrap().success());
    let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let dashboard = crate::support::open_session(&tokio, Arc::clone(&database));
    tokio.block_on(dashboard.open_repository(repository.path().to_path_buf())).unwrap();
    let runtime = provider_wired(
        RepositoryRuntime::new(tokio.handle().clone(), dashboard),
        &database,
        root.path(),
    );
    LocalFixture { _tokio: tokio, _root: root, repository, runtime }
}

const FIXTURE_IDENTITY: [&str; 4] =
    ["-c", "user.name=fixture", "-c", "user.email=fixture@example.test"];

fn mount_local<'a>(
    fixture: &LocalFixture,
    cx: &'a mut TestAppContext,
) -> (Mounted, &'a mut VisualTestContext) {
    mount(cx, fixture.runtime.clone(), fixture.repository.path().to_path_buf())
}

const BRANCH_TOPIC: &str = "topic";
const FIXTURE_COMMIT_COUNT: usize = 2;

fn commit_empty(repository: &Path, message: &str) -> String {
    let status = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(FIXTURE_IDENTITY)
        .args(["commit", "--allow-empty", "-m", message])
        .status()
        .unwrap();
    assert!(status.success());
    git_stdout(repository, &["rev-parse", "HEAD"])
}

fn git_stdout(repository: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(repository).args(args).output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn the_create_branch_arm_starts_the_branch_at_the_selected_graph_commit() {
    let fixture = local_fixture();
    let first = commit_empty(fixture.repository.path(), "first");
    let second = commit_empty(fixture.repository.path(), "second");
    let commits = git_stdout(fixture.repository.path(), &["rev-list", "--count", "HEAD"]);
    assert_eq!(commits.parse::<usize>().unwrap(), FIXTURE_COMMIT_COUNT);
    assert_ne!(first, second);
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    settle(window, |cx| {
        support::bounds(cx, commit_row_selector(&first)).is_some()
            && support::bounds(cx, commit_row_selector(&second)).is_some()
    });
    click_support::click(window, commit_row_selector(&first));
    click_support::click(window, toolbar_action_id(SLUG_BRANCHES).to_string());
    settle(window, |cx| support::bounds(cx, GRAPH_BRANCH_NAME_ID.to_owned()).is_some());
    click_support::click(window, GRAPH_BRANCH_NAME_ID.to_owned());
    window.simulate_input(BRANCH_TOPIC);
    window.simulate_keystrokes("enter");
    settle(window, |_| {
        Command::new("git")
            .arg("-C")
            .arg(fixture.repository.path())
            .args(["rev-parse", "--verify", "--quiet", BRANCH_TOPIC])
            .status()
            .unwrap()
            .success()
    });
    assert_eq!(git_stdout(fixture.repository.path(), &["rev-parse", BRANCH_TOPIC]), first);
    drop(mounted.view);
}

const LINKED_WORKTREE: &str = "linked";
const DELETED_WORKTREE: &str = "deleted";
const DIRTY_FILE: &str = "dirty.txt";

fn add_worktree(repository: &Path, parent: &Path, name: &str) -> PathBuf {
    let path = parent.join(name);
    let status = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(["worktree", "add", "-b", name])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    path
}

#[test]
fn a_deleted_linked_worktree_is_left_out_of_the_graph_and_raises_no_toast() {
    let fixture = local_fixture();
    commit_empty(fixture.repository.path(), "first");
    let parent = tempfile::tempdir().unwrap();
    let parent_path = parent.path().canonicalize().unwrap();
    let repository = fixture.repository.path().canonicalize().unwrap();
    let linked = add_worktree(&repository, &parent_path, LINKED_WORKTREE);
    let deleted = add_worktree(&repository, &parent_path, DELETED_WORKTREE);
    std::fs::remove_dir_all(&deleted).unwrap();
    std::fs::write(linked.join(DIRTY_FILE), "changed\n").unwrap();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount(&mut cx, fixture.runtime.clone(), repository);
    let linked_row = uncommitted_row_selector(linked.to_str().unwrap());
    let deleted_row = uncommitted_row_selector(deleted.to_str().unwrap());
    settle(window, |cx| support::bounds(cx, linked_row.clone()).is_some());
    assert!(support::bounds(window, deleted_row).is_none());
    let shown = summaries(&mounted, window);
    assert!(shown.is_empty());
    drop(mounted.view);
}

#[test]
fn identical_recents_do_not_notify_the_repository_view() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    settle(window, |cx| mounted.jobs.read_with(&*cx, |jobs, _| jobs.active_count() == 0));
    let recents = vec![recent_row("/recent/repository", "repository")];
    mounted.view.update(window, |view, cx| view.set_recents(recents.clone(), cx));
    window.run_until_parked();
    let notifications = Rc::new(std::cell::Cell::new(0));
    let observed = notifications.clone();
    let _subscription = window.update(|_, cx| {
        cx.observe(&mounted.view, move |_, _| {
            observed.set(observed.get() + 1);
        })
    });
    mounted.view.update(window, |view, cx| view.set_recents(recents, cx));
    window.run_until_parked();
    assert_eq!(notifications.get(), 0);
    mounted.view.update(window, |view, cx| view.set_recents(Vec::new(), cx));
    window.run_until_parked();
    assert_eq!(notifications.get(), 1);
}

#[test]
fn oversized_worker_input_posts_a_refusal_and_preserves_the_previous_task() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount(&mut cx, fixture.runtime.clone(), ENDPOINT.into());
    mounted.view.update(window, |view, cx| view.open_workers(cx));
    settle(window, |cx| {
        support::bounds(cx, WORKER_LAUNCH_SELECTOR.to_owned()).is_some()
            && fixture.session.lease_requests.load(Ordering::SeqCst) > 0
    });
    click_support::click(window, WORKER_INPUT_SELECTOR.to_owned());
    window.simulate_input(TYPED_INPUT);
    let oversized = "x\n".repeat(shared_types::remote_workers::MAX_WORKER_TASK_INPUT_BYTES / 2);
    window.write_to_clipboard(ClipboardItem::new_string(oversized));
    window.simulate_keystrokes("secondary-v");
    support::redraw(window);
    assert!(
        summaries(&mounted, window).iter().any(|summary| summary == copy::WORKER_INPUT_INVALID)
    );
    assert_eq!(fixture.session.launches.load(Ordering::SeqCst), 0);
    settle(window, |cx| {
        click_support::click(cx, WORKER_LAUNCH_SELECTOR.to_owned());
        fixture.session.launches.load(Ordering::SeqCst) > 0
    });
    assert_eq!(fixture.session.launches.load(Ordering::SeqCst), 1);
    assert_eq!(*fixture.session.tasks.lock().unwrap(), vec![TYPED_INPUT.to_owned()]);
}

fn recent_row(path: &str, title: &str) -> RowView {
    RowView {
        path: path.to_owned(),
        title: title.to_owned(),
        display_path: path.to_owned(),
        host: None,
        status: StatusTone::Clean,
        body: RowBody::Loading,
        actions: RecentActions {
            primary: RecentAction::Open,
            secondary: [RecentAction::Remove],
            current: false,
        },
        failure: None,
        last_opened: None,
        open_tab: false,
    }
}

fn wait_local_ready(window: &mut VisualTestContext) {
    settle(window, |cx| support::bounds(cx, REPOSITORY_SIDEBAR_SELECTOR.to_owned()).is_some());
}
