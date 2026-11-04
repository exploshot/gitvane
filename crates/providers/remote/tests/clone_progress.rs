#![cfg(unix)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use providers_remote::{
    AuthSecret, CLONE_PROGRESS_QUEUE_EXHAUSTED, Cancellation, CloneProgressReceiver,
    CloneProgressSink, InvalidationReceiver, InvalidationSink, PendingInvalidation, ReadHandler,
    RemoteClient, RemoteServer, TransportLimits, clone_progress_channel, invalidation_channel,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_clone::{
    CloneCompletion, CloneDestination, CloneJobUpdate, CloneProgressFrame, CloneProgressMethod,
    CloneProgressUpdate, CloneStage, MAX_CLONE_DESTINATION_BYTES, MAX_RETIRED_CLONE_JOB_IDS,
};
use shared_types::remote_codec::{decode_hello, decode_welcome, encode_hello, encode_welcome};
use shared_types::remote_connect::RemoteLossLimit;
use shared_types::remote_events::{
    InvalidationKind, InvalidationMethod, RepositoryInvalidation, ServerMessage,
};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION,
    RemoteCloneJobId, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId, RpcMethod,
    RpcOperation, RpcRequest, RpcResponse, ServerWelcome,
};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(2);
const EVENT_QUIET_PERIOD: Duration = Duration::from_millis(250);
const COMMAND_RETURN_BOUND: Duration = Duration::from_secs(10);
const SATURATION_EVENTS: u64 = 40;
const HELD_VALUE: u32 = 73;
const SNAPSHOT_VALUE: u32 = 74;
const BARRIER_VALUE: u32 = 75;
const MISSING_HELD_COMMAND: &str = "held fixture command missing";
const HELD_COMMAND_CLOSED: &str = "held fixture command closed";
const MISSING_SNAPSHOT_EVENT: &str = "snapshot fixture invalidation missing";
const EVENT_VALIDATION_CLOSED: &str = "fixture invalidation validation closed";
const GRANT: &str = "clone-fixture-grant-one";
const SECOND_GRANT: &str = "clone-fixture-grant-two";
const SECOND_REPOSITORY_PATH: &str = "/fixture/second-repository";
const HOST_GRANT: &str = "clone-fixture-host-grant";
const JOB: &str = "clone-fixture-job-one";
const SECOND_JOB: &str = "clone-fixture-job-two";
const THIRD_JOB: &str = "clone-fixture-job-three";
const REUSED_JOB: &str = "clone-fixture-job-reused";
const EVICTION_JOB_PREFIX: &str = "clone-fixture-evict-";
const SESSION: &str = "clone-fixture-session";
const INCARNATION: &str = "clone-fixture-daemon";
const FOREIGN_SESSION: &str = "clone-foreign-session";
const FOREIGN_INCARNATION: &str = "clone-foreign-daemon";
const DESTINATION: &str = "/srv/repositories/fixture";
const MAX_DESTINATION_FILL_BYTES: usize = MAX_CLONE_DESTINATION_BYTES - 1;
const HEAD_OID_HEX_DIGITS: usize = 40;
const MAX_PUBLISH_ATTEMPTS: usize = 64;
const SINK_REFUSALS: [Refusal; 3] = [
    Refusal::Clone(RemoteCloneRefusal::TerminalAlreadyDelivered),
    Refusal::Clone(RemoteCloneRefusal::JobCapacity),
    Refusal::Transport(CLONE_PROGRESS_QUEUE_EXHAUSTED),
];
const GUARDED_REFUSALS: [RemoteCloneRefusal; 4] = [
    RemoteCloneRefusal::InvalidFrame,
    RemoteCloneRefusal::StaleSequence,
    RemoteCloneRefusal::StageRegressed,
    RemoteCloneRefusal::TerminalAlreadyDelivered,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    Clone(RemoteCloneRefusal),
    Transport(&'static str),
}

fn refusal_of(error: Error) -> Fixture<Refusal> {
    match error {
        Error::RemoteClone { reason } => Ok(Refusal::Clone(reason)),
        Error::RemoteTransport { reason } => Ok(Refusal::Transport(reason)),
        other => Err(format!("unexpected error variant {other:?}").into()),
    }
}

fn lock_failure() -> Error {
    Error::RemoteTransport { reason: "clone fixture lock" }
}

fn job(name: &str) -> Result<RemoteCloneJobId> {
    RemoteCloneJobId::try_from(name.to_owned())
}

fn session() -> Result<RemoteSessionId> {
    RemoteSessionId::try_from(SESSION.to_owned())
}

fn incarnation() -> Result<RemoteIncarnationId> {
    RemoteIncarnationId::try_from(INCARNATION.to_owned())
}

fn grant() -> Result<RemoteGrantId> {
    RemoteGrantId::try_from(GRANT.to_owned())
}

fn host_grant() -> Result<RemoteGrantId> {
    RemoteGrantId::try_from(HOST_GRANT.to_owned())
}

fn destination(path: &str) -> Result<CloneDestination> {
    CloneDestination::try_from(path.to_owned())
}

fn progress(stage: CloneStage, completed_units: u32) -> CloneJobUpdate {
    CloneJobUpdate::Progress(CloneProgressUpdate { stage, completed_units, total_units: None })
}

fn succeeded(path: &str) -> Result<CloneJobUpdate> {
    Ok(CloneJobUpdate::Finished(CloneCompletion::Succeeded {
        head_oid: Some("a".repeat(HEAD_OID_HEX_DIGITS)),
        destination: destination(path)?,
    }))
}

fn max_size_path() -> String {
    format!("/{}", "a".repeat(MAX_DESTINATION_FILL_BYTES))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", deny_unknown_fields)]
enum Operation {
    Echo { value: u32 },
    Held { value: u32 },
    Snapshot { value: u32 },
}

impl RpcOperation for Operation {
    fn method(&self) -> RpcMethod {
        RpcMethod::RepositoryRead
    }
}

#[derive(Default)]
struct Fixtures {
    progress: Mutex<Option<CloneProgressSink>>,
    events: Mutex<Option<InvalidationReceiver>>,
    reads: AtomicUsize,
    held: Mutex<Option<HeldCommand>>,
    snapshot_event: Mutex<Option<(InvalidationSink, RepositoryInvalidation)>>,
    snapshots: AtomicUsize,
    additional_grants: Vec<GrantedRepository>,
}

struct HeldCommand {
    admitted: oneshot::Sender<Instant>,
    release: oneshot::Receiver<()>,
}

struct Handler(Arc<Fixtures>);

impl ReadHandler for Handler {
    type Operation = Operation;
    type Output = u32;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        let mut grants = catalog(welcome)?;
        grants.repositories.extend(self.0.additional_grants.clone());
        Ok(Some(grants))
    }

    fn take_invalidations(&self, _: &ServerWelcome) -> Result<Option<InvalidationReceiver>> {
        Ok(self.0.events.lock().map_err(|_| lock_failure())?.take())
    }

    fn take_clone_progress(
        &self,
        welcome: &ServerWelcome,
    ) -> Result<Option<CloneProgressReceiver>> {
        let (sink, receiver) =
            clone_progress_channel(welcome.session_id.clone(), welcome.incarnation.clone());
        *self.0.progress.lock().map_err(|_| lock_failure())? = Some(sink);
        Ok(Some(receiver))
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn resolve_grant(&self, request: &RpcRequest<Operation>) -> Result<RemoteGrantId> {
        let granted = grant()?;
        if request.grant_id != granted {
            return Err(Error::RemoteTransport { reason: "clone fixture grant absent" });
        }
        Ok(granted)
    }

    fn matches_result(&self, operation: &Operation, result: &u32) -> bool {
        match operation {
            Operation::Echo { value }
            | Operation::Held { value }
            | Operation::Snapshot { value } => value == result,
        }
    }

    async fn execute(&self, request: RpcRequest<Operation>, _: Cancellation) -> Result<u32> {
        self.0.reads.fetch_add(1, Ordering::SeqCst);
        match request.params {
            Operation::Echo { value } => Ok(value),
            Operation::Held { value } => {
                let held = self
                    .0
                    .held
                    .lock()
                    .map_err(|_| lock_failure())?
                    .take()
                    .ok_or(Error::RemoteTransport { reason: MISSING_HELD_COMMAND })?;
                held.admitted
                    .send(Instant::now())
                    .map_err(|_| Error::RemoteTransport { reason: HELD_COMMAND_CLOSED })?;
                held.release
                    .await
                    .map_err(|_| Error::RemoteTransport { reason: HELD_COMMAND_CLOSED })?;
                Ok(value)
            }
            Operation::Snapshot { value } => {
                self.0.snapshots.fetch_add(1, Ordering::SeqCst);
                let (sink, event) = self
                    .0
                    .snapshot_event
                    .lock()
                    .map_err(|_| lock_failure())?
                    .take()
                    .ok_or(Error::RemoteTransport { reason: MISSING_SNAPSHOT_EVENT })?;
                let (validated, consumed) = oneshot::channel();
                sink.publish(PendingInvalidation::new(
                    event,
                    async move {
                        validated.send(()).map_err(|_| Error::RemoteTransport {
                            reason: EVENT_VALIDATION_CLOSED,
                        })?;
                        Ok(())
                    },
                    || Ok(()),
                )?)?;
                consumed
                    .await
                    .map_err(|_| Error::RemoteTransport { reason: EVENT_VALIDATION_CLOSED })?;
                Ok(value)
            }
        }
    }
}

fn catalog(welcome: &ServerWelcome) -> Result<RepositoryGrants> {
    Ok(RepositoryGrants {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: CatalogMethod::RepositoryGrants,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        host_grant_id: host_grant()?,
        repositories: vec![GrantedRepository {
            grant_id: grant()?,
            label: ProtocolText::try_from("Clone fixture repository".to_owned())?,
            repository_path: "/fixture/repository".to_owned(),
        }],
    })
}

fn secret() -> AuthSecret {
    AuthSecret::from_bytes([7; 32])
}

fn limits() -> TransportLimits {
    TransportLimits {
        pending: 4,
        buffered_bytes: 32768,
        request_bytes: 1024,
        response_bytes: 4096,
        request_timeout: Duration::from_secs(30),
    }
}

fn hello() -> Result<ClientHello> {
    Ok(ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("clone-fixture-nonce-one".to_owned())?,
        client_version: ProtocolText::try_from("clone-fixture".to_owned())?,
    })
}

fn server(fixtures: Arc<Fixtures>) -> Result<Arc<RemoteServer<Handler>>> {
    Ok(Arc::new(RemoteServer::new(
        Handler(fixtures),
        secret(),
        incarnation()?,
        ProtocolText::try_from("clone-fixture".to_owned())?,
        limits(),
    )?))
}

async fn pair(
    server: Arc<RemoteServer<Handler>>,
) -> Fixture<(UnixStream, tokio::task::JoinHandle<Result<()>>)> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("clone-progress.sock");
    let listener = UnixListener::bind(&path)?;
    let client = UnixStream::connect(&path).await?;
    let (stream, _) = listener.accept().await?;
    let task = tokio::spawn(async move { server.serve_private_stream(stream).await });
    Ok((client, task))
}

async fn raw(
    server: Arc<RemoteServer<Handler>>,
) -> Fixture<(
    tokio_tungstenite::WebSocketStream<UnixStream>,
    ServerWelcome,
    tokio::task::JoinHandle<Result<()>>,
)> {
    let (stream, task) = pair(server).await?;
    let mut request = "ws://localhost/gitvane".into_client_request()?;
    request.headers_mut().insert("authorization", format!("Bearer {}", "07".repeat(32)).parse()?);
    let (mut socket, _) = tokio_tungstenite::client_async(request, stream).await?;
    let handshake = hello()?;
    socket.send(Message::Text(String::from_utf8(encode_hello(&handshake)?)?.into())).await?;
    let frame = timeout(WAIT, socket.next()).await?.ok_or("missing welcome")??;
    let welcome = decode_welcome(frame.into_text()?.as_bytes(), &handshake)?;
    let catalog_frame = timeout(WAIT, socket.next()).await?.ok_or("missing catalog")??;
    let catalog: RepositoryGrants = serde_json::from_str(&catalog_frame.into_text()?)?;
    catalog.validate()?;
    assert_eq!(catalog.session_id, welcome.session_id);
    assert_eq!(catalog.host_grant_id, host_grant()?);
    Ok((socket, welcome, task))
}

async fn sink(fixtures: &Fixtures) -> Fixture<CloneProgressSink> {
    let sink = timeout(WAIT, async {
        loop {
            let taken = fixtures.progress.lock().expect("fixture progress lock").take();
            if let Some(sink) = taken {
                return sink;
            }
            tokio::task::yield_now().await;
        }
    })
    .await?;
    Ok(sink)
}

fn value(response: RpcResponse<u32>) -> Fixture<u32> {
    match response {
        RpcResponse::Success(response) => Ok(response.result),
        RpcResponse::Failure(_) => Err("unexpected failure response".into()),
    }
}

fn notification(welcome: &ServerWelcome, sequence: u64) -> Result<RepositoryInvalidation> {
    Ok(RepositoryInvalidation {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: InvalidationMethod::RepositoryInvalidated,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        grant_id: grant()?,
        epoch: RequestId::new(1)?,
        sequence: RequestId::new(sequence)?,
        generation: RequestId::new(sequence)?,
        kind: InvalidationKind::Changed,
        head_oid: Some("b".repeat(HEAD_OID_HEX_DIGITS)),
        updated_refs: vec!["refs/heads/main".to_owned()],
        dirty_worktrees: vec![grant()?],
        timestamp: RequestId::new(1)?,
    })
}

async fn publish_observed_invalidation(
    sink: &InvalidationSink,
    event: RepositoryInvalidation,
    observed: &Arc<AtomicUsize>,
) -> TestResult {
    let (validated, consumed) = oneshot::channel();
    let observed = Arc::clone(observed);
    sink.publish(PendingInvalidation::new(
        event,
        async move {
            observed.fetch_add(1, Ordering::SeqCst);
            validated
                .send(())
                .map_err(|_| Error::RemoteTransport { reason: EVENT_VALIDATION_CLOSED })?;
            Ok(())
        },
        || Ok(()),
    )?)?;
    timeout(WAIT, consumed).await??;
    Ok(())
}

#[derive(Clone)]
struct InvalidationFlood {
    sink: InvalidationSink,
    welcome: ServerWelcome,
    validated: Arc<AtomicUsize>,
    stop: Cancellation,
}

impl InvalidationFlood {
    fn publish(&self) -> Result<()> {
        let flood = self.clone();
        self.sink.publish(PendingInvalidation::new(
            notification(&self.welcome, 1)?,
            async move {
                flood.validated.fetch_add(1, Ordering::SeqCst);
                if !flood.stop.requested() {
                    flood.publish()?;
                }
                Ok(())
            },
            || Ok(()),
        )?)
    }
}

#[tokio::test]
async fn published_updates_reach_the_peer_as_ordered_progress_messages() -> TestResult {
    let fixtures = Arc::new(Fixtures::default());
    let (mut socket, welcome, task) = raw(server(Arc::clone(&fixtures))?).await?;
    let progress_sink = sink(&fixtures).await?;
    let updates = vec![
        progress(CloneStage::Starting, 0),
        progress(CloneStage::Counting, 4),
        progress(CloneStage::Receiving, 9),
        succeeded(DESTINATION)?,
    ];
    for update in &updates {
        progress_sink.publish(job(JOB)?, update.clone())?;
    }
    let mut decoded: Vec<CloneProgressFrame> = Vec::new();
    for _ in 0..updates.len() {
        let frame = timeout(WAIT, socket.next()).await?.ok_or("missing progress frame")??;
        let message: ServerMessage<u32> = serde_json::from_str(&frame.into_text()?)?;
        let ServerMessage::Progress(frame) = message else {
            panic!("a clone progress frame must decode as ServerMessage::Progress")
        };
        frame.validate()?;
        decoded.push(frame);
    }
    assert!(!updates.is_empty());
    assert_eq!(decoded.len(), updates.len());
    assert_eq!(
        decoded.iter().map(|frame| frame.sequence.value()).collect::<Vec<u64>>(),
        (1..=updates.len() as u64).collect::<Vec<u64>>()
    );
    assert_eq!(
        decoded.iter().map(|frame| frame.update.clone()).collect::<Vec<CloneJobUpdate>>(),
        updates
    );
    assert!(decoded.iter().all(|frame| frame.session_id == welcome.session_id
        && frame.incarnation == welcome.incarnation
        && frame.job_id == job(JOB).expect("fixture job identifier")));
    assert_eq!(decoded.iter().filter(|frame| frame.update.is_terminal()).count(), 1);
    socket.send(Message::Close(None)).await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn sink_accepts_max_size_destination_and_refuses_terminal_capacity_and_queue_overflow()
-> TestResult {
    let mut observed: Vec<Refusal> = Vec::new();

    let (max_size, _max_size_receiver) = clone_progress_channel(session()?, incarnation()?);
    max_size.publish(job(JOB)?, succeeded(&max_size_path())?)?;

    let (terminal, _terminal_receiver) = clone_progress_channel(session()?, incarnation()?);
    terminal.publish(job(JOB)?, CloneJobUpdate::Finished(CloneCompletion::Cancelled))?;
    let Err(error) = terminal.publish(job(JOB)?, progress(CloneStage::Receiving, 1)) else {
        panic!("a publish after the terminal update must be refused")
    };
    observed.push(refusal_of(error)?);
    terminal.publish(job(SECOND_JOB)?, progress(CloneStage::Starting, 0))?;
    terminal.publish(job(THIRD_JOB)?, progress(CloneStage::Starting, 0))?;

    let (capacity, _capacity_receiver) = clone_progress_channel(session()?, incarnation()?);
    capacity.publish(job(JOB)?, progress(CloneStage::Starting, 0))?;
    capacity.publish(job(SECOND_JOB)?, progress(CloneStage::Starting, 0))?;
    let Err(error) = capacity.publish(job(THIRD_JOB)?, progress(CloneStage::Starting, 0)) else {
        panic!("a third concurrent job must be refused")
    };
    observed.push(refusal_of(error)?);

    let (overflow, _overflow_receiver) = clone_progress_channel(session()?, incarnation()?);
    let mut accepted = 0;
    let mut queue_refusal = None;
    for attempt in 0..MAX_PUBLISH_ATTEMPTS {
        match overflow.publish(job(JOB)?, progress(CloneStage::Receiving, attempt as u32)) {
            Ok(()) => accepted += 1,
            Err(error) => {
                queue_refusal = Some(refusal_of(error)?);
                break;
            }
        }
    }
    assert!(accepted > 0, "a fresh queue must accept progress before it overflows");
    assert!(accepted < MAX_PUBLISH_ATTEMPTS, "the queue must be bounded");
    let queue_refusal = queue_refusal.ok_or("a bounded queue must refuse excess progress")?;
    let Err(error) = overflow.publish(job(SECOND_JOB)?, progress(CloneStage::Starting, 0)) else {
        panic!("a full queue must not admit a new job")
    };
    assert_eq!(
        refusal_of(error)?,
        queue_refusal,
        "queue pressure must be reported before job registration"
    );
    observed.push(queue_refusal);

    assert_eq!(observed.len(), SINK_REFUSALS.len());
    assert_eq!(observed.as_slice(), SINK_REFUSALS.as_slice());
    Ok(())
}

// see NGG-291
#[tokio::test]
async fn a_job_id_evicted_from_the_retired_ring_can_be_reused_as_a_fresh_job() -> TestResult {
    let (progress_sink, mut receiver) = clone_progress_channel(session()?, incarnation()?);
    let reused = job(REUSED_JOB)?;
    progress_sink.publish(reused.clone(), CloneJobUpdate::Finished(CloneCompletion::Cancelled))?;
    timeout(WAIT, receiver.next()).await??;
    for index in 0..MAX_RETIRED_CLONE_JOB_IDS {
        let filler = RemoteCloneJobId::try_from(format!("{EVICTION_JOB_PREFIX}{index:03}"))?;
        progress_sink.publish(filler, CloneJobUpdate::Finished(CloneCompletion::Cancelled))?;
        timeout(WAIT, receiver.next()).await??;
    }
    progress_sink.publish(reused, CloneJobUpdate::Finished(CloneCompletion::Cancelled))?;
    timeout(WAIT, receiver.next()).await??;
    Ok(())
}

fn crafted_frame(
    session_id: RemoteSessionId,
    incarnation_id: RemoteIncarnationId,
    sequence: u64,
    update: CloneJobUpdate,
) -> Result<CloneProgressFrame> {
    Ok(CloneProgressFrame {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: CloneProgressMethod::CloneProgress,
        session_id,
        incarnation: incarnation_id,
        job_id: job(JOB)?,
        sequence: RequestId::new(sequence)?,
        update,
    })
}

struct GuardCase {
    reason: &'static str,
    frames: Vec<CloneProgressFrame>,
    expected: RemoteCloneRefusal,
}

fn guard_cases() -> Result<Vec<GuardCase>> {
    let foreign_session = RemoteSessionId::try_from(FOREIGN_SESSION.to_owned())?;
    let foreign_incarnation = RemoteIncarnationId::try_from(FOREIGN_INCARNATION.to_owned())?;
    Ok(vec![
        GuardCase {
            reason: "foreign-session",
            frames: vec![crafted_frame(
                foreign_session,
                incarnation()?,
                1,
                progress(CloneStage::Starting, 0),
            )?],
            expected: RemoteCloneRefusal::InvalidFrame,
        },
        GuardCase {
            reason: "foreign-incarnation",
            frames: vec![crafted_frame(
                session()?,
                foreign_incarnation,
                1,
                progress(CloneStage::Starting, 0),
            )?],
            expected: RemoteCloneRefusal::InvalidFrame,
        },
        GuardCase {
            reason: "first-sequence-is-not-one",
            frames: vec![crafted_frame(
                session()?,
                incarnation()?,
                2,
                progress(CloneStage::Starting, 0),
            )?],
            expected: RemoteCloneRefusal::StaleSequence,
        },
        GuardCase {
            reason: "sequence-gap",
            frames: vec![
                crafted_frame(session()?, incarnation()?, 1, progress(CloneStage::Starting, 0))?,
                crafted_frame(session()?, incarnation()?, 3, progress(CloneStage::Counting, 1))?,
            ],
            expected: RemoteCloneRefusal::StaleSequence,
        },
        GuardCase {
            reason: "stage-regression",
            frames: vec![
                crafted_frame(session()?, incarnation()?, 1, progress(CloneStage::Receiving, 0))?,
                crafted_frame(session()?, incarnation()?, 2, progress(CloneStage::Counting, 1))?,
            ],
            expected: RemoteCloneRefusal::StageRegressed,
        },
        GuardCase {
            reason: "frame-after-terminal",
            frames: vec![
                crafted_frame(
                    session()?,
                    incarnation()?,
                    1,
                    CloneJobUpdate::Finished(CloneCompletion::Cancelled),
                )?,
                crafted_frame(session()?, incarnation()?, 2, progress(CloneStage::Receiving, 1))?,
            ],
            expected: RemoteCloneRefusal::TerminalAlreadyDelivered,
        },
    ])
}

async fn crafted_peer(
    frames: Vec<CloneProgressFrame>,
) -> Fixture<(RemoteClient<Operation, u32>, tokio::task::JoinHandle<()>)> {
    let (client_stream, server_stream) = UnixStream::pair()?;
    let task = tokio::spawn(async move {
        let mut socket = tokio_tungstenite::accept_async(server_stream).await.expect("upgrade");
        let text = socket
            .next()
            .await
            .expect("hello frame")
            .expect("hello read")
            .into_text()
            .expect("text hello");
        let handshake = decode_hello(text.as_bytes()).expect("valid hello");
        let welcome = ServerWelcome {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: handshake.client_nonce.clone(),
            session_id: session().expect("fixture session"),
            incarnation: incarnation().expect("fixture incarnation"),
            daemon_version: ProtocolText::try_from("clone-fixture".to_owned()).expect("version"),
            request_bytes: limits().request_bytes,
            response_bytes: limits().response_bytes,
        };
        let grants = catalog(&welcome).expect("fixture catalog");
        grants.validate().expect("valid fixture catalog");
        socket
            .send(Message::Text(
                String::from_utf8(encode_welcome(&welcome, &handshake).expect("welcome encoding"))
                    .expect("utf8 welcome")
                    .into(),
            ))
            .await
            .expect("welcome write");
        socket
            .send(Message::Text(serde_json::to_string(&grants).expect("catalog encoding").into()))
            .await
            .expect("catalog write");
        for frame in frames {
            socket
                .send(Message::Text(serde_json::to_string(&frame).expect("frame encoding").into()))
                .await
                .expect("frame write");
        }
        let _closed = timeout(WAIT, socket.next()).await;
    });
    let client = RemoteClient::<Operation, u32>::connect_private_stream(
        client_stream,
        &secret(),
        hello()?,
        limits(),
    )
    .await?;
    Ok((client, task))
}

#[tokio::test]
async fn client_guard_refuses_foreign_stale_regressed_and_post_terminal_frames() -> TestResult {
    let cases = guard_cases()?;
    assert!(!cases.is_empty());
    assert!(cases.len() >= GUARDED_REFUSALS.len());
    let mut observed: Vec<RemoteCloneRefusal> = Vec::new();
    for case in &cases {
        let (mut client, peer) = crafted_peer(case.frames.clone()).await?;
        assert_eq!(client.host_grant(), &host_grant()?);
        let mut received = client.take_clone_progress().ok_or("missing clone progress")?;
        while let Ok(_accepted) = timeout(WAIT, received.next()).await? {}
        let outcome = timeout(WAIT, client.shutdown()).await?;
        let Err(error) = outcome else { panic!("{} must end the stream", case.reason) };
        let Error::RemoteClone { reason } = error else {
            panic!("{}: expected RemoteClone, got {error:?}", case.reason)
        };
        assert_eq!(reason, case.expected, "{}", case.reason);
        observed.push(reason);
        peer.abort();
        let _joined = peer.await;
    }
    assert_eq!(observed.len(), cases.len());
    assert_eq!(
        observed,
        cases.iter().map(|case| case.expected).collect::<Vec<RemoteCloneRefusal>>()
    );
    assert!(GUARDED_REFUSALS.iter().all(|kind| observed.contains(kind)));
    Ok(())
}

#[tokio::test]
async fn client_driver_fails_the_connection_once_the_clone_progress_queue_is_full() -> TestResult {
    let mut frames = Vec::with_capacity(MAX_PUBLISH_ATTEMPTS);
    for sequence in 1..=MAX_PUBLISH_ATTEMPTS as u64 {
        frames.push(crafted_frame(
            session()?,
            incarnation()?,
            sequence,
            progress(CloneStage::Receiving, sequence as u32),
        )?);
    }
    let (client, peer) = crafted_peer(frames).await?;
    timeout(WAIT, client.clone_progress_disconnected()).await?;
    let outcome = timeout(WAIT, client.shutdown()).await?;
    let Err(error) = outcome else {
        panic!("an undrained clone progress queue must end the connection")
    };
    let Error::RemoteTransport { reason } = error else {
        panic!("expected RemoteTransport, got {error:?}")
    };
    assert_eq!(reason, CLONE_PROGRESS_QUEUE_EXHAUSTED);
    assert_eq!(client.loss_limit(), Some(RemoteLossLimit::QueueOverflow));
    assert!(matches!(
        client.request(grant()?, Operation::Echo { value: 1 }).await,
        Err(Error::RemoteTransport { reason: CLONE_PROGRESS_QUEUE_EXHAUSTED })
    ));
    peer.abort();
    let _joined = peer.await;
    Ok(())
}

#[tokio::test]
async fn progress_invalidations_and_responses_share_one_connection() -> TestResult {
    let (event_sink, events) = invalidation_channel();
    let fixtures = Arc::new(Fixtures::default());
    *fixtures.events.lock().expect("fixture event lock") = Some(events);
    let (stream, task) = pair(server(Arc::clone(&fixtures))?).await?;
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &secret(),
        hello()?,
        limits(),
    )
    .await?;
    let progress_sink = sink(&fixtures).await?;
    let mut received_events = client.take_invalidations().ok_or("missing invalidations")?;
    let mut received_progress = client.take_clone_progress().ok_or("missing clone progress")?;
    assert_eq!(client.host_grant(), &host_grant()?);
    assert_eq!(client.repository_grants().repositories.len(), 1);

    let stages = [CloneStage::Starting, CloneStage::Counting, CloneStage::Receiving];
    let event_sequences: Vec<u64> = vec![1, 2];
    let reads: Vec<u32> = vec![11, 12];

    event_sink.publish(PendingInvalidation::new(
        notification(client.welcome(), event_sequences[0])?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    progress_sink.publish(job(JOB)?, progress(stages[0], 0))?;
    assert_eq!(
        value(client.request(grant()?, Operation::Echo { value: reads[0] }).await?)?,
        reads[0]
    );
    progress_sink.publish(job(JOB)?, progress(stages[1], 1))?;
    event_sink.publish(PendingInvalidation::new(
        notification(client.welcome(), event_sequences[1])?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    progress_sink.publish(job(JOB)?, progress(stages[2], 2))?;
    assert_eq!(
        value(client.request(grant()?, Operation::Echo { value: reads[1] }).await?)?,
        reads[1]
    );

    let mut observed_progress: Vec<CloneProgressFrame> = Vec::new();
    for _ in 0..stages.len() {
        observed_progress.push(timeout(WAIT, received_progress.next()).await??);
    }
    let mut observed_events: Vec<RepositoryInvalidation> = Vec::new();
    for _ in 0..event_sequences.len() {
        observed_events.push(timeout(WAIT, received_events.next()).await??);
    }
    assert!(!stages.is_empty() && !event_sequences.is_empty() && !reads.is_empty());
    assert_eq!(observed_progress.len(), stages.len());
    assert_eq!(observed_events.len(), event_sequences.len());
    assert_eq!(
        observed_progress.iter().map(|frame| frame.sequence.value()).collect::<Vec<u64>>(),
        (1..=stages.len() as u64).collect::<Vec<u64>>()
    );
    assert_eq!(
        observed_progress
            .iter()
            .map(|frame| frame.update.stage())
            .collect::<Vec<Option<CloneStage>>>(),
        stages.iter().copied().map(Some).collect::<Vec<Option<CloneStage>>>()
    );
    assert!(
        observed_progress
            .iter()
            .all(|frame| frame.job_id == job(JOB).expect("fixture job identifier"))
    );
    assert_eq!(
        observed_events.iter().map(|event| event.sequence.value()).collect::<Vec<u64>>(),
        event_sequences
    );
    assert!(observed_events.iter().all(|event| event.grant_id == grant().expect("fixture grant")
        && event.updated_refs == vec!["refs/heads/main".to_owned()]));
    assert_eq!(fixtures.reads.load(Ordering::SeqCst), reads.len());
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn invalidation_overflow_resyncs_once_and_keeps_session_live() -> TestResult {
    let (event_sink, events) = invalidation_channel();
    let fixtures = Arc::new(Fixtures::default());
    *fixtures.events.lock().expect("fixture event lock") = Some(events);
    let (stream, task) = pair(server(Arc::clone(&fixtures))?).await?;
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &secret(),
        hello()?,
        limits(),
    )
    .await?;
    let mut received = client.take_invalidations().ok_or("missing invalidations")?;
    const PUBLISHED_EVENTS: u64 = 17;
    for sequence in 1..=PUBLISHED_EVENTS {
        event_sink.publish(PendingInvalidation::new(
            notification(client.welcome(), sequence)?,
            async { Ok(()) },
            || Ok(()),
        )?)?;
    }
    let resync = timeout(WAIT, received.next()).await??;
    assert_eq!(resync.kind, InvalidationKind::ResyncRequired);
    assert_eq!(resync.sequence.value(), PUBLISHED_EVENTS + 1);
    let request = value(client.request(grant()?, Operation::Echo { value: 71 }).await?)?;
    assert_eq!(request, 71);
    event_sink.publish(PendingInvalidation::new(
        notification(client.welcome(), PUBLISHED_EVENTS + 1)?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    let changed = timeout(WAIT, received.next()).await??;
    assert_eq!(changed.kind, InvalidationKind::Changed);
    assert_eq!(changed.sequence.value(), PUBLISHED_EVENTS + 2);
    client.shutdown().await?;
    task.abort();
    let _joined = task.await;
    Ok(())
}

#[tokio::test]
async fn watch_failure_sends_resync_without_closing_session() -> TestResult {
    let (event_sink, events) = invalidation_channel();
    let fixtures = Arc::new(Fixtures::default());
    *fixtures.events.lock().expect("fixture event lock") = Some(events);
    let (stream, task) = pair(server(Arc::clone(&fixtures))?).await?;
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &secret(),
        hello()?,
        limits(),
    )
    .await?;
    let mut received = client.take_invalidations().ok_or("missing invalidations")?;
    event_sink.publish(PendingInvalidation::new(
        notification(client.welcome(), 1)?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    assert_eq!(timeout(WAIT, received.next()).await??.kind, InvalidationKind::Changed);
    event_sink.discontinue()?;
    let resync = timeout(WAIT, received.next()).await??;
    assert_eq!(resync.kind, InvalidationKind::ResyncRequired);
    assert_eq!(resync.sequence.value(), 2);
    assert_eq!(value(client.request(grant()?, Operation::Echo { value: 72 }).await?)?, 72);
    event_sink.publish(PendingInvalidation::new(
        notification(client.welcome(), 3)?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    let changed = timeout(WAIT, received.next()).await??;
    assert_eq!(changed.kind, InvalidationKind::Changed);
    assert_eq!(changed.sequence.value(), 3);
    client.shutdown().await?;
    task.abort();
    let _joined = task.await;
    Ok(())
}

#[tokio::test]
async fn client_invalidation_overflow_resyncs_once_during_an_admitted_command() -> TestResult {
    let (event_sink, events) = invalidation_channel();
    let second_grant = RemoteGrantId::try_from(SECOND_GRANT.to_owned())?;
    let fixtures = Arc::new(Fixtures {
        additional_grants: vec![GrantedRepository {
            grant_id: second_grant.clone(),
            label: ProtocolText::try_from(SECOND_GRANT.to_owned())?,
            repository_path: SECOND_REPOSITORY_PATH.to_owned(),
        }],
        ..Fixtures::default()
    });
    *fixtures.events.lock().map_err(|_| lock_failure())? = Some(events);
    let (admitted, admission) = oneshot::channel();
    let (release, released) = oneshot::channel();
    *fixtures.held.lock().map_err(|_| lock_failure())? =
        Some(HeldCommand { admitted, release: released });
    let (stream, task) = pair(server(Arc::clone(&fixtures))?).await?;
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &secret(),
        hello()?,
        limits(),
    )
    .await?;
    let mut received = client.take_invalidations().ok_or("missing invalidations")?;
    let client = Arc::new(client);
    let command_client = Arc::clone(&client);
    let mut command = tokio::spawn(async move {
        command_client.request(grant()?, Operation::Held { value: HELD_VALUE }).await
    });
    let observed = Arc::new(AtomicUsize::new(0));
    let outcome: TestResult = async {
        let admitted_at = timeout(WAIT, admission).await??;
        assert_eq!(client.repository_grants().repositories.len(), 2);
        let mut other_repository = notification(client.welcome(), 1)?;
        other_repository.grant_id = second_grant.clone();
        other_repository.dirty_worktrees = vec![second_grant.clone()];
        publish_observed_invalidation(&event_sink, other_repository.clone(), &observed).await?;
        for sequence in 1..=SATURATION_EVENTS {
            publish_observed_invalidation(
                &event_sink,
                notification(client.welcome(), sequence)?,
                &observed,
            )
            .await?;
        }
        assert_eq!(
            value(
                timeout(WAIT, client.request(grant()?, Operation::Echo { value: BARRIER_VALUE }))
                    .await??
            )?,
            BARRIER_VALUE
        );
        assert!(observed.load(Ordering::SeqCst) >= SATURATION_EVENTS as usize);
        assert!(!command.is_finished());
        let resync = timeout(WAIT, received.next()).await??;
        assert_eq!(resync.kind, InvalidationKind::ResyncRequired);
        assert_eq!(resync.sequence.value(), SATURATION_EVENTS);
        let mut next_epoch = notification(client.welcome(), 1)?;
        next_epoch.epoch = RequestId::new(resync.epoch.value() + 1)?;
        *fixtures.snapshot_event.lock().map_err(|_| lock_failure())? =
            Some((event_sink.clone(), next_epoch.clone()));
        assert_eq!(
            value(
                timeout(
                    WAIT,
                    client.request(grant()?, Operation::Snapshot { value: SNAPSHOT_VALUE })
                )
                .await??
            )?,
            SNAPSHOT_VALUE
        );
        let preserved = timeout(WAIT, received.next()).await??;
        assert_eq!(preserved, other_repository);
        let changed = timeout(WAIT, received.next()).await??;
        assert_eq!(changed, next_epoch);
        assert_eq!(fixtures.snapshots.load(Ordering::SeqCst), 1);
        release.send(()).map_err(|_| HELD_COMMAND_CLOSED)?;
        assert_eq!(
            value(timeout_at(admitted_at + COMMAND_RETURN_BOUND, &mut command).await???)?,
            HELD_VALUE
        );
        assert!(admitted_at.elapsed() < COMMAND_RETURN_BOUND);
        assert!(timeout(EVENT_QUIET_PERIOD, received.next()).await.is_err());
        Ok(())
    }
    .await;
    command.abort();
    let shutdown = timeout(WAIT, client.shutdown()).await;
    task.abort();
    let _joined = task.await;
    outcome?;
    shutdown??;
    Ok(())
}

#[tokio::test]
async fn admitted_command_completes_while_invalidations_remain_continuously_ready() -> TestResult {
    let (event_sink, events) = invalidation_channel();
    let fixtures = Arc::new(Fixtures::default());
    *fixtures.events.lock().map_err(|_| lock_failure())? = Some(events);
    let (admitted, admission) = oneshot::channel();
    let (release, released) = oneshot::channel();
    *fixtures.held.lock().map_err(|_| lock_failure())? =
        Some(HeldCommand { admitted, release: released });
    let (stream, task) = pair(server(Arc::clone(&fixtures))?).await?;
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &secret(),
        hello()?,
        limits(),
    )
    .await?;
    let mut received = client.take_invalidations().ok_or("missing invalidations")?;
    let flood = InvalidationFlood {
        sink: event_sink,
        welcome: client.welcome().clone(),
        validated: Arc::new(AtomicUsize::new(0)),
        stop: Cancellation::default(),
    };
    let client = Arc::new(client);
    let command_client = Arc::clone(&client);
    let mut command = tokio::spawn(async move {
        command_client.request(grant()?, Operation::Held { value: HELD_VALUE }).await
    });
    let outcome: TestResult = async {
        let admitted_at = timeout(WAIT, admission).await??;
        flood.publish()?;
        timeout(WAIT, async {
            while flood.validated.load(Ordering::SeqCst) < SATURATION_EVENTS as usize {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert!(flood.validated.load(Ordering::SeqCst) >= SATURATION_EVENTS as usize);
        assert!(!command.is_finished());
        release.send(()).map_err(|_| HELD_COMMAND_CLOSED)?;
        assert_eq!(
            value(timeout_at(admitted_at + COMMAND_RETURN_BOUND, &mut command).await???)?,
            HELD_VALUE
        );
        assert!(admitted_at.elapsed() < COMMAND_RETURN_BOUND);
        assert!(!flood.stop.requested());
        let resync = timeout(WAIT, received.next()).await??;
        assert_eq!(resync.kind, InvalidationKind::ResyncRequired);
        assert!(resync.sequence.value() >= SATURATION_EVENTS);
        Ok(())
    }
    .await;
    flood.stop.request();
    command.abort();
    let shutdown = timeout(WAIT, client.shutdown()).await;
    task.abort();
    let _joined = task.await;
    outcome?;
    shutdown??;
    Ok(())
}
