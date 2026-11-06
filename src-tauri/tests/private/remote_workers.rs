use super::routing::{
    RemoteRoute, break_remote_lease, launch_worker, list_leases, list_worker_profiles,
};
use super::service::{RegisteredRemoteWindow, RemoteConnectionService, RemoteTransportConfig};
use super::tests::{
    Handler, ServiceFixture, isolated_arc_registry, service_connector_with, service_window,
};
use super::workers::{
    Delivery, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS, OutputOwner, RemoteWorkerLaunch,
    RemoteWorkerOrigin, RemoteWorkerOutcome, RemoteWorkerOutputEvent, RemoteWorkerOutputUpdate,
    RemoteWorkerProfile, RemoteWorkerStream, RemoteWorkerSubscription, SendOutput, Source,
};
use super::*;
use providers_remote::{
    DaemonDeploymentConsent, InvalidationReceiver, ReadHandler, TerminalReceipt, TransportLimits,
    WorkerFrameReceiver, WorkerFrameSink, worker_frame_channel,
};
use shared_errors::{Error, RemoteConnectError, Result as BackendResult};
use shared_types::endpoint::REMOTE_SCHEME;
use shared_types::remote_catalog::RepositoryGrants;
use shared_types::remote_connect::decode_remote_connect_intent;
use shared_types::remote_leases::{LeaseControlResult, RemoteLeaseId, RemoteLeaseList};
use shared_types::remote_protocol::{
    ProtocolText, RemoteSessionId, RequestId, RpcRequest, ServerWelcome,
};
use shared_types::remote_workers::{
    WORKER_OUTPUT_UNREGISTERED_LEASE, WorkerControlResult, WorkerOutcome, WorkerOutputText,
    WorkerOutputUpdate, WorkerProfile, WorkerProfileId, WorkerProfileLabel, WorkerProfileList,
    WorkerStream, WorkerTaskInput,
};
use shared_types::{AgentLeaseStatus, AgentWorktreeLease};
use std::sync::atomic::AtomicUsize;

const WAIT: Duration = Duration::from_secs(20);
const RETRY: Duration = Duration::from_millis(25);
const MAIN: &str = "main";
const SIDE: &str = "side";
const GHOST: &str = "ghost";
const INTENT: &[u8] = br#"{"schemaVersion":1,"host":"fixture.example.test","port":22,"repository":{"label":"Remote fixture","path":"/fixture/repository"}}"#;
const CLIENT_VERSION: &str = "fixture";

const REPOSITORY_GRANT: &str = "fixture-grant-one";
const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const PROFILES: [(&str, &str); 2] = [("claude-code", "Claude Code"), ("codex", "Codex")];
const TASK_ID: &str = "task-243";
const INPUT: &str = "summarise the staged diff";
const BLANK_INPUT: &str = "   ";
const MALFORMED_LEASE: &str = "not-a-lease";
const STDOUT: &str = "first stdout line";
const STDERR: &str = "first stderr line";
const EXIT_CODE: u8 = 0;
const WORKTREE_PATH: &str = "/fixture/repository";
const LEASE_OWNER: &str = "AgentQ";
const LEASE_REMAINING_MS: u64 = 60_000;
const ROUNDS: usize = 4;
const FLOOD: usize = ROUNDS * 5;

const LIST_PROFILES: &str = "list_worker_profiles";
const LAUNCH: &str = "launch_worker";
const LIST_LEASES: &str = "list_leases";
const BREAK: &str = "break_lease";

const UNSCRIPTED: &str = "unscripted fixture operation";
const HOST_CANCELLED: &str = "fixture launch observed cancellation";
const WINDOW_UNREGISTERED: &str = "remote window not registered";
const ENDPOINT_UNREGISTERED: &str = "remote endpoint not registered";
const REGISTRY_CLOSED: &str = "remote registry closed";
const LOCAL_ENDPOINT: &str = "local endpoint cannot use remote routing";
const SUBSCRIBER_MISSING: &str = "remote worker output has no subscriber";
const SUBSCRIBER_STALLED: &str = "remote worker output subscriber stalled";
const SUBSCRIPTION_SUPERSEDED: &str = "remote worker output subscription superseded";
const SUBSCRIPTION_UNACKNOWLEDGED: &str = "remote worker output still unacknowledged";
const ACKNOWLEDGEMENT_OUT_OF_RANGE: &str = "remote worker output acknowledgement out of range";
const CHANNEL_REFUSED: &str = "fixture channel refused the output";
const ABRUPT_PEER_CLOSE: &str = "unsupported or failed WebSocket frame";
const PEER_CLOSED_DURING_WRITE: &str = "socket closed during write";
const INVALIDATION_CONNECTION_ENDED: &str = "invalidation connection ended";
const SYNTHETIC_ENDPOINT: &str = "ngg-remote://fixture/synthetic";
const SYNTHETIC_SESSION: &str = "synthetic-session";
const SYNTHETIC_INCARNATION: &str = "synthetic-incarnation";

struct WorkerScript {
    inner: Handler,
    sink: WorkerFrameSink,
    receiver: Mutex<Option<WorkerFrameReceiver>>,
    welcome: Mutex<Option<ServerWelcome>>,
    launch: Mutex<Option<RequestId>>,
    receipts: Arc<Mutex<Vec<bool>>>,
    observed: Mutex<Vec<&'static str>>,
    entered: Notify,
    gate: Notify,
    gated: AtomicBool,
    broken: AtomicBool,
    cancelled: AtomicUsize,
}
impl Default for WorkerScript {
    fn default() -> Self {
        let (sink, receiver) = worker_frame_channel();
        Self {
            inner: Handler::default(),
            sink,
            receiver: Mutex::new(Some(receiver)),
            welcome: Mutex::new(None),
            launch: Mutex::new(None),
            receipts: Arc::default(),
            observed: Mutex::new(Vec::new()),
            entered: Notify::new(),
            gate: Notify::new(),
            gated: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            cancelled: AtomicUsize::new(0),
        }
    }
}
impl WorkerScript {
    fn record(&self, command: &'static str) {
        self.observed.lock().unwrap().push(command);
    }
    fn observed(&self) -> Vec<&'static str> {
        self.observed.lock().unwrap().clone()
    }
    fn launches(&self) -> usize {
        self.observed().into_iter().filter(|command| *command == LAUNCH).count()
    }
    fn welcome(&self) -> ServerWelcome {
        self.welcome.lock().unwrap().clone().unwrap()
    }
    fn receipts(&self) -> Vec<bool> {
        self.receipts.lock().unwrap().clone()
    }
    async fn held(&self, cancellation: Cancellation) -> BackendResult<()> {
        self.entered.notify_one();
        if !self.gated.load(Ordering::SeqCst) {
            return Ok(());
        }
        tokio::select! {
            () = self.gate.notified() => Ok(()),
            _ = cancellation.cancelled() => {
                self.cancelled.fetch_add(1, Ordering::SeqCst);
                Err(Error::RemoteTransport { reason: HOST_CANCELLED })
            }
        }
    }
    async fn execute(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> BackendResult<RepositoryResult> {
        let result = match request.params {
            RepositoryOperation::WorkerControl(WorkerControlOperation::ListProfiles {}) => {
                self.record(LIST_PROFILES);
                self.held(cancellation).await?;
                WorkerControlResult::ProfilesListed { profiles: profiles() }
            }
            RepositoryOperation::WorkerControl(WorkerControlOperation::Launch {
                profile_id,
                task_id,
                ..
            }) => {
                self.record(LAUNCH);
                *self.launch.lock().unwrap() = Some(request.id);
                self.held(cancellation).await?;
                WorkerControlResult::Launched { profile_id, task_id, lease_id: lease_id() }
            }
            RepositoryOperation::LeaseControl(LeaseControlOperation::List {}) => {
                self.record(LIST_LEASES);
                let status = if self.broken.load(Ordering::SeqCst) {
                    AgentLeaseStatus::Draining
                } else {
                    AgentLeaseStatus::Active
                };
                let leases = RemoteLeaseList::try_from(vec![lease(status)])?;
                return Ok(RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }));
            }
            RepositoryOperation::LeaseControl(LeaseControlOperation::Break { lease_id }) => {
                self.record(BREAK);
                self.broken.store(true, Ordering::SeqCst);
                let result = LeaseControlResult::BreakRequested { lease_id };
                return Ok(RepositoryResult::LeaseControl(result));
            }
            _ => return Err(Error::RemoteTransport { reason: UNSCRIPTED }),
        };
        Ok(RepositoryResult::WorkerControl(result))
    }
    fn stream_launch_output(&self) {
        let welcome = self.welcome();
        let sink = self.sink.clone();
        let receipts = Arc::clone(&self.receipts);
        tokio::spawn(async move {
            let stdout = chunk(WorkerStream::Stdout, STDOUT);
            sink.send(frame(&welcome, 1, stdout)).await.unwrap();
            let stderr = chunk(WorkerStream::Stderr, STDERR);
            sink.send(frame(&welcome, 2, stderr)).await.unwrap();
            let receipt = TerminalReceipt::new(move |written| {
                receipts.lock().unwrap().push(written);
            });
            sink.send_terminal(frame(&welcome, 3, finished()), receipt).await;
        });
    }
}

#[derive(Clone, Default)]
struct Worker(Arc<WorkerScript>);
impl ReadHandler for Worker {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;
    fn session_opened(&self, welcome: &ServerWelcome) -> BackendResult<()> {
        *self.0.welcome.lock().unwrap() = Some(welcome.clone());
        self.0.inner.session_opened(welcome)
    }
    fn session_closed(&self, session: &RemoteSessionId) {
        self.0.inner.session_closed(session);
    }
    fn take_invalidations(
        &self,
        welcome: &ServerWelcome,
    ) -> BackendResult<Option<InvalidationReceiver>> {
        self.0.inner.take_invalidations(welcome)
    }
    fn take_worker_output(&self, _: &ServerWelcome) -> BackendResult<Option<WorkerFrameReceiver>> {
        Ok(self.0.receiver.lock().unwrap().take())
    }
    fn response_delivered(
        &self,
        _: &RemoteSessionId,
        id: RequestId,
        delivered: bool,
    ) -> BackendResult<()> {
        let launched = {
            let mut launch = self.0.launch.lock().unwrap();
            let launched = *launch == Some(id);
            if launched {
                *launch = None;
            }
            launched
        };
        if delivered && launched {
            self.0.stream_launch_output();
        }
        Ok(())
    }
    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> BackendResult<Option<RepositoryGrants>> {
        self.0.inner.repository_grants(welcome)
    }
    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> BackendResult<RemoteGrantId> {
        self.0.inner.resolve_grant(request)
    }
    fn matches_result(&self, _: &Self::Operation, _: &Self::Output) -> bool {
        true
    }
    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> BackendResult<Self::Output> {
        self.0.execute(request, cancellation).await
    }
}

fn profiles() -> WorkerProfileList {
    let profiles: Vec<WorkerProfile> = PROFILES
        .iter()
        .map(|(id, label)| WorkerProfile {
            profile_id: WorkerProfileId::try_from((*id).to_owned()).unwrap(),
            label: WorkerProfileLabel::try_from((*label).to_owned()).unwrap(),
        })
        .collect();
    assert_eq!(profiles.len(), PROFILES.len());
    WorkerProfileList::try_from(profiles).unwrap()
}
fn expected_profiles() -> Vec<RemoteWorkerProfile> {
    PROFILES
        .iter()
        .map(|(id, label)| RemoteWorkerProfile {
            profile_id: (*id).to_owned(),
            label: (*label).to_owned(),
        })
        .collect()
}
fn lease_id() -> RemoteLeaseId {
    RemoteLeaseId::try_from(LEASE_ID.to_owned()).unwrap()
}
fn lease(status: AgentLeaseStatus) -> AgentWorktreeLease {
    AgentWorktreeLease {
        lease_id: LEASE_ID.to_owned(),
        worktree_path: WORKTREE_PATH.to_owned(),
        owner: LEASE_OWNER.to_owned(),
        task_id: TASK_ID.to_owned(),
        remaining_ms: LEASE_REMAINING_MS,
        status,
    }
}
fn chunk(stream: WorkerStream, text: &str) -> WorkerOutputUpdate {
    WorkerOutputUpdate::Chunk { stream, text: WorkerOutputText::try_from(text.to_owned()).unwrap() }
}
fn finished() -> WorkerOutputUpdate {
    WorkerOutputUpdate::Finished { outcome: WorkerOutcome::Exited { code: EXIT_CODE } }
}
fn frame(welcome: &ServerWelcome, sequence: u64, update: WorkerOutputUpdate) -> WorkerOutputFrame {
    WorkerOutputFrame::new(
        welcome.session_id.clone(),
        welcome.incarnation.clone(),
        RemoteGrantId::try_from(REPOSITORY_GRANT.to_owned()).unwrap(),
        lease_id(),
        RequestId::new(sequence).unwrap(),
        update,
    )
}
fn expected_updates() -> Vec<RemoteWorkerOutputUpdate> {
    vec![
        RemoteWorkerOutputUpdate::Chunk {
            stream: RemoteWorkerStream::Stdout,
            text: STDOUT.to_owned(),
        },
        RemoteWorkerOutputUpdate::Chunk {
            stream: RemoteWorkerStream::Stderr,
            text: STDERR.to_owned(),
        },
        RemoteWorkerOutputUpdate::Finished {
            outcome: RemoteWorkerOutcome::Exited { code: EXIT_CODE },
        },
    ]
}
fn transport_error(reason: &'static str) -> IpcError {
    IpcError::from(Error::RemoteTransport { reason })
}
fn unknown_outcome() -> IpcError {
    IpcError {
        code: IpcErrorCode::RemoteProtocol,
        message: OUTCOME_UNKNOWN.to_owned(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    }
}
async fn launch_with(
    route: Option<RemoteRoute<'_>>,
    endpoint: &str,
    input: &str,
) -> Result<RemoteWorkerLaunch, IpcError> {
    let profile = PROFILES[0].0.to_owned();
    launch_worker(route, endpoint, profile, TASK_ID.to_owned(), input.to_owned()).await
}
async fn launch(
    route: Option<RemoteRoute<'_>>,
    endpoint: &str,
) -> Result<RemoteWorkerLaunch, IpcError> {
    launch_with(route, endpoint, INPUT).await
}
async fn collected<T: Clone>(items: &Mutex<Vec<T>>, count: usize) -> Vec<T> {
    tokio::time::timeout(WAIT, async {
        loop {
            let seen = items.lock().unwrap().clone();
            if seen.len() >= count {
                return seen;
            }
            tokio::time::sleep(RETRY).await;
        }
    })
    .await
    .unwrap()
}

type Outputs = Arc<Mutex<Vec<RemoteWorkerOutputEvent>>>;
fn plain_window() -> RemoteWindow {
    RemoteWindow {
        identity: Arc::new(()),
        closed: Arc::new(AtomicBool::new(false)),
        emit: Arc::new(|_event| Ok(())),
        emit_clone_progress: Arc::new(|_frame| Ok(())),
        outputs: Arc::default(),
    }
}
fn capture(outputs: &Outputs) -> SendOutput {
    let captured = Arc::clone(outputs);
    Arc::new(move |event| {
        captured.lock().unwrap().push(event);
        Ok(())
    })
}
fn delivered(outputs: &Outputs) -> usize {
    outputs.lock().unwrap().len()
}
fn output_event(sequence: u64) -> RemoteWorkerOutputEvent {
    RemoteWorkerOutputEvent {
        origin: RemoteWorkerOrigin {
            endpoint: SYNTHETIC_ENDPOINT.to_owned(),
            session_id: SYNTHETIC_SESSION.to_owned(),
            incarnation: SYNTHETIC_INCARNATION.to_owned(),
            grant_id: REPOSITORY_GRANT.to_owned(),
        },
        lease_id: LEASE_ID.to_owned(),
        sequence,
        update: RemoteWorkerOutputUpdate::Chunk {
            stream: RemoteWorkerStream::Stdout,
            text: STDOUT.to_owned(),
        },
    }
}
fn out_of_range() -> IpcError {
    IpcError::from(Error::Validation { reason: ACKNOWLEDGEMENT_OUT_OF_RANGE.to_owned() })
}
async fn retired(route: Option<RemoteRoute<'_>>, endpoint: &str) -> IpcError {
    let retired = [transport_error(ENDPOINT_UNREGISTERED), IpcError::from(Error::RemotePeerClosed)];
    let error = tokio::time::timeout(WAIT, async {
        loop {
            match list_worker_profiles(route, endpoint).await {
                Ok(profiles) => assert_eq!(profiles, expected_profiles()),
                Err(error) if retired.contains(&error) => return error,
                Err(_) => {}
            }
            tokio::time::sleep(RETRY).await;
        }
    })
    .await
    .unwrap();
    assert!(retired.contains(&error), "expected a retired session, got {error:?}");
    error
}
async fn register(
    service: &RemoteConnectionService,
    windows: &RemoteWindowRegistry,
    label: &str,
    window: RemoteWindow,
) -> RegisteredRemoteWindow {
    let window = service.insert(service.scope(label.to_owned(), window)).await.unwrap();
    windows.insert(label.to_owned(), window.clone()).unwrap();
    window
}

struct Harness {
    registry: Arc<RemoteConnections>,
    service: RemoteConnectionService,
    windows: RemoteWindowRegistry,
    main: RegisteredRemoteWindow,
    owner: RemoteWindow,
    endpoint: String,
    script: Arc<WorkerScript>,
    outputs: Outputs,
    fixtures: Vec<ServiceFixture>,
    _app_data: tempfile::TempDir,
}

struct GrantingConsent;
impl DaemonDeploymentConsent for GrantingConsent {
    fn evaluate(
        &self,
        _: &shared_types::remote_consent::RemoteDeploymentConsentRequest,
    ) -> Result<(), RemoteConnectError> {
        Ok(())
    }
}

impl Harness {
    async fn new() -> Self {
        let harness = Self::unsubscribed().await;
        let subscription = harness.subscribe();
        assert_eq!(subscription.unacknowledged_limit, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS);
        harness
    }
    async fn unsubscribed() -> Self {
        let (app_data, registry) = isolated_arc_registry();
        let release = Arc::new(Notify::new());
        let worker = Worker::default();
        let script = Arc::clone(&worker.0);
        let (connector, fixtures) = service_connector_with(
            Arc::clone(&registry),
            vec![worker],
            Arc::new(Notify::new()),
            Arc::clone(&release),
            0,
        )
        .await;
        assert_eq!(fixtures.len(), 1);
        let service = RemoteConnectionService::with_connector_and_config(
            Handle::current(),
            Arc::clone(&registry),
            connector,
            Some(Arc::new(RemoteTransportConfig {
                known_hosts: app_data.path().join("known_hosts"),
                artifacts: Vec::new(),
                rejected_artifacts: Vec::new(),
                resource_dir: None,
                client_version: ProtocolText::try_from(CLIENT_VERSION.to_owned()).unwrap(),
                limits: TransportLimits::default(),
                consent: Arc::new(GrantingConsent),
            })),
        );
        let windows = RemoteWindowRegistry::default();
        let owner = plain_window();
        let main = register(&service, &windows, MAIN, owner.clone()).await;
        release.notify_one();
        let intent = decode_remote_connect_intent(INTENT).unwrap();
        let catalog = service.connect(&main, intent).await.unwrap();
        assert_eq!(catalog.repositories().len(), 1);
        let endpoint = catalog.repositories()[0].endpoint().to_owned();
        service.mark_provisioned(&main, &endpoint).await.unwrap();
        let outputs = Outputs::default();
        Self {
            registry,
            service,
            windows,
            main,
            owner,
            endpoint,
            script,
            outputs,
            fixtures,
            _app_data: app_data,
        }
    }
    fn subscribe(&self) -> RemoteWorkerSubscription {
        self.service.subscribe_worker_output(&self.main, capture(&self.outputs)).unwrap()
    }
    fn route<'a>(&'a self, label: &'a str) -> Option<RemoteRoute<'a>> {
        Some(RemoteRoute::labelled(label, &self.service, &self.windows))
    }
    fn origin(&self) -> RemoteWorkerOrigin {
        let welcome = self.script.welcome();
        RemoteWorkerOrigin {
            endpoint: self.endpoint.clone(),
            session_id: welcome.session_id.as_str().to_owned(),
            incarnation: welcome.incarnation.as_str().to_owned(),
            grant_id: REPOSITORY_GRANT.to_owned(),
        }
    }
    fn outputs(&self) -> Vec<RemoteWorkerOutputEvent> {
        self.outputs.lock().unwrap().clone()
    }
    async fn cleanup(self) -> (ConnectResult<()>, Vec<BackendResult<()>>) {
        let result = self.service.shutdown().await;
        assert!(!self.fixtures.is_empty());
        let mut peers = Vec::new();
        for fixture in self.fixtures {
            peers.push(fixture.joined_result().await);
        }
        (result, peers)
    }
    async fn finish(self) {
        let (result, peers) = self.cleanup().await;
        result.unwrap();
        for peer in peers {
            peer.unwrap();
        }
    }
}

fn assert_channel_refusal(error: &RemoteConnectError) {
    fn is_channel_refused(err: &RemoteConnectError) -> bool {
        matches!(
            err,
            RemoteConnectError::Protocol(Error::RemoteTransport { reason: CHANNEL_REFUSED })
        )
    }
    fn is_invalidation_connection_end(err: &RemoteConnectError) -> bool {
        matches!(
            err,
            RemoteConnectError::Protocol(
                Error::RemoteTransport { reason: INVALIDATION_CONNECTION_ENDED }
                    | Error::RemotePeerClosed
            )
        )
    }

    match error {
        err if is_channel_refused(err) => {}
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            let primary_refused = is_channel_refused(primary);
            let cleanup_refused = is_channel_refused(cleanup);
            assert!(
                primary_refused || cleanup_refused,
                "expected CHANNEL_REFUSED in CleanupFailed, got {error:?}"
            );
            let other = if primary_refused { cleanup } else { primary };
            assert!(
                is_invalidation_connection_end(other),
                "unrelated failure during cleanup: {other:?}"
            );
        }
        other => panic!("expected channel refusal, got {other:?}"),
    }
}

fn assert_unregistered_output_refusal(error: &RemoteConnectError) {
    fn is_unregistered_lease_refusal(err: &RemoteConnectError) -> bool {
        matches!(
            err,
            RemoteConnectError::Protocol(Error::Validation { reason })
                if reason == WORKER_OUTPUT_UNREGISTERED_LEASE
        )
    }
    fn is_invalidation_connection_end(err: &RemoteConnectError) -> bool {
        matches!(
            err,
            RemoteConnectError::Protocol(
                Error::RemoteTransport { reason: INVALIDATION_CONNECTION_ENDED }
                    | Error::RemotePeerClosed
            )
        )
    }

    match error {
        err if is_unregistered_lease_refusal(err) => {}
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            let primary_refused = is_unregistered_lease_refusal(primary);
            let cleanup_refused = is_unregistered_lease_refusal(cleanup);
            assert!(
                primary_refused || cleanup_refused,
                "expected unregistered refusal in CleanupFailed, got {error:?}"
            );
            let other = if primary_refused { cleanup } else { primary };
            assert!(
                is_invalidation_connection_end(other),
                "unrelated failure during cleanup: {other:?}"
            );
        }
        other => panic!("expected unregistered output refusal, got {other:?}"),
    }
}

struct Budget {
    ready: Arc<AtomicUsize>,
}
impl Source for Budget {
    type Item = ();
    fn next(&mut self) -> impl std::future::Future<Output = BackendResult<()>> + Send {
        let ready = Arc::clone(&self.ready);
        async move {
            let take = |left: usize| left.checked_sub(1);
            if ready.fetch_update(Ordering::SeqCst, Ordering::SeqCst, take).is_ok() {
                return Ok(());
            }
            std::future::pending().await
        }
    }
}
fn budget(ready: usize) -> (Budget, Arc<AtomicUsize>) {
    let ready = Arc::new(AtomicUsize::new(ready));
    (Budget { ready: Arc::clone(&ready) }, ready)
}
fn served(delivery: Delivery<(), (), ()>) -> usize {
    match delivery {
        Delivery::Invalidation(item) => item.map(|()| 0).unwrap(),
        Delivery::Progress(item) => item.map(|()| 1).unwrap(),
        Delivery::Output(item) => item.map(|()| 2).unwrap(),
    }
}

#[tokio::test]
async fn worker_streams_rotate_so_every_ready_stream_is_served_within_one_round() {
    let (invalidations, invalidations_left) = budget(ROUNDS);
    let (progress, progress_left) = budget(ROUNDS);
    let (outputs, outputs_left) = budget(FLOOD);
    let mut streams = workers::Streams::new(invalidations, progress, outputs);

    let mut order = Vec::new();
    for _ in 0..ROUNDS * 3 {
        order.push(served(streams.next().await));
    }
    assert_eq!(order.len(), ROUNDS * 3, "expected vs actual deliveries");
    let rounds: Vec<&[usize]> = order.chunks(3).collect();
    assert_eq!(rounds.len(), ROUNDS);
    assert!(rounds.iter().all(|round| *round == [0, 1, 2]), "{order:?}");
    assert_eq!(invalidations_left.load(Ordering::SeqCst), 0);
    assert_eq!(progress_left.load(Ordering::SeqCst), 0);

    let flooded = outputs_left.load(Ordering::SeqCst);
    assert!(flooded > 1, "the output flood must outlast the other streams");
    let mut drained = Vec::new();
    for _ in 0..flooded - 1 {
        drained.push(served(streams.next().await));
    }
    assert_eq!(drained.len(), flooded - 1);
    assert!(drained.iter().all(|stream| *stream == 2), "{drained:?}");
    invalidations_left.store(1, Ordering::SeqCst);
    assert_eq!(served(streams.next().await), 0, "a newly ready stream waits at most one turn");
    assert_eq!(served(streams.next().await), 2);
    assert_eq!(outputs_left.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn earliest_output_and_terminal_reach_the_owner_before_the_launch_response() {
    let harness = Harness::new().await;
    let script = &harness.script;
    let expected = expected_updates();
    let (events, launched) = {
        let pending = launch(harness.route(MAIN), harness.endpoint.as_str());
        tokio::pin!(pending);
        tokio::select! {
            biased;
            () = script.entered.notified() => {}
            result = &mut pending => panic!("launch finished before the host: {result:?}"),
        }
        let events = collected(&harness.outputs, expected.len()).await;
        (events, pending.await.unwrap())
    };

    let origin = harness.origin();
    assert_eq!(launched.origin, origin);
    assert_eq!(launched.profile_id, PROFILES[0].0);
    assert_eq!(launched.task_id, TASK_ID);
    assert_eq!(launched.lease_id, LEASE_ID);
    assert_eq!(events.len(), expected.len(), "expected vs actual output events");
    assert!(events.iter().all(|event| event.origin == launched.origin), "{events:?}");
    assert!(events.iter().all(|event| event.lease_id == launched.lease_id), "{events:?}");
    let sequences: Vec<u64> = events.iter().map(|event| event.sequence).collect();
    let numbered: Vec<u64> = (1..=expected.len() as u64).collect();
    assert_eq!(sequences, numbered);
    let updates: Vec<RemoteWorkerOutputUpdate> =
        events.into_iter().map(|event| event.update).collect();
    assert_eq!(updates, expected);
    assert_eq!(collected(&script.receipts, 1).await, [true]);
    assert_eq!(script.observed(), [LAUNCH]);
    harness.finish().await;
}

#[tokio::test]
async fn unknown_foreign_and_local_callers_cannot_list_launch_or_break() {
    let harness = Harness::new().await;
    register(&harness.service, &harness.windows, SIDE, service_window()).await;
    let endpoint = harness.endpoint.as_str();
    let refusals = [
        (
            harness.route(GHOST),
            IpcError::from(Error::RemoteSessionUnavailable),
            transport_error(WINDOW_UNREGISTERED),
            transport_error(WINDOW_UNREGISTERED),
        ),
        // see NGG-1974
        (
            harness.route(SIDE),
            IpcError::from(Error::RepositoryNotInSession { path: None }),
            IpcError::from(Error::RepositoryNotInSession { path: None }),
            IpcError::from(Error::RepositoryNotInSession { path: None }),
        ),
        (
            None,
            IpcError::from(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }),
            IpcError::from(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }),
            IpcError::from(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }),
        ),
    ];
    assert_eq!(refusals.len(), 3);
    for (route, read_expected, launch_expected, control_expected) in &refusals {
        assert_eq!(&list_worker_profiles(*route, endpoint).await.unwrap_err(), read_expected);
        assert_eq!(&launch(*route, endpoint).await.unwrap_err(), launch_expected);
        let error = break_remote_lease(*route, endpoint, LEASE_ID.to_owned()).await.unwrap_err();
        assert_eq!(&error, control_expected);
    }

    let route = harness.route(MAIN);
    let local = tempfile::NamedTempFile::new().unwrap();
    let local = local.path().to_str().unwrap().to_owned();
    let refused = transport_error(LOCAL_ENDPOINT);
    assert_eq!(list_worker_profiles(route, &local).await.unwrap_err(), refused);
    // see NGG-1974
    assert_eq!(launch(route, &local).await.unwrap_err(), refused);
    let refused_break = break_remote_lease(route, &local, LEASE_ID.to_owned()).await.unwrap_err();
    assert_eq!(refused_break, refused);

    let blank = IpcError::from(WorkerTaskInput::try_from(BLANK_INPUT.to_owned()).unwrap_err());
    assert_eq!(launch_with(route, endpoint, BLANK_INPUT).await.unwrap_err(), blank);
    let malformed = RemoteLeaseId::try_from(MALFORMED_LEASE.to_owned()).unwrap_err();
    let malformed = IpcError::from(malformed);
    let error = break_remote_lease(route, endpoint, MALFORMED_LEASE.to_owned()).await.unwrap_err();
    assert_eq!(error, malformed);
    assert!(harness.script.observed().is_empty(), "{:?}", harness.script.observed());

    assert_eq!(list_worker_profiles(route, endpoint).await.unwrap(), expected_profiles());
    assert_eq!(harness.script.observed(), [LIST_PROFILES]);
    assert!(harness.outputs().is_empty());
    harness.finish().await;
}

#[tokio::test]
async fn profile_lists_are_fenced_after_the_response_arrives() {
    let harness = Harness::new().await;
    let script = &harness.script;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    script.gated.store(true, Ordering::SeqCst);

    {
        let pending = list_worker_profiles(route, endpoint);
        tokio::pin!(pending);
        tokio::select! {
            biased;
            () = script.entered.notified() => {}
            result = &mut pending => panic!("profile list finished before the host: {result:?}"),
        }
        recover(&harness.registry.state).closed = true;
        script.gate.notify_one();
        assert_eq!(pending.await.unwrap_err(), IpcError::from(Error::RemotePeerClosed));
        recover(&harness.registry.state).closed = false;

        let pending = list_worker_profiles(route, endpoint);
        tokio::pin!(pending);
        tokio::select! {
            biased;
            () = script.entered.notified() => {}
            result = &mut pending => panic!("profile list finished before the host: {result:?}"),
        }
        let session = recover(&harness.registry.state).endpoints[endpoint].session.clone();
        retire_session(&Arc::downgrade(&harness.registry.state), &session, LockPoison::Propagate)
            .unwrap();
        script.gate.notify_one();
        assert_eq!(pending.await.unwrap_err(), IpcError::from(Error::RemotePeerClosed));
        session.request_stop();
    }

    assert_eq!(script.observed(), [LIST_PROFILES; 2], "expected vs actual host lists");
    harness.finish().await;
}

#[tokio::test]
async fn confirmed_launch_is_kept_after_a_mid_flight_fence() {
    let harness = Harness::new().await;
    let script = &harness.script;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    let origin = harness.origin();
    script.gated.store(true, Ordering::SeqCst);

    {
        let pending = launch(route, endpoint);
        tokio::pin!(pending);
        tokio::select! {
            biased;
            () = script.entered.notified() => {}
            result = &mut pending => panic!("launch finished before the host: {result:?}"),
        }
        recover(&harness.registry.state).closed = true;
        script.gate.notify_one();
        let launched = pending.await.unwrap();
        assert_eq!(launched.origin, origin);
        assert_eq!(launched.lease_id, LEASE_ID);
        let expected = expected_updates();
        assert_eq!(collected(&harness.outputs, expected.len()).await.len(), expected.len());
        recover(&harness.registry.state).closed = false;

        let pending = launch(route, endpoint);
        tokio::pin!(pending);
        tokio::select! {
            biased;
            () = script.entered.notified() => {}
            result = &mut pending => panic!("launch finished before the host: {result:?}"),
        }
        let session = recover(&harness.registry.state).endpoints[endpoint].session.clone();
        retire_session(&Arc::downgrade(&harness.registry.state), &session, LockPoison::Propagate)
            .unwrap();
        script.gate.notify_one();
        let launched = pending.await.unwrap();
        session.request_stop();
        assert_eq!(launched.origin, origin);
        assert_eq!(launched.lease_id, LEASE_ID);
    }

    assert_eq!(script.observed(), [LAUNCH; 2], "expected vs actual host launches");
    harness.finish().await;
}

#[tokio::test]
async fn interrupted_launch_reports_an_unknown_outcome_without_retry() {
    let harness = Harness::new().await;
    let script = &harness.script;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    script.gated.store(true, Ordering::SeqCst);

    let result = {
        let pending = launch(route, endpoint);
        tokio::pin!(pending);
        tokio::select! {
            biased;
            () = script.entered.notified() => {}
            result = &mut pending => panic!("launch finished before the host: {result:?}"),
        }
        let (closed, result) = tokio::join!(harness.service.close_window(&harness.main), pending);
        closed.unwrap();
        result
    };
    assert_eq!(result.unwrap_err(), unknown_outcome());
    tokio::time::timeout(WAIT, async {
        while script.cancelled.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(RETRY).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(script.cancelled.load(Ordering::SeqCst), 1, "expected vs actual host cancels");
    assert_eq!(
        launch(route, endpoint).await.unwrap_err(),
        IpcError::from(Error::RemoteSessionUnavailable)
    );
    assert_eq!(script.launches(), 1, "expected vs actual host launches");
    assert!(harness.outputs().is_empty(), "{:?}", harness.outputs());
    harness.finish().await;
}

#[tokio::test]
async fn break_acknowledgement_leaves_the_lease_listed_until_the_host_releases_it() {
    let harness = Harness::new().await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();

    assert_eq!(list_leases(route, endpoint).await.unwrap(), [lease(AgentLeaseStatus::Active)]);
    break_remote_lease(route, endpoint, LEASE_ID.to_owned()).await.unwrap();
    let listed = list_leases(route, endpoint).await.unwrap();
    assert_eq!(listed.len(), 1, "a requested break must not release the lease");
    assert_eq!(listed, [lease(AgentLeaseStatus::Draining)]);

    let observed = harness.script.observed();
    assert_eq!(observed, [LIST_LEASES, BREAK, LIST_LEASES], "expected vs actual host calls");
    harness.finish().await;
}

#[tokio::test]
async fn disconnect_retires_the_output_owner_and_emits_nothing_afterwards() {
    let harness = Harness::new().await;
    let script = &harness.script;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();

    let launched = launch(route, endpoint).await.unwrap();
    let expected = expected_updates();
    let events = collected(&harness.outputs, expected.len()).await;
    assert_eq!(events.len(), expected.len(), "expected vs actual output events");
    assert_eq!(collected(&script.receipts, 1).await, [true]);

    let closed = harness.service.close_window(&harness.main);
    tokio::time::timeout(WAIT, closed).await.unwrap().unwrap();
    assert_eq!(Arc::strong_count(&harness.outputs), 1, "the owner channel must be dropped");
    let welcome = script.welcome();
    let late = || frame(&welcome, 1, chunk(WorkerStream::Stdout, STDOUT));
    tokio::time::timeout(WAIT, async {
        while script.sink.send(late()).await.is_ok() {
            tokio::time::sleep(RETRY).await;
        }
    })
    .await
    .unwrap();
    let receipts = Arc::clone(&script.receipts);
    let receipt = TerminalReceipt::new(move |written| receipts.lock().unwrap().push(written));
    script.sink.send_terminal(frame(&welcome, 1, finished()), receipt).await;
    assert_eq!(script.receipts(), [true, false]);

    assert_eq!(harness.outputs(), events, "no output may be emitted after disconnect");
    assert!(harness.outputs().iter().all(|event| event.origin == launched.origin));
    assert_eq!(
        launch(route, endpoint).await.unwrap_err(),
        IpcError::from(Error::RemoteSessionUnavailable)
    );
    assert_eq!(script.launches(), 1, "expected vs actual host launches");
    harness.finish().await;
}

#[tokio::test]
async fn unregistered_output_is_refused_and_retires_the_session() {
    let harness = Harness::new().await;
    let script = &harness.script;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();

    let welcome = script.welcome();
    let stray = frame(&welcome, 1, chunk(WorkerStream::Stdout, STDOUT));
    script.sink.send(stray).await.unwrap();
    retired(route, endpoint).await;
    assert!(harness.outputs().is_empty(), "{:?}", harness.outputs());
    assert_eq!(script.launches(), 0);
    let (result, peers) = harness.cleanup().await;
    assert_unregistered_output_refusal(&result.unwrap_err());
    assert_eq!(peers.len(), 1);
    assert!(
        matches!(
            &peers[0],
            Ok(())
                | Err(Error::RemotePeerClosed)
                | Err(Error::RemoteTransport {
                    reason: ABRUPT_PEER_CLOSE | PEER_CLOSED_DURING_WRITE,
                })
        ),
        "expected peer teardown after the exact client refusal, got {:?}",
        peers[0]
    );
}

#[tokio::test]
async fn launch_is_refused_until_the_owner_window_subscribes() {
    let harness = Harness::unsubscribed().await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();

    assert_eq!(launch(route, endpoint).await.unwrap_err(), transport_error(SUBSCRIBER_MISSING));
    assert_eq!(harness.script.launches(), 0, "expected vs actual host launches");

    harness.subscribe();
    let launched = launch(route, endpoint).await.unwrap();
    let expected = expected_updates();
    let events = collected(&harness.outputs, expected.len()).await;
    assert_eq!(events.len(), expected.len(), "expected vs actual output events");
    assert!(events.iter().all(|event| event.origin == launched.origin), "{events:?}");
    assert_eq!(harness.script.launches(), 1, "expected vs actual host launches");
    harness.finish().await;
}

#[tokio::test]
async fn worker_output_reaches_only_the_owner_windows_channel() {
    let harness = Harness::unsubscribed().await;
    let main = harness.subscribe();
    let side = register(&harness.service, &harness.windows, SIDE, plain_window()).await;
    let side_outputs = Outputs::default();
    let side_subscription =
        harness.service.subscribe_worker_output(&side, capture(&side_outputs)).unwrap();
    assert_ne!(side_subscription.id, main.id);
    let endpoint = harness.endpoint.as_str();

    let foreign = launch(harness.route(SIDE), endpoint).await.unwrap_err();
    // see NGG-1974
    assert_eq!(foreign, IpcError::from(Error::RepositoryNotInSession { path: None }));
    let launched = launch(harness.route(MAIN), endpoint).await.unwrap();
    let expected = expected_updates();
    let events = collected(&harness.outputs, expected.len()).await;
    assert_eq!(events.len(), expected.len(), "expected vs actual owner events");
    assert!(events.iter().all(|event| event.origin == launched.origin), "{events:?}");
    assert_eq!(delivered(&side_outputs), 0, "expected vs actual foreign events");

    let count = expected.len() as u64;
    let acknowledge = |window: &RegisteredRemoteWindow, id: u64| {
        harness.service.acknowledge_worker_output(window, id, count)
    };
    let unsent = IpcError::from(acknowledge(&side, side_subscription.id).unwrap_err());
    assert_eq!(unsent, out_of_range());
    let stolen = IpcError::from(acknowledge(&side, main.id).unwrap_err());
    assert_eq!(stolen, transport_error(SUBSCRIPTION_SUPERSEDED));
    acknowledge(&harness.main, main.id).unwrap();
    assert_eq!(harness.script.launches(), 1, "expected vs actual host launches");
    harness.finish().await;
}

#[tokio::test]
async fn closing_the_owner_drops_its_channel_and_refuses_new_subscriptions() {
    let harness = Harness::new().await;
    assert_eq!(Arc::strong_count(&harness.outputs), 2);
    close_registered_window(&harness.service, &harness.windows, MAIN).await.unwrap();
    assert_eq!(Arc::strong_count(&harness.outputs), 1, "the owner channel must be dropped");

    let reopened = harness.owner.subscribe_output(capture(&harness.outputs)).unwrap_err();
    assert_eq!(IpcError::from(reopened), transport_error(REGISTRY_CLOSED));
    let ready = harness.owner.output_ready().unwrap_err();
    assert_eq!(IpcError::from(ready), transport_error(REGISTRY_CLOSED));
    let Err(ghost) = harness.windows.resolve(MAIN) else {
        panic!("a closed window label must stay unregistered");
    };
    assert_eq!(IpcError::from(ghost), transport_error(WINDOW_UNREGISTERED));
    assert_eq!(Arc::strong_count(&harness.outputs), 1);
    harness.finish().await;
}

#[tokio::test]
async fn a_recreated_window_label_refuses_the_old_subscriptions_acknowledgement() {
    let harness = Harness::unsubscribed().await;
    let old = harness.subscribe();
    launch(harness.route(MAIN), harness.endpoint.as_str()).await.unwrap();
    let expected = expected_updates();
    assert_eq!(collected(&harness.outputs, expected.len()).await.len(), expected.len());
    close_registered_window(&harness.service, &harness.windows, MAIN).await.unwrap();

    register(&harness.service, &harness.windows, MAIN, plain_window()).await;
    let recreated = harness.windows.resolve(MAIN).unwrap();
    let fresh_outputs = Outputs::default();
    let fresh =
        harness.service.subscribe_worker_output(&recreated, capture(&fresh_outputs)).unwrap();
    assert_ne!(fresh.id, old.id, "subscription ids must never be reused");

    let delayed = harness.service.acknowledge_worker_output(&recreated, old.id, 1).unwrap_err();
    assert_eq!(IpcError::from(delayed), transport_error(SUBSCRIPTION_SUPERSEDED));
    let unsent = harness.service.acknowledge_worker_output(&recreated, fresh.id, 1).unwrap_err();
    assert_eq!(IpcError::from(unsent), out_of_range());
    harness.service.acknowledge_worker_output(&recreated, fresh.id, 0).unwrap();
    assert_eq!(delivered(&fresh_outputs), 0);
    harness.finish().await;
}

#[tokio::test]
async fn failed_channel_send_does_not_consume_credit_and_retires_the_session() {
    let harness = Harness::unsubscribed().await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&attempts);
    let failing: SendOutput = Arc::new(move |_event| {
        counted.fetch_add(1, Ordering::SeqCst);
        Err(refused(CHANNEL_REFUSED))
    });
    let subscription = harness.service.subscribe_worker_output(&harness.main, failing).unwrap();

    let launched = launch(route, endpoint).await.unwrap();
    assert_eq!(launched.origin, harness.origin());
    retired(route, endpoint).await;
    assert_eq!(attempts.load(Ordering::SeqCst), 1, "expected vs actual send attempts");
    let missing = harness.owner.output_ready().unwrap_err();
    assert_eq!(IpcError::from(missing), transport_error(SUBSCRIBER_MISSING));

    let unsent =
        harness.service.acknowledge_worker_output(&harness.main, subscription.id, 1).unwrap_err();
    assert_eq!(IpcError::from(unsent), out_of_range());
    let replaced =
        harness.service.subscribe_worker_output(&harness.main, capture(&harness.outputs)).unwrap();
    assert_ne!(replaced.id, subscription.id, "subscription ids must never be reused");
    harness.owner.output_ready().unwrap();
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(harness.script.launches(), 1, "expected vs actual host launches");
    let (result, peers) = harness.cleanup().await;
    assert_channel_refusal(&result.unwrap_err());
    assert_eq!(peers.len(), 1);
    for peer in peers {
        peer.unwrap();
    }
}

fn owner_error<T: std::fmt::Debug>(result: BackendResult<T>) -> IpcError {
    IpcError::from(result.unwrap_err())
}
fn filled(owner: &mut OutputOwner, count: u64) {
    for sequence in 0..count {
        owner.deliver(output_event(sequence)).unwrap();
    }
}

#[test]
fn output_owner_stops_at_the_unacknowledged_limit() {
    let outputs = Outputs::default();
    let mut owner = OutputOwner::default();
    assert_eq!(owner_error(owner.ready()), transport_error(SUBSCRIBER_MISSING));
    let subscription = owner.subscribe_channel(capture(&outputs)).unwrap();
    owner.ready().unwrap();

    filled(&mut owner, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS);
    let limit = MAX_UNACKNOWLEDGED_WORKER_OUTPUTS as usize;
    assert_eq!(delivered(&outputs), limit, "expected vs actual deliveries");
    assert_eq!(owner_error(owner.ready()), transport_error(SUBSCRIBER_STALLED));
    assert!(owner.deliver(output_event(0)).is_err());
    assert_eq!(delivered(&outputs), limit, "a stalled subscriber must receive nothing");
    assert_eq!(Arc::strong_count(&outputs), 1, "a stalled subscriber must be dropped");
    assert_eq!(owner_error(owner.ready()), transport_error(SUBSCRIBER_MISSING));
    owner.acknowledge(subscription.id, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS).unwrap();
}

#[test]
fn resubscribing_after_a_full_window_is_refused_until_it_is_acknowledged() {
    let (first_outputs, second_outputs) = (Outputs::default(), Outputs::default());
    let mut owner = OutputOwner::default();
    let first = owner.subscribe_channel(capture(&first_outputs)).unwrap();
    filled(&mut owner, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS);
    assert_eq!(delivered(&first_outputs), MAX_UNACKNOWLEDGED_WORKER_OUTPUTS as usize);

    let queued = owner_error(owner.subscribe_channel(capture(&second_outputs)));
    assert_eq!(queued, transport_error(SUBSCRIPTION_UNACKNOWLEDGED));
    owner.acknowledge(first.id, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS - 1).unwrap();
    let partial = owner_error(owner.subscribe_channel(capture(&second_outputs)));
    assert_eq!(partial, transport_error(SUBSCRIPTION_UNACKNOWLEDGED));
    owner.ready().unwrap();
    owner.acknowledge(first.id, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS).unwrap();

    let second = owner.subscribe_channel(capture(&second_outputs)).unwrap();
    assert_ne!(second.id, first.id);
    assert_eq!(Arc::strong_count(&first_outputs), 1, "the replaced channel must be dropped");
    let late = owner_error(owner.acknowledge(first.id, MAX_UNACKNOWLEDGED_WORKER_OUTPUTS));
    assert_eq!(late, transport_error(SUBSCRIPTION_SUPERSEDED));
    filled(&mut owner, 1);
    assert_eq!(delivered(&second_outputs), 1);
    assert_eq!(delivered(&first_outputs), MAX_UNACKNOWLEDGED_WORKER_OUTPUTS as usize);
}

#[test]
fn acknowledgements_stay_within_what_was_sent_and_never_regress() {
    let outputs = Outputs::default();
    let mut owner = OutputOwner::default();
    let subscription = owner.subscribe_channel(capture(&outputs)).unwrap();
    filled(&mut owner, 2);
    assert_eq!(delivered(&outputs), 2);

    assert_eq!(owner_error(owner.acknowledge(subscription.id, 3)), out_of_range());
    owner.acknowledge(subscription.id, 2).unwrap();
    assert_eq!(owner_error(owner.acknowledge(subscription.id, 1)), out_of_range());
    let unknown = subscription.id.wrapping_add(1);
    let foreign = owner_error(owner.acknowledge(unknown, 2));
    assert_eq!(foreign, transport_error(SUBSCRIPTION_SUPERSEDED));
}

#[test]
fn a_closed_owner_drops_its_channel_and_refuses_subscriptions() {
    let outputs = Outputs::default();
    let mut owner = OutputOwner::default();
    owner.subscribe_channel(capture(&outputs)).unwrap();
    assert_eq!(Arc::strong_count(&outputs), 2);
    owner.close();
    assert_eq!(Arc::strong_count(&outputs), 1, "closing must drop the channel");
    assert_eq!(owner_error(owner.ready()), transport_error(REGISTRY_CLOSED));
    let reopened = owner_error(owner.subscribe_channel(capture(&outputs)));
    assert_eq!(reopened, transport_error(REGISTRY_CLOSED));
    assert!(owner.deliver(output_event(0)).is_err());
    assert_eq!(delivered(&outputs), 0);
}
