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
    BRANCH_SWITCHER_ID, COMMAND_PANEL_SELECTOR, COMPOSER_DESCRIPTION_ID, COMPOSER_SELECTOR,
    COMPOSER_SUMMARY_ID, DEPENDENCIES_OPEN_ID, DIFF_CLOSE_ID, GRAPH_BRANCH_NAME_ID, GRAPH_FIND_ID,
    INSIGHTS_OPEN_ID, ISSUES_BUTTON_ID, MANAGEMENT_BAR_SELECTOR, MANAGEMENT_PANEL_SELECTOR,
    MANAGEMENT_SUBMIT_ID, MANAGEMENT_SUBTREE_FORM_ID, OPERATIONS_BAR_SELECTOR, REMOTES_SWITCHER_ID,
    REPO_PR_OPEN_ID, REPO_SETTINGS_PANEL_SELECTOR, REPOSITORY_DASHBOARD_ID, REPOSITORY_OPEN_ID,
    REPOSITORY_SIDEBAR_SELECTOR, REPOSITORY_SWITCHER_ID, REPOSITORY_TOOLBAR_SELECTOR,
    SIDEBAR_FILTER_ID, SLUG_BRANCH_MENU, SLUG_BRANCHES, SLUG_COMMIT, SLUG_MENU_COMPARE,
    SLUG_NETWORK_MENU, SLUG_REFRESH, SLUG_SETTINGS, SLUG_SUBTREES, STACK_PANEL_SELECTOR,
    STACK_TOGGLE_ID, SWITCHER_EMPTY_SELECTOR, SWITCHER_TITLE_SELECTOR, VIEW_HISTORY_ID,
    WORKER_INPUT_SELECTOR, WORKER_LAUNCH_SELECTOR, WORKER_PANEL_SELECTOR, WORKING_FILTER_ID,
    command_options_id, command_run_id, commit_row_selector, management_action_id,
    management_tab_id, ref_row_selector, toolbar_action_id, toolbar_menu_item_id,
    uncommitted_row_selector,
};
use gitvane_gpui::jobs::{BackgroundJobs, JobOutcome};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    CommandKind, CommitDrafts, Listing, RemoteHostState, RepositorySurface, RowBody, RowView,
    StatusTone, ToolbarMenu, remote_host_section,
};
use gitvane_gpui::molecules::switcher_item_id;
use gitvane_gpui::remote::{HostSpecsProbe, RemoteRuntime};
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::shortcuts::{APP_SHELL_CONTEXT, FocusNext, FocusPrev};
use gitvane_gpui::theme;
use gitvane_gpui::views::{RepositoryEvent, RepositoryHeader, RepositoryView};
use gpui::prelude::*;
use gpui::{
    AppContext, Context, Entity, Render, TestAppContext, VisualTestContext, Window, div, px,
};
use providers::transport::SpendCaller;
use providers_remote::Cancellation;
use shared_errors::{Error, Result};
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_consent::ResourceBundleStatus;
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};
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
const END_REASON: &str = "worker host went away";
const HOST_USER: &str = "operator";
const HOST_NAME: &str = "consent.example.test";
const HOST_PORT: u16 = 2222;
const HOST_CPUS: u32 = 8;
const HOST_MEMORY_BYTES: u64 = 16 << 30;
const HOST_KERNEL: &str = "Linux 6.8";
const SETTLE_DESCRIPTION: &str = "the view condition";
const FAULT_MESSAGE: &str = "scripted fault";
const OTHER_SESSION_ENDPOINT: &str =
    "remote://20-fixture-session-0001-fixture-incarnation-0001/fixture-grant-0001";

#[derive(Clone, Copy, Default)]
struct Faults {
    origin: bool,
    profiles: bool,
    probe: bool,
    summary: bool,
}
fn fault() -> Error {
    Error::RemoteConnection { message: FAULT_MESSAGE.to_owned() }
}
struct ScriptedSession {
    faults: Faults,
    owner: Mutex<OutputOwner>,
    profile_requests: AtomicUsize,
    lease_requests: AtomicUsize,
    launches: AtomicUsize,
    tasks: Mutex<Vec<String>>,
    acknowledged: AtomicUsize,
    released: AtomicUsize,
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
            RepositoryOperation::WorkerControl(_) => {
                self.profile_requests.fetch_add(1, Ordering::SeqCst);
                if self.faults.profiles { Err(fault()) } else { Ok(success(profiles())) }
            }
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
        if self.faults.origin {
            return Err(fault());
        }
        Ok(origin())
    }

    fn resource_bundle_status(&self) -> ResourceBundleStatus {
        ResourceBundleStatus::Available
    }

    fn subscribe_worker_output(&self, send: SendOutput) -> Result<RemoteWorkerSubscription> {
        self.owner.lock().unwrap().subscribe_channel(send)
    }

    fn acknowledge_worker_output(&self, subscription: u64, delivered: u64) -> Result<()> {
        self.owner.lock().unwrap().acknowledge(subscription, delivered)?;
        self.acknowledged.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn release_worker_output(&self, subscription: u64) -> Result<()> {
        self.owner.lock().unwrap().unsubscribe(subscription);
        self.released.fetch_add(1, Ordering::SeqCst);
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
    probes: ProbeLog,
    runtime: RepositoryRuntime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProbeRecord {
    host: String,
    user: Option<String>,
    port: u16,
}

type ProbeLog = Arc<Mutex<Vec<ProbeRecord>>>;

fn scripted_probe(probes: ProbeLog, fails: bool) -> HostSpecsProbe {
    Arc::new(move |request: RemoteHostSpecsRequest| {
        probes.lock().unwrap().push(ProbeRecord {
            host: request.host().to_owned(),
            user: request.user().map(str::to_owned),
            port: request.port(),
        });
        Box::pin(async move {
            if fails {
                return Err(fault());
            }
            RemoteHostSpecs::new(HOST_CPUS, HOST_MEMORY_BYTES, HOST_KERNEL.to_owned())
                .map_err(|error| Error::RemoteConnection { message: error.to_string() })
        })
    })
}
fn fixture() -> Fixture {
    fixture_with(Faults::default())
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

fn fixture_with(faults: Faults) -> Fixture {
    let tokio = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let session = Arc::new(ScriptedSession {
        faults,
        owner: Mutex::new(OutputOwner::default()),
        profile_requests: AtomicUsize::new(0),
        lease_requests: AtomicUsize::new(0),
        launches: AtomicUsize::new(0),
        tasks: Mutex::new(Vec::new()),
        acknowledged: AtomicUsize::new(0),
        released: AtomicUsize::new(0),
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
    let probes = Arc::new(Mutex::new(Vec::new()));
    let remote = RemoteRuntime::with_reopener(
        tokio.handle().clone(),
        consent,
        reopener,
        scripted_probe(Arc::clone(&probes), faults.probe),
        None,
    );
    let remote = Arc::new(if faults.summary {
        remote.with_host_summary(Arc::new(|_| Err(fault())))
    } else {
        remote
    });
    let dashboard = crate::support::open_session(&tokio, Arc::clone(&database));
    let runtime = provider_wired(
        RepositoryRuntime::new(tokio.handle().clone(), dashboard).with_remote(remote),
        &database,
        root.path(),
    );
    Fixture { _tokio: tokio, _root: root, session, probes, runtime }
}

struct Mounted {
    view: Entity<RepositoryView>,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
}

fn mount(cx: &mut TestAppContext, runtime: RepositoryRuntime) -> Mounted {
    cx.executor().allow_parking();
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let drafts = Rc::new(RefCell::new(CommitDrafts::default()));
    let (shared_messages, shared_jobs) = (messages.clone(), jobs.clone());
    crate::support::install_shortcuts(cx);
    cx.update(gpui_component::init);
    let view = cx.new(|cx| {
        RepositoryView::new(
            runtime,
            ENDPOINT.into(),
            header(Vec::new()),
            shared_messages,
            shared_jobs,
            drafts,
            cx,
        )
    });
    Mounted { view, messages, jobs }
}

#[track_caller]
fn wait_until(
    cx: &mut TestAppContext,
    description: &'static str,
    ready: impl Fn(&mut TestAppContext) -> bool,
) {
    let background = cx.executor();
    let foreground = cx.foreground_executor().clone();
    wait_support::block_until(&background, &foreground, description, || ready(cx));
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

fn profile_job_finished(mounted: &Mounted, cx: &TestAppContext) -> bool {
    mounted.jobs.read_with(cx, |jobs, _| {
        jobs.finished().iter().any(|job| {
            job.label.as_ref() == copy::JOB_LOADING_WORKER_PROFILES
                && job.outcome == JobOutcome::Finished
        })
    })
}

#[test]
fn profiles_and_leases_load_through_the_live_session() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let mounted = mount(&mut cx, fixture.runtime.clone());
    wait_until(&mut cx, "profiles job finished", |cx| profile_job_finished(&mounted, cx));
    wait_until(&mut cx, "lease check", |_| {
        fixture.session.lease_requests.load(Ordering::SeqCst) > 0
    });
    assert!(fixture.session.profile_requests.load(Ordering::SeqCst) > 0);
    let summaries: Vec<String> = mounted.messages.read_with(&cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
    });
    for refused in
        [copy::WORKER_CONNECT_FAILED, copy::WORKER_PROFILES_FAILED, copy::WORKER_LEASES_FAILED]
    {
        assert!(!summaries.iter().any(|summary| summary == refused));
    }
    drop(mounted.view);
}

#[test]
fn delivered_output_is_acknowledged() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let mounted = mount(&mut cx, fixture.runtime.clone());
    wait_until(&mut cx, "profiles job finished", |cx| profile_job_finished(&mounted, cx));
    fixture.session.owner.lock().unwrap().deliver(output_event()).unwrap();
    wait_until(&mut cx, "acknowledgement", |_| {
        fixture.session.acknowledged.load(Ordering::SeqCst) > 0
    });
    assert_eq!(fixture.session.acknowledged.load(Ordering::SeqCst), 1);
    let acknowledge_failures = mounted.messages.read_with(&cx, |messages, _| {
        messages
            .entries()
            .iter()
            .filter(|entry| entry.summary.as_ref() == copy::WORKER_ACKNOWLEDGE_FAILED)
            .count()
    });
    assert_eq!(acknowledge_failures, 0);
    drop(mounted.view);
}

#[test]
fn ended_output_reports_the_reason_to_the_message_centre() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let mounted = mount(&mut cx, fixture.runtime.clone());
    wait_until(&mut cx, "profiles job finished", |cx| profile_job_finished(&mounted, cx));
    fixture.session.owner.lock().unwrap().end(END_REASON.to_owned());
    wait_until(&mut cx, "interruption message", |cx| {
        mounted.messages.read_with(cx, |messages, _| {
            messages.entries().iter().any(|entry| {
                entry.summary.as_ref() == copy::WORKER_INTERRUPTED
                    && entry.detail.as_deref() == Some(END_REASON)
            })
        })
    });
    drop(mounted.view);
}

#[test]
fn dropping_the_view_releases_the_subscription() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let mounted = mount(&mut cx, fixture.runtime.clone());
    wait_until(&mut cx, "profiles job finished", |cx| profile_job_finished(&mounted, cx));
    assert_eq!(fixture.session.released.load(Ordering::SeqCst), 0);
    drop(mounted.view);
    cx.update(|_| ());
    assert_eq!(fixture.session.released.load(Ordering::SeqCst), 1);
    let (send, _events) = tokio::sync::mpsc::unbounded_channel();
    let resubscribed = fixture
        .session
        .subscribe_worker_output(Arc::new(move |event| {
            send.send(event).map_err(|_| shared_errors::RemoteConnectError::SupervisorStopped)
        }))
        .unwrap();
    assert!(resubscribed.id > 0);
}

fn mount_in_window(
    cx: &mut TestAppContext,
    runtime: RepositoryRuntime,
) -> (Mounted, &mut VisualTestContext) {
    mount_path_in_window(cx, runtime, ENDPOINT.into())
}

fn mount_path_in_window(
    cx: &mut TestAppContext,
    runtime: RepositoryRuntime,
    path: PathBuf,
) -> (Mounted, &mut VisualTestContext) {
    mount_with_recents(cx, runtime, path, Vec::new())
}

fn header(recents: Vec<RowView>) -> RepositoryHeader {
    RepositoryHeader { label: "repository".into(), location: None, recents }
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

struct ShellFrame {
    child: Entity<RepositoryView>,
}

impl Render for ShellFrame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .key_context(APP_SHELL_CONTEXT)
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, window, cx| window.focus_prev(cx)))
            .child(self.child.clone())
    }
}

fn mount_with_recents(
    cx: &mut TestAppContext,
    runtime: RepositoryRuntime,
    path: PathBuf,
    recents: Vec<RowView>,
) -> (Mounted, &mut VisualTestContext) {
    cx.executor().allow_parking();
    crate::support::install_shortcuts(cx);
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let drafts = Rc::new(RefCell::new(CommitDrafts::default()));
    let (shared_messages, shared_jobs) = (messages.clone(), jobs.clone());
    cx.update(gpui_component::init);
    let (frame, window) = cx.add_window_view(|_, cx| ShellFrame {
        child: cx.new(|cx| {
            RepositoryView::new(
                runtime,
                path,
                header(recents),
                shared_messages,
                shared_jobs,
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
fn an_unsupported_repository_load_reports_without_blocking_the_workers_panel() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    assert!(support::bounds(window, WORKER_PANEL_SELECTOR.to_owned()).is_none());
    mounted.view.update(window, |view, cx| view.open_workers(cx));
    settle(window, |cx| support::bounds(cx, WORKER_PANEL_SELECTOR.to_owned()).is_some());
    assert!(fixture.session.profile_requests.load(Ordering::SeqCst) > 0);
    let detail = Error::RepositoryEndpointUnsupported { scheme: "remote" }.to_string();
    wait_for_entry(&mounted, window, copy::REPOSITORY_LOAD_FAILED);
    assert_eq!(entries_for(&mounted, window, copy::REPOSITORY_LOAD_FAILED), vec![Some(detail)]);
    drop(mounted.view);
}

#[test]
fn a_remote_endpoint_renders_the_remote_host_section_in_the_sidebar() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    settle(window, |cx| {
        mounted
            .view
            .read_with(cx, |view, _| view.host().ready().is_some_and(|host| host.specs.is_some()))
    });
    let host = mounted.view.read_with(window, |view, _| view.host().ready().cloned()).unwrap();
    let section = remote_host_section(&host);
    let rows = &section.groups[0].rows;
    assert!(!rows.is_empty());
    let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
    let separator = copy::DETAIL_SEPARATOR;
    assert_eq!(
        labels,
        vec![
            copy::host_daemon(DAEMON_VERSION),
            copy::host_repositories(1),
            format!("{HOST_CPUS} cores{separator}16.0 GiB{separator}{HOST_KERNEL}"),
        ]
    );
    let selectors: Vec<String> = rows.iter().map(|row| ref_row_selector(&row.id)).collect();
    settle(window, |cx| {
        support::bounds(cx, REPOSITORY_SIDEBAR_SELECTOR.to_owned()).is_some()
            && selectors.iter().all(|row| support::bounds(cx, row.clone()).is_some())
    });
    let probes = fixture.probes.lock().unwrap().clone();
    assert_eq!(
        probes,
        vec![ProbeRecord {
            host: HOST_NAME.to_owned(),
            user: Some(HOST_USER.to_owned()),
            port: HOST_PORT,
        }]
    );
    let posted = summaries(&mounted, window);
    assert!(!posted.iter().any(|summary| summary == copy::HOST_SUMMARY_FAILED));
    drop(mounted.view);
}

#[test]
fn the_toolbar_and_the_sidebar_float_as_islands_separated_by_the_gap() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    settle(window, |cx| {
        support::bounds(cx, REPOSITORY_TOOLBAR_SELECTOR.to_owned()).is_some()
            && support::bounds(cx, REPOSITORY_SIDEBAR_SELECTOR.to_owned()).is_some()
    });
    let toolbar = support::bounds(window, REPOSITORY_TOOLBAR_SELECTOR.to_owned());
    let sidebar = support::bounds(window, REPOSITORY_SIDEBAR_SELECTOR.to_owned());
    assert!(toolbar.is_some() && sidebar.is_some());
    if let (Some(toolbar), Some(sidebar)) = (toolbar, sidebar) {
        assert_eq!(sidebar.top() - toolbar.bottom(), gpui::px(theme::ISLAND_GAP_PX));
    }
    drop(mounted.view);
}

#[test]
fn launching_through_the_mounted_panel_reaches_the_session() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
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

fn repository_loads_finished(mounted: &Mounted, cx: &VisualTestContext) -> usize {
    mounted.jobs.read_with(cx, |jobs, _| {
        jobs.finished().iter().filter(|job| job.label == copy::JOB_LOADING_REPOSITORY).count()
    })
}

#[test]
fn the_refresh_action_requests_a_repository_reload() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_path_in_window(
        &mut cx,
        fixture.runtime.clone(),
        fixture.repository.path().to_path_buf(),
    );
    settle(window, |cx| support::bounds(cx, toolbar_action_id(SLUG_REFRESH).to_string()).is_some());
    let initial = 1;
    settle(window, |cx| repository_loads_finished(&mounted, cx) >= initial);
    let before = repository_loads_finished(&mounted, window);
    settle(window, |cx| {
        click_support::click(cx, toolbar_action_id(SLUG_REFRESH).to_string());
        repository_loads_finished(&mounted, cx) > before
    });
    assert!(repository_loads_finished(&mounted, window) > before);
    drop(mounted.view);
}

#[test]
fn the_gear_opens_repository_settings() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| {
        support::bounds(cx, toolbar_action_id(SLUG_SETTINGS).to_string()).is_some()
    });
    assert!(support::bounds(window, REPO_SETTINGS_PANEL_SELECTOR.to_owned()).is_none());
    click_support::click(window, toolbar_action_id(SLUG_SETTINGS).to_string());
    settle(window, |cx| support::bounds(cx, REPO_SETTINGS_PANEL_SELECTOR.to_owned()).is_some());
    drop(mounted.view);
}

const WIDE_WINDOW_WIDTH_PX: f32 = theme::TOOLBAR_COMPACT_BELOW_PX + 100.0;
const COMPACT_WINDOW_WIDTH_PX: f32 = theme::TOOLBAR_COMPACT_BELOW_PX - 400.0;
const TOOLBAR_WINDOW_HEIGHT_PX: f32 = 900.0;

fn resize_window(window: &mut VisualTestContext, width_px: f32) {
    window.simulate_resize(gpui::size(px(width_px), px(TOOLBAR_WINDOW_HEIGHT_PX)));
    support::redraw(window);
}

fn wait_local_ready(window: &mut VisualTestContext) {
    settle(window, |cx| support::bounds(cx, REPOSITORY_SIDEBAR_SELECTOR.to_owned()).is_some());
}

fn menu_item_ids(menu: ToolbarMenu) -> Vec<String> {
    let ids: Vec<String> =
        menu.items().iter().map(|item| toolbar_menu_item_id(&item.slug).to_string()).collect();
    assert!(!ids.is_empty());
    ids
}

fn open_toolbar_menu(window: &mut VisualTestContext, menu: ToolbarMenu) {
    let ids = menu_item_ids(menu);
    click_support::click(window, toolbar_action_id(menu.slug()).to_string());
    settle(window, |cx| support::bounds(cx, ids[0].clone()).is_some());
}

#[test]
fn the_wide_toolbar_island_holds_commit_and_icon_split_buttons_and_no_idle_operations_bar() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| support::bounds(cx, toolbar_action_id(SLUG_REFRESH).to_string()).is_some());
    let toolbar = support::bounds(window, REPOSITORY_TOOLBAR_SELECTOR.to_owned()).unwrap();
    let mut selectors: Vec<String> = CommandKind::ALL
        .iter()
        .flat_map(|kind| [command_run_id(kind.slug()), command_options_id(kind.slug())])
        .map(|id| id.to_string())
        .collect();
    selectors.extend([
        toolbar_action_id(SLUG_COMMIT).to_string(),
        toolbar_action_id(SLUG_BRANCHES).to_string(),
        toolbar_action_id(SLUG_BRANCH_MENU).to_string(),
    ]);
    assert_eq!(selectors.len(), CommandKind::ALL.len() * 2 + 3);
    for selector in selectors {
        let button = support::bounds(window, selector.clone()).unwrap();
        assert!(toolbar.contains(&button.center()), "{selector} sits inside the island");
    }
    assert!(support::bounds(window, toolbar_action_id(SLUG_NETWORK_MENU).to_string()).is_none());
    assert!(support::bounds(window, OPERATIONS_BAR_SELECTOR.to_owned()).is_none());
    assert!(support::bounds(window, MANAGEMENT_BAR_SELECTOR.to_owned()).is_none());
    assert!(toolbar.size.height >= px(theme::CONTROL_H_LG_PX));
    drop(mounted.view);
}

#[test]
fn the_compact_toolbar_keeps_commit_branch_and_one_fetch_split_with_a_network_menu() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, COMPACT_WINDOW_WIDTH_PX);
    settle(window, |cx| {
        support::bounds(cx, toolbar_action_id(SLUG_NETWORK_MENU).to_string()).is_some()
    });
    let present = [
        toolbar_action_id(SLUG_COMMIT).to_string(),
        toolbar_action_id(SLUG_BRANCHES).to_string(),
        toolbar_action_id(SLUG_BRANCH_MENU).to_string(),
        command_run_id(CommandKind::Fetch.slug()).to_string(),
    ];
    for selector in present {
        assert!(support::bounds(window, selector.clone()).is_some(), "{selector} renders");
    }
    let hidden: Vec<String> = [CommandKind::Pull, CommandKind::Push]
        .iter()
        .flat_map(|kind| [command_run_id(kind.slug()), command_options_id(kind.slug())])
        .chain([command_options_id(CommandKind::Fetch.slug())])
        .map(|id| id.to_string())
        .collect();
    assert_eq!(hidden.len(), 5);
    for selector in hidden {
        assert!(support::bounds(window, selector.clone()).is_none(), "{selector} is in the menu");
    }
    let items = menu_item_ids(ToolbarMenu::Network);
    assert!(support::bounds(window, items[0].clone()).is_none());
    open_toolbar_menu(window, ToolbarMenu::Network);
    for item in &items {
        assert!(support::bounds(window, item.clone()).is_some(), "{item} lists in the menu");
    }
    assert_eq!(items.len(), 5);
    click_support::click(
        window,
        toolbar_menu_item_id(&gitvane_gpui::element_ids::menu_options_slug(
            CommandKind::Pull.slug(),
        ))
        .to_string(),
    );
    settle(window, |cx| support::bounds(cx, COMMAND_PANEL_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, items[0].clone()).is_none());
    drop(mounted.view);
}

#[test]
fn the_branch_menu_lists_branch_and_operation_actions_and_new_branch_opens_the_inline_form() {
    let fixture = local_fixture();
    commit_empty(fixture.repository.path(), "first");
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| {
        support::bounds(cx, toolbar_action_id(SLUG_BRANCH_MENU).to_string()).is_some()
    });
    let items = menu_item_ids(ToolbarMenu::Branch);
    assert_eq!(items.len(), 7);
    assert!(support::bounds(window, OPERATIONS_BAR_SELECTOR.to_owned()).is_none());
    open_toolbar_menu(window, ToolbarMenu::Branch);
    for item in &items {
        assert!(support::bounds(window, item.clone()).is_some(), "{item} lists in the menu");
    }
    click_support::click(window, items[0].clone());
    settle(window, |cx| support::bounds(cx, GRAPH_BRANCH_NAME_ID.to_owned()).is_some());
    assert!(support::bounds(window, MANAGEMENT_PANEL_SELECTOR.to_owned()).is_none());
    assert!(support::bounds(window, items[0].clone()).is_none());
    drop(mounted.view);
}

#[test]
fn the_compare_with_current_menu_item_refuses_without_a_selected_commit() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| {
        support::bounds(cx, toolbar_action_id(SLUG_BRANCH_MENU).to_string()).is_some()
    });
    let items = menu_item_ids(ToolbarMenu::Branch);
    let compare = toolbar_menu_item_id(SLUG_MENU_COMPARE).to_string();
    assert!(items.contains(&compare));
    assert!(summaries(&mounted, window).is_empty());
    open_toolbar_menu(window, ToolbarMenu::Branch);
    click_support::click(window, compare);
    settle(window, |cx| !summaries(&mounted, cx).is_empty());
    assert!(summaries(&mounted, window).contains(&copy::COMPARE_NEEDS_COMMIT.to_owned()));
    drop(mounted.view);
}

#[test]
fn the_toolbar_commit_button_reveals_the_inline_composer() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    settle(window, |cx| support::bounds(cx, toolbar_action_id(SLUG_COMMIT).to_string()).is_some());
    click_support::click(window, toolbar_action_id(SLUG_COMMIT).to_string());
    settle(window, |cx| support::bounds(cx, COMPOSER_SELECTOR.to_owned()).is_some());
    drop(mounted.view);
}

#[test]
fn the_branch_button_opens_an_inline_form() {
    let fixture = local_fixture();
    commit_empty(fixture.repository.path(), "first");
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    settle(window, |cx| {
        support::bounds(cx, toolbar_action_id(SLUG_BRANCHES).to_string()).is_some()
    });
    assert!(support::bounds(window, MANAGEMENT_BAR_SELECTOR.to_owned()).is_none());
    click_support::click(window, toolbar_action_id(SLUG_BRANCHES).to_string());
    settle(window, |cx| support::bounds(cx, GRAPH_BRANCH_NAME_ID.to_owned()).is_some());
    assert!(support::bounds(window, MANAGEMENT_BAR_SELECTOR.to_owned()).is_none());
    drop(mounted.view);
}

const SUBTREE_SPLIT: &str = "abababababababababababababababababababab";
const SUBTREE_PREFIX: &str = "vendor/tool";
const FIXTURE_IDENTITY: [&str; 4] =
    ["-c", "user.name=fixture", "-c", "user.email=fixture@example.test"];
fn commit_subtree_without_remote(repository: &Path) {
    let message = format!(
        "Add '{SUBTREE_PREFIX}/' from commit '{SUBTREE_SPLIT}'\n\n\
         git-subtree-dir: {SUBTREE_PREFIX}\n\
         git-subtree-split: {SUBTREE_SPLIT}\n"
    );
    let status = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(FIXTURE_IDENTITY)
        .args(["commit", "--allow-empty", "-m"])
        .arg(message)
        .status()
        .unwrap();
    assert!(status.success());
}
fn open_management_tab(mounted: &Mounted, window: &mut VisualTestContext, slug: &str) {
    wait_local_ready(window);
    mounted.view.update(window, |view, cx| view.open_surface(RepositorySurface::Stashes, cx));
    settle(window, |cx| support::bounds(cx, MANAGEMENT_PANEL_SELECTOR.to_owned()).is_some());
    settle(window, |cx| support::bounds(cx, management_tab_id(slug).to_string()).is_some());
    settle(window, |cx| {
        click_support::click(cx, management_tab_id(slug).to_string());
        support::bounds(cx, MANAGEMENT_PANEL_SELECTOR.to_owned()).is_some()
    });
}
fn mount_local<'a>(
    fixture: &LocalFixture,
    cx: &'a mut TestAppContext,
) -> (Mounted, &'a mut VisualTestContext) {
    mount_path_in_window(cx, fixture.runtime.clone(), fixture.repository.path().to_path_buf())
}

fn mount_local_with_recents<'a>(
    fixture: &LocalFixture,
    cx: &'a mut TestAppContext,
    recents: Vec<RowView>,
) -> (Mounted, &'a mut VisualTestContext) {
    mount_with_recents(
        cx,
        fixture.runtime.clone(),
        fixture.repository.path().to_path_buf(),
        recents,
    )
}
fn wait_for_summary(mounted: &Mounted, window: &mut VisualTestContext, line: &str) {
    settle(window, |cx| summaries(mounted, cx).iter().any(|summary| summary == line));
}
#[test]
fn the_add_subtree_arm_refuses_an_unfilled_draft_to_the_message_centre() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    open_management_tab(&mounted, window, SLUG_SUBTREES);
    assert!(summaries(&mounted, window).is_empty());
    settle(window, |cx| support::bounds(cx, MANAGEMENT_SUBTREE_FORM_ID.to_owned()).is_some());
    click_support::click(window, MANAGEMENT_SUBTREE_FORM_ID.to_owned());
    settle(window, |cx| support::bounds(cx, MANAGEMENT_SUBMIT_ID.to_owned()).is_some());
    click_support::click(window, MANAGEMENT_SUBMIT_ID.to_owned());
    wait_for_summary(&mounted, window, copy::REFUSAL_SUBTREE_SPEC);
    drop(mounted.view);
}
#[test]
fn the_pull_subtree_arm_refuses_a_row_without_a_recorded_remote() {
    let fixture = local_fixture();
    commit_subtree_without_remote(fixture.repository.path());
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    open_management_tab(&mounted, window, SLUG_SUBTREES);
    let pull = management_action_id(0, copy::SUBTREE_PULL).to_string();
    settle(window, |cx| support::bounds(cx, pull.clone()).is_some());
    assert!(summaries(&mounted, window).is_empty());
    click_support::click(window, pull.clone());
    click_support::click(window, pull);
    wait_for_summary(&mounted, window, copy::REFUSAL_NO_SUBTREE_REMOTE);
    drop(mounted.view);
}
#[test]
fn the_create_branch_arm_refuses_an_empty_name_to_the_message_centre() {
    let fixture = local_fixture();
    commit_empty(fixture.repository.path(), "first");
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    click_support::click(window, toolbar_action_id(SLUG_BRANCHES).to_string());
    settle(window, |cx| support::bounds(cx, GRAPH_BRANCH_NAME_ID.to_owned()).is_some());
    assert!(summaries(&mounted, window).is_empty());
    window.simulate_keystrokes("enter");
    wait_for_summary(&mounted, window, copy::REFUSAL_NAME_EMPTY);
    drop(mounted.view);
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

fn entries_for(mounted: &Mounted, cx: &VisualTestContext, summary: &str) -> Vec<Option<String>> {
    mounted.messages.read_with(cx, |messages, _| {
        messages
            .entries()
            .iter()
            .filter(|entry| entry.summary.as_ref() == summary)
            .map(|entry| entry.detail.as_deref().map(str::to_owned))
            .collect()
    })
}
fn wait_for_entry(mounted: &Mounted, window: &mut VisualTestContext, summary: &str) {
    settle(window, |cx| !entries_for(mounted, cx, summary).is_empty());
}
#[test]
fn a_failed_specs_probe_reports_and_marks_the_specs_unavailable() {
    let fixture = fixture_with(Faults { probe: true, ..Faults::default() });
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    wait_for_entry(&mounted, window, copy::HOST_SPECS_LOAD_FAILED);
    let host = mounted.view.read_with(window, |view, _| view.host().ready().cloned()).unwrap();
    assert!(matches!(host.specs, Some(Listing::Unavailable(_))));
    let section = remote_host_section(&host);
    let rows = &section.groups[0].rows;
    assert!(!rows.is_empty());
    assert_eq!(rows.last().map(|row| row.label.as_str()), Some(copy::HOST_SPECS_UNAVAILABLE));
    assert_eq!(fixture.probes.lock().unwrap().len(), 1);
    let posted = entries_for(&mounted, window, copy::HOST_SPECS_LOAD_FAILED);
    assert_eq!(posted, vec![Some(FAULT_MESSAGE.to_owned())]);
    drop(mounted.view);
}
#[test]
fn a_failed_worker_session_open_reports_and_renders_no_panel() {
    let fixture = fixture_with(Faults { origin: true, ..Faults::default() });
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    wait_for_entry(&mounted, window, copy::WORKER_CONNECT_FAILED);
    let posted = entries_for(&mounted, window, copy::WORKER_CONNECT_FAILED);
    assert_eq!(posted, vec![Some(FAULT_MESSAGE.to_owned())]);
    mounted.view.update(window, |view, cx| view.open_workers(cx));
    window.run_until_parked();
    assert_eq!(fixture.session.profile_requests.load(Ordering::SeqCst), 0);
    assert!(support::bounds(window, WORKER_PANEL_SELECTOR.to_owned()).is_none());
    assert!(mounted.view.read_with(window, |view, _| view.host().ready().is_some()));
    drop(mounted.view);
}
#[test]
fn a_failed_worker_listing_reports_to_the_message_centre() {
    let fixture = fixture_with(Faults { profiles: true, ..Faults::default() });
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    wait_for_entry(&mounted, window, copy::WORKER_PROFILES_FAILED);
    assert!(fixture.session.profile_requests.load(Ordering::SeqCst) > 0);
    let posted = entries_for(&mounted, window, copy::WORKER_PROFILES_FAILED);
    assert_eq!(posted.len(), 1);
    assert!(
        posted.iter().all(|detail| detail.as_deref().is_some_and(|d| d.contains(FAULT_MESSAGE)))
    );
    assert!(entries_for(&mounted, window, copy::WORKER_CONNECT_FAILED).is_empty());
    assert!(mounted.view.read_with(window, |view, _| view.host().ready().is_some()));
    drop(mounted.view);
}
#[test]
fn a_missing_session_is_a_typed_no_session_state_not_a_failure() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) =
        mount_path_in_window(&mut cx, fixture.runtime.clone(), OTHER_SESSION_ENDPOINT.into());
    wait_for_entry(&mounted, window, copy::WORKER_CONNECT_FAILED);
    let state = mounted.view.read_with(window, |view, _| view.host().clone());
    assert!(matches!(state, RemoteHostState::NoSession));
    assert!(state.section().is_none());
    assert!(entries_for(&mounted, window, copy::HOST_SUMMARY_FAILED).is_empty());
    drop(mounted.view);
}
#[test]
fn a_failed_host_summary_keeps_the_section_typed_unavailable() {
    let fixture = fixture_with(Faults { summary: true, ..Faults::default() });
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    wait_for_entry(&mounted, window, copy::HOST_SUMMARY_FAILED);
    let state = mounted.view.read_with(window, |view, _| view.host().clone());
    assert!(matches!(state, RemoteHostState::Unavailable));
    let section = state.section().unwrap();
    let rows = &section.groups[0].rows;
    assert!(!rows.is_empty());
    assert_eq!(
        rows.iter().map(|row| row.label.as_str()).collect::<Vec<_>>(),
        vec![copy::HOST_UNAVAILABLE]
    );
    assert_eq!(
        entries_for(&mounted, window, copy::HOST_SUMMARY_FAILED),
        vec![Some(FAULT_MESSAGE.to_owned())]
    );
    assert!(fixture.probes.lock().unwrap().is_empty());
    drop(mounted.view);
}
#[test]
fn an_unavailable_host_state_renders_one_typed_note() {
    let state = RemoteHostState::Unavailable;
    assert!(state.ready().is_none());
    let section = state.section().unwrap();
    let labels: Vec<&str> = section
        .groups
        .iter()
        .flat_map(|group| group.rows.iter())
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(labels, vec![copy::HOST_UNAVAILABLE]);
}

#[test]
fn the_toolbar_orders_switchers_segments_actions_network_and_settings_left_to_right() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| {
        support::bounds(cx, toolbar_action_id(SLUG_SETTINGS).to_string()).is_some()
    });
    let segments =
        [VIEW_HISTORY_ID, REPO_PR_OPEN_ID, STACK_TOGGLE_ID, ISSUES_BUTTON_ID, INSIGHTS_OPEN_ID];
    let panel_actions = [SLUG_REFRESH, SLUG_COMMIT, SLUG_BRANCHES, SLUG_BRANCH_MENU];
    let ordered: Vec<String> = [REPOSITORY_SWITCHER_ID, BRANCH_SWITCHER_ID]
        .into_iter()
        .map(str::to_owned)
        .chain(segments.into_iter().map(str::to_owned))
        .chain(panel_actions.into_iter().map(|slug| toolbar_action_id(slug).to_string()))
        .chain(CommandKind::ALL.into_iter().map(|kind| command_run_id(kind.slug()).to_string()))
        .chain([REMOTES_SWITCHER_ID.to_owned(), toolbar_action_id(SLUG_SETTINGS).to_string()])
        .collect();
    let expected = 2 + segments.len() + panel_actions.len() + CommandKind::ALL.len() + 2;
    assert_eq!(ordered.len(), expected);
    let present = ordered
        .iter()
        .filter(|selector| support::bounds(window, (*selector).clone()).is_some())
        .count();
    assert_eq!(present, expected);
    let lefts: Vec<_> = ordered
        .iter()
        .map(|selector| support::bounds(window, selector.clone()).unwrap().left())
        .collect();
    for pair in lefts.windows(2) {
        assert!(pair[0] < pair[1], "toolbar order {lefts:?}");
    }
    drop(mounted.view);
}

#[test]
fn the_history_view_returns_on_click_after_another_view_opens() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| support::bounds(cx, STACK_TOGGLE_ID.to_owned()).is_some());
    let history_shown =
        |cx: &mut VisualTestContext| support::bounds(cx, STACK_PANEL_SELECTOR.to_owned()).is_none();
    assert!(history_shown(window));
    click_support::click(window, STACK_TOGGLE_ID.to_owned());
    settle(window, |cx| support::bounds(cx, STACK_PANEL_SELECTOR.to_owned()).is_some());
    assert!(!history_shown(window));
    click_support::click(window, VIEW_HISTORY_ID.to_owned());
    settle(window, |cx| support::bounds(cx, STACK_PANEL_SELECTOR.to_owned()).is_none());
    assert!(history_shown(window));
    drop(mounted.view);
}

const TAB_PRESSES: usize = 48;

fn focused_id(window: &mut VisualTestContext) -> Option<gpui::FocusHandle> {
    window.update(|window, cx| window.focused(cx))
}

#[test]
fn tab_and_shift_tab_walk_every_toolbar_control() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| {
        support::bounds(cx, toolbar_action_id(SLUG_SETTINGS).to_string()).is_some()
    });
    let toolbar = support::bounds(window, REPOSITORY_TOOLBAR_SELECTOR.to_owned()).unwrap();
    window.simulate_click(toolbar.origin + gpui::point(px(1.0), px(1.0)), gpui::Modifiers::none());
    let required_stops = [
        REPOSITORY_SWITCHER_ID,
        BRANCH_SWITCHER_ID,
        REMOTES_SWITCHER_ID,
        DIFF_CLOSE_ID,
        REPOSITORY_SIDEBAR_SELECTOR,
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(
        [
            VIEW_HISTORY_ID,
            REPO_PR_OPEN_ID,
            STACK_TOGGLE_ID,
            ISSUES_BUTTON_ID,
            INSIGHTS_OPEN_ID,
            DEPENDENCIES_OPEN_ID,
        ]
        .into_iter()
        .map(str::to_owned),
    )
    .chain(
        [SLUG_REFRESH, SLUG_COMMIT, SLUG_BRANCHES, SLUG_BRANCH_MENU, SLUG_SETTINGS]
            .into_iter()
            .map(|slug| toolbar_action_id(slug).to_string()),
    )
    .chain(CommandKind::ALL.into_iter().flat_map(|kind| {
        [command_run_id(kind.slug()).to_string(), command_options_id(kind.slug()).to_string()]
    }))
    .chain(
        [
            SIDEBAR_FILTER_ID,
            GRAPH_FIND_ID,
            WORKING_FILTER_ID,
            COMPOSER_SUMMARY_ID,
            COMPOSER_DESCRIPTION_ID,
        ]
        .into_iter()
        .map(str::to_owned),
    )
    .filter(|selector| support::bounds(window, selector.clone()).is_some())
    .count();
    assert!(required_stops >= 4 + 6 + 5 + 5 + 2 * CommandKind::ALL.len());
    let mut visited = Vec::new();
    for _ in 0..TAB_PRESSES {
        window.simulate_keystrokes("tab");
        let handle = focused_id(window).expect("a toolbar control holds focus");
        if !visited.contains(&handle) {
            visited.push(handle);
        }
    }
    assert_eq!(visited.len(), required_stops, "tab stops {}", visited.len());
    assert!(visited.len() < TAB_PRESSES, "tab stops {}", visited.len());
    let anchor = focused_id(window);
    for _ in 0..visited.len() {
        window.simulate_keystrokes("tab");
    }
    assert_eq!(focused_id(window), anchor);
    window.simulate_keystrokes("tab");
    let forward = focused_id(window);
    window.simulate_keystrokes("tab");
    let after = focused_id(window);
    assert_ne!(forward, after);
    window.simulate_keystrokes("shift-tab");
    assert_eq!(focused_id(window), forward);
    drop(mounted.view);
}

#[test]
fn the_repository_switcher_lists_recents_and_opens_the_chosen_one() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let other = PathBuf::from("/recent/other-repository");
    let current = fixture.repository.path().to_path_buf();
    let recents = vec![
        recent_row(&other.to_string_lossy(), "other-repository"),
        recent_row(&current.to_string_lossy(), "current-repository"),
    ];
    let (mounted, window) = mount_local_with_recents(&fixture, &mut cx, recents);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    let events: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = Rc::clone(&events);
    let _subscription = window.update(|_, cx| {
        cx.subscribe(&mounted.view, move |_, event: &RepositoryEvent, _| {
            let entry = match event {
                RepositoryEvent::OpenRecent(path) => format!("recent:{path}"),
                RepositoryEvent::PickRepository => "pick".to_owned(),
                RepositoryEvent::Closed => "closed".to_owned(),
                RepositoryEvent::AccountsChanged => "accounts".to_owned(),
                RepositoryEvent::Open(path) => format!("open:{}", path.display()),
                RepositoryEvent::OpenSubmodule(path) => format!("submodule:{}", path.display()),
                RepositoryEvent::OpenDependencySettings => "dependency-settings".to_owned(),
                RepositoryEvent::OpenAccountSettings => "account-settings".to_owned(),
                RepositoryEvent::PrepareAgentFlow(draft) => format!("flow:{}", draft.title),
                RepositoryEvent::RemoveRecent(path) => format!("remove:{path}"),
                RepositoryEvent::OpenReview(target) => format!("review:{}", target.number),
                RepositoryEvent::OpenSavedPullRequestView(id) => {
                    format!("saved-pull-request-view:{id}")
                }
                RepositoryEvent::PreviewOpened => "preview-opened".to_owned(),
                RepositoryEvent::RunAgentOnWorktree(base) => {
                    format!("run-agent:{}", base.path().display())
                }
                RepositoryEvent::WorkingTreeChanged => return,
            };
            seen.borrow_mut().push(entry);
        })
    });
    let recent_item = switcher_item_id(&REPOSITORY_SWITCHER_ID.into(), 0).to_string();
    assert!(support::bounds(window, recent_item.clone()).is_none());
    click_support::click(window, REPOSITORY_SWITCHER_ID.to_owned());
    settle(window, |cx| support::bounds(cx, recent_item.clone()).is_some());
    assert!(support::bounds(window, REPOSITORY_OPEN_ID.to_owned()).is_some());
    assert!(support::bounds(window, REPOSITORY_DASHBOARD_ID.to_owned()).is_some());
    assert!(support::bounds(window, SWITCHER_EMPTY_SELECTOR.to_owned()).is_none());
    click_support::click(window, recent_item.clone());
    window.run_until_parked();
    assert_eq!(events.borrow().as_slice(), [format!("recent:{}", other.display())]);
    assert!(support::bounds(window, recent_item).is_none());
    click_support::click(window, REPOSITORY_SWITCHER_ID.to_owned());
    settle(window, |cx| support::bounds(cx, REPOSITORY_OPEN_ID.to_owned()).is_some());
    click_support::click(window, REPOSITORY_OPEN_ID.to_owned());
    window.run_until_parked();
    assert_eq!(events.borrow().last().map(String::as_str), Some("pick"));
    drop(mounted.view);
}

#[test]
fn the_repository_switcher_follows_recents_pushed_while_it_is_open() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    click_support::click(window, REPOSITORY_SWITCHER_ID.to_owned());
    settle(window, |cx| support::bounds(cx, SWITCHER_EMPTY_SELECTOR.to_owned()).is_some());
    let recent_item = switcher_item_id(&REPOSITORY_SWITCHER_ID.into(), 0).to_string();
    assert!(support::bounds(window, recent_item.clone()).is_none());
    let pushed = vec![recent_row("/recent/pushed-repository", "pushed-repository")];
    window.update(|_, cx| mounted.view.update(cx, |view, cx| view.set_recents(pushed, cx)));
    settle(window, |cx| support::bounds(cx, recent_item.clone()).is_some());
    assert!(support::bounds(window, SWITCHER_EMPTY_SELECTOR.to_owned()).is_none());
    drop(mounted.view);
}

#[test]
fn the_repository_switcher_shows_its_empty_state_without_recents() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    click_support::click(window, REPOSITORY_SWITCHER_ID.to_owned());
    settle(window, |cx| support::bounds(cx, SWITCHER_EMPTY_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, REPOSITORY_OPEN_ID.to_owned()).is_some());
    drop(mounted.view);
}

#[test]
fn the_branch_switcher_shows_the_empty_state_before_any_branch() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| support::bounds(cx, BRANCH_SWITCHER_ID.to_owned()).is_some());
    click_support::click(window, BRANCH_SWITCHER_ID.to_owned());
    settle(window, |cx| support::bounds(cx, SWITCHER_EMPTY_SELECTOR.to_owned()).is_some());
    drop(mounted.view);
}

#[test]
fn each_switcher_panel_opens_with_its_title_header() {
    let fixture = local_fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_local(&fixture, &mut cx);
    wait_local_ready(window);
    resize_window(window, WIDE_WINDOW_WIDTH_PX);
    settle(window, |cx| support::bounds(cx, BRANCH_SWITCHER_ID.to_owned()).is_some());
    let triggers = [REPOSITORY_SWITCHER_ID, BRANCH_SWITCHER_ID];
    for trigger in triggers {
        assert!(support::bounds(window, SWITCHER_TITLE_SELECTOR.to_owned()).is_none());
        click_support::click(window, trigger.to_owned());
        settle(window, |cx| support::bounds(cx, SWITCHER_TITLE_SELECTOR.to_owned()).is_some());
        click_support::click(window, trigger.to_owned());
        settle(window, |cx| support::bounds(cx, SWITCHER_TITLE_SELECTOR.to_owned()).is_none());
    }
    drop(mounted.view);
}

#[test]
fn the_switcher_tooltips_carry_the_repository_and_branch_identity() {
    assert_eq!(
        copy::repository_switcher_tooltip("gitvane", "~/dev/gitvane"),
        "Switch repository\ngitvane\n~/dev/gitvane"
    );
    assert_eq!(copy::branch_switcher_tooltip("main"), "Switch branch\nmain");
    assert_eq!(
        copy::worktree_choice_tooltip("feature", "/trees/feature"),
        "feature\n/trees/feature"
    );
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
    let (mounted, window) = mount_path_in_window(&mut cx, fixture.runtime.clone(), repository);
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
||||||| ee3548f839

#[test]
fn oversized_worker_input_posts_a_refusal_and_preserves_the_previous_task() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (mounted, window) = mount_in_window(&mut cx, fixture.runtime.clone());
    mounted.view.update(window, |view, cx| view.open_workers(cx));
    settle(window, |cx| {
        support::bounds(cx, WORKER_LAUNCH_SELECTOR.to_owned()).is_some()
            && fixture.session.lease_requests.load(Ordering::SeqCst) > 0
    });
    click_support::click(window, WORKER_INPUT_SELECTOR.to_owned());
    window.simulate_input(TYPED_INPUT);
    window.simulate_input(&"x".repeat(shared_types::remote_workers::MAX_WORKER_TASK_INPUT_BYTES));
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
