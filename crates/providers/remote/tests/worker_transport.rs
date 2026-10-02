#![cfg(unix)]

use std::sync::Mutex;
use std::time::Duration;

use providers_remote::{
    AuthSecret, Cancellation, ClientWorkerOutput, ReadHandler, RemoteClient, RemoteServer,
    TransportLimits, WORKER_OUTPUT_STREAM_CLOSED, WorkerFrameReceiver, WorkerFrameSink,
    worker_frame_channel,
};
use shared_errors::{Error, Result};
use shared_types::remote_leases::RemoteLeaseId;
use shared_types::remote_protocol::*;
use shared_types::remote_workers::*;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
type Fallible<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(5);
const GRANT: &str = "fixture-grant-one";
const FOREIGN_GRANT: &str = "fixture-grant-two";
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const PROFILE: &str = "echo";
const TASK: &str = "task-one";
const OTHER_TASK: &str = "task-two";
const OCCUPIED_PATH: &str = "/fixture/worktree";
const OCCUPIED_OWNER: &str = "remote:fixture-owner";
const OCCUPIED_TASK: &str = "occupying-task";
const UNBOUNDED_OWNER: &str = "remote:fixture\nowner";

#[derive(Clone, Copy)]
enum Script {
    Launch,
    Mismatch,
    Undeliverable,
    Occupied,
    Unbounded,
}

struct Fixture {
    script: Script,
    frames: Mutex<Option<WorkerFrameReceiver>>,
    delivered: mpsc::Sender<(RequestId, bool)>,
}

impl ReadHandler for Fixture {
    type Operation = WorkerControlOperation;
    type Output = WorkerControlResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }
    fn session_closed(&self, _: &RemoteSessionId) {}
    fn take_worker_output(&self, _: &ServerWelcome) -> Result<Option<WorkerFrameReceiver>> {
        Ok(self
            .frames
            .lock()
            .map_err(|_| Error::RemoteTransport { reason: "fixture frame lock" })?
            .take())
    }
    fn response_delivered(
        &self,
        _: &RemoteSessionId,
        id: RequestId,
        delivered: bool,
    ) -> Result<()> {
        self.delivered
            .try_send((id, delivered))
            .map_err(|_| Error::RemoteTransport { reason: "fixture delivery queue" })
    }
    fn resolve_grant(&self, request: &RpcRequest<WorkerControlOperation>) -> Result<RemoteGrantId> {
        Ok(request.grant_id.clone())
    }
    fn matches_result(
        &self,
        operation: &WorkerControlOperation,
        result: &WorkerControlResult,
    ) -> bool {
        match self.script {
            Script::Mismatch => true,
            Script::Undeliverable => false,
            Script::Launch | Script::Occupied | Script::Unbounded => result.matches(operation),
        }
    }
    async fn execute(
        &self,
        request: RpcRequest<WorkerControlOperation>,
        _: Cancellation,
    ) -> Result<WorkerControlResult> {
        let owner = match self.script {
            Script::Occupied => Some(OCCUPIED_OWNER),
            Script::Unbounded => Some(UNBOUNDED_OWNER),
            Script::Launch | Script::Mismatch | Script::Undeliverable => None,
        };
        if let Some(owner) = owner {
            return Err(Error::WorktreeOccupiedByAgent {
                worktree_path: OCCUPIED_PATH.to_owned(),
                owner: owner.to_owned(),
                task_id: OCCUPIED_TASK.to_owned(),
            });
        }
        match request.params {
            WorkerControlOperation::ListProfiles {} => Ok(WorkerControlResult::ProfilesListed {
                profiles: WorkerProfileList::try_from(Vec::new())?,
            }),
            WorkerControlOperation::Launch { profile_id, task_id, .. } => {
                let task_id = match self.script {
                    Script::Mismatch => WorkerTaskId::try_from(OTHER_TASK.to_owned())?,
                    _ => task_id,
                };
                Ok(WorkerControlResult::Launched { profile_id, task_id, lease_id: lease()? })
            }
        }
    }
}

struct Harness {
    client: RemoteClient<WorkerControlOperation, WorkerControlResult>,
    output: ClientWorkerOutput,
    sink: WorkerFrameSink,
    delivered: mpsc::Receiver<(RequestId, bool)>,
    serving: JoinHandle<Result<()>>,
}

async fn harness(script: Script) -> Fallible<Harness> {
    let (sink, frames) = worker_frame_channel();
    let (delivered_sender, delivered) = mpsc::channel(8);
    let fixture = Fixture { script, frames: Mutex::new(Some(frames)), delivered: delivered_sender };
    let server = RemoteServer::new(
        fixture,
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        TransportLimits::default(),
    )?;
    let (left, right) = UnixStream::pair()?;
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("fixture-client-nonce".to_owned())?,
        client_version: ProtocolText::try_from("fixture".to_owned())?,
    };
    let mut client = RemoteClient::connect_private_stream(
        right,
        &AuthSecret::from_bytes([7; 32]),
        hello,
        TransportLimits::default(),
    )
    .await?;
    let output = client.take_worker_output().ok_or("missing worker output")?;
    Ok(Harness { client, output, sink, delivered, serving })
}

fn grant(text: &str) -> Result<RemoteGrantId> {
    RemoteGrantId::try_from(text.to_owned())
}
fn lease() -> Result<RemoteLeaseId> {
    RemoteLeaseId::try_from(LEASE.to_owned())
}
fn launch_operation() -> Result<WorkerControlOperation> {
    Ok(WorkerControlOperation::Launch {
        profile_id: WorkerProfileId::try_from(PROFILE.to_owned())?,
        task_id: WorkerTaskId::try_from(TASK.to_owned())?,
        input: WorkerTaskInput::try_from("fixture input".to_owned())?,
    })
}
fn chunk(text: &str) -> Result<WorkerOutputUpdate> {
    Ok(WorkerOutputUpdate::Chunk {
        stream: WorkerStream::Stdout,
        text: WorkerOutputText::try_from(text.to_owned())?,
    })
}
fn finished() -> WorkerOutputUpdate {
    WorkerOutputUpdate::Finished { outcome: WorkerOutcome::Exited { code: 0 } }
}
fn frame(
    welcome: &ServerWelcome,
    grant_text: &str,
    sequence: u64,
    update: WorkerOutputUpdate,
) -> Result<WorkerOutputFrame> {
    Ok(WorkerOutputFrame::new(
        welcome.session_id.clone(),
        welcome.incarnation.clone(),
        grant(grant_text)?,
        lease()?,
        RequestId::new(sequence)?,
        update,
    ))
}

async fn launched(harness: &mut Harness) -> Fallible<RequestId> {
    let response = harness.client.request(grant(GRANT)?, launch_operation()?).await?;
    let RpcResponse::Success(success) = response else { return Err("launch was refused".into()) };
    let WorkerControlResult::Launched { lease_id, task_id, .. } = &success.result else {
        return Err("launch returned another result".into());
    };
    assert_eq!(lease_id, &lease()?);
    assert_eq!(task_id.as_str(), TASK);
    let (id, delivered) = timeout(WAIT, harness.delivered.recv()).await?.ok_or("no delivery")?;
    assert_eq!(id, success.id);
    assert!(delivered);
    Ok(success.id)
}

async fn assert_fails_closed(harness: Harness, reason: &str) -> TestResult {
    let Harness { client, mut output, serving, .. } = harness;
    let ended = timeout(WAIT, output.next()).await?;
    let closed = WORKER_OUTPUT_STREAM_CLOSED;
    assert!(
        matches!(&ended, Err(Error::RemoteTransport { reason }) if *reason == closed),
        "worker output must end after the refusal, got {ended:?}"
    );
    let refused = timeout(WAIT, client.request(grant(GRANT)?, launch_operation()?)).await?;
    assert!(
        matches!(refused, Err(Error::RemoteTransport { reason: "remote connection closed" })),
        "a refused session must not accept another launch: {refused:?}"
    );
    let result = timeout(WAIT, client.shutdown()).await?;
    assert!(
        matches!(&result, Err(Error::Validation { reason: actual }) if actual == reason),
        "expected {reason}, got {result:?}"
    );
    let served = timeout(WAIT, serving).await??;
    assert!(
        matches!(
            served,
            Err(Error::RemoteTransport { reason: "unsupported or failed WebSocket frame" })
        ),
        "the rejecting client drops the invalid session; expected peer EOF failure, got {served:?}"
    );
    Ok(())
}

#[tokio::test]
async fn acknowledged_launch_orders_output_and_terminal_frees_the_slot() -> TestResult {
    let mut harness = harness(Script::Launch).await?;
    launched(&mut harness).await?;
    let welcome = harness.client.welcome().clone();
    let updates = [chunk("first")?, chunk("second")?, finished()];
    let expected = updates.len();
    for (index, update) in updates.into_iter().enumerate() {
        harness.sink.send(frame(&welcome, GRANT, index as u64 + 1, update)?).await?;
    }
    let mut received = Vec::new();
    while received.len() < expected {
        received.push(timeout(WAIT, harness.output.next()).await??);
    }
    assert_eq!(received.len(), expected);
    let sequences: Vec<u64> = received.iter().map(|frame| frame.sequence().value()).collect();
    assert_eq!(sequences, vec![1, 2, 3]);
    assert_eq!(received.iter().filter(|frame| frame.update().is_terminal()).count(), 1);
    assert!(received.last().is_some_and(|frame| frame.update().is_terminal()));
    let relaunched = launched(&mut harness).await?;
    assert!(relaunched.value() > 1);
    harness.client.shutdown().await?;
    timeout(WAIT, harness.serving).await???;
    Ok(())
}

#[tokio::test]
async fn unsolicited_output_never_registers_a_lease() -> TestResult {
    let harness = harness(Script::Launch).await?;
    let welcome = harness.client.welcome().clone();
    harness.sink.send(frame(&welcome, GRANT, 1, chunk("early")?)?).await?;
    assert_fails_closed(harness, WORKER_OUTPUT_UNREGISTERED_LEASE).await
}

#[tokio::test]
async fn sequence_gap_fails_closed() -> TestResult {
    let mut harness = harness(Script::Launch).await?;
    launched(&mut harness).await?;
    let welcome = harness.client.welcome().clone();
    harness.sink.send(frame(&welcome, GRANT, 2, chunk("gap")?)?).await?;
    assert_fails_closed(harness, WORKER_OUTPUT_OUT_OF_ORDER).await
}

#[tokio::test]
async fn replayed_terminal_fails_closed() -> TestResult {
    let mut harness = harness(Script::Launch).await?;
    launched(&mut harness).await?;
    let welcome = harness.client.welcome().clone();
    harness.sink.send(frame(&welcome, GRANT, 1, finished())?).await?;
    let first = timeout(WAIT, harness.output.next()).await??;
    assert!(first.update().is_terminal());
    harness.sink.send(frame(&welcome, GRANT, 1, finished())?).await?;
    let replay = timeout(WAIT, harness.output.next()).await?;
    assert!(replay.is_err(), "a replayed terminal must not be delivered: {replay:?}");
    let Harness { client, serving, .. } = harness;
    let refused = timeout(WAIT, client.request(grant(GRANT)?, launch_operation()?)).await?;
    assert!(
        matches!(refused, Err(Error::RemoteTransport { reason: "remote connection closed" })),
        "a refused session must not accept another launch: {refused:?}"
    );
    let result = timeout(WAIT, client.shutdown()).await?;
    let unregistered = WORKER_OUTPUT_UNREGISTERED_LEASE;
    assert!(
        matches!(&result, Err(Error::Validation { reason }) if reason == unregistered),
        "got {result:?}"
    );
    let served = timeout(WAIT, serving).await??;
    assert!(
        matches!(
            served,
            Err(Error::RemoteTransport { reason: "unsupported or failed WebSocket frame" })
        ),
        "the rejecting client drops the invalid session; expected peer EOF failure, got {served:?}"
    );
    Ok(())
}

#[tokio::test]
async fn output_under_a_foreign_grant_fails_closed() -> TestResult {
    let mut harness = harness(Script::Launch).await?;
    launched(&mut harness).await?;
    let welcome = harness.client.welcome().clone();
    harness.sink.send(frame(&welcome, FOREIGN_GRANT, 1, chunk("foreign")?)?).await?;
    assert_fails_closed(harness, WORKER_OUTPUT_FOREIGN_GRANT).await
}

#[tokio::test]
async fn server_refuses_output_for_another_session() -> TestResult {
    let harness = harness(Script::Launch).await?;
    let welcome = harness.client.welcome().clone();
    let foreign = WorkerOutputFrame::new(
        RemoteSessionId::try_from("fixture-foreign-session".to_owned())?,
        welcome.incarnation.clone(),
        grant(GRANT)?,
        lease()?,
        RequestId::new(1)?,
        chunk("foreign")?,
    );
    harness.sink.send(foreign).await?;
    let served = timeout(WAIT, harness.serving).await?;
    let foreign_session = WORKER_OUTPUT_FOREIGN_SESSION;
    assert!(
        matches!(&served, Ok(Err(Error::RemoteTransport { reason })) if *reason == foreign_session),
        "got {served:?}"
    );
    let closed = timeout(WAIT, harness.sink.send(frame(&welcome, GRANT, 1, finished())?)).await?;
    assert!(closed.is_err(), "the server stream must close its receiver");
    Ok(())
}

#[tokio::test]
async fn mismatched_acknowledgement_is_outcome_unknown() -> TestResult {
    let harness = harness(Script::Mismatch).await?;
    let response = harness.client.request(grant(GRANT)?, launch_operation()?).await?;
    let RpcResponse::Failure(failure) = response else {
        return Err("a mismatched acknowledgement must not be published".into());
    };
    assert_eq!(failure.error.code, RpcFailureCode::OutcomeUnknown);
    assert!(failure.error.data.is_none());
    assert_fails_closed(harness, WORKER_LAUNCH_NOT_ACKNOWLEDGED).await
}

#[tokio::test]
async fn undeliverable_acknowledgement_reports_not_delivered() -> TestResult {
    let mut harness = harness(Script::Undeliverable).await?;
    let response = harness.client.request(grant(GRANT)?, launch_operation()?).await?;
    let RpcResponse::Failure(failure) = response else {
        return Err("an undelivered launch must not report success".into());
    };
    assert_eq!(failure.error.code, RpcFailureCode::OutcomeUnknown);
    let (_, delivered) = timeout(WAIT, harness.delivered.recv()).await?.ok_or("no delivery")?;
    assert!(!delivered);
    let served = timeout(WAIT, harness.serving).await?;
    assert!(matches!(served, Ok(Err(_))), "the server must end the session: {served:?}");
    Ok(())
}

#[tokio::test]
async fn occupied_refusal_keeps_its_typed_payload() -> TestResult {
    let mut harness = harness(Script::Occupied).await?;
    let response = harness.client.request(grant(GRANT)?, launch_operation()?).await?;
    let RpcResponse::Failure(failure) = response else {
        return Err("an occupied worktree must refuse".into());
    };
    assert_eq!(failure.error.code, RpcFailureCode::WorktreeOccupiedByAgent);
    let refusal = failure.error.data.ok_or("missing occupied payload")?;
    assert_eq!(refusal.worktree, OCCUPIED_PATH);
    assert_eq!(refusal.owner, OCCUPIED_OWNER);
    assert_eq!(refusal.task_id, OCCUPIED_TASK);
    let (_, delivered) = timeout(WAIT, harness.delivered.recv()).await?.ok_or("no delivery")?;
    assert!(delivered);
    harness.client.shutdown().await?;
    timeout(WAIT, harness.serving).await???;
    Ok(())
}

#[tokio::test]
async fn unbounded_occupied_refusal_degrades_without_ending_the_session() -> TestResult {
    let mut harness = harness(Script::Unbounded).await?;
    let attempts = 2;
    for _ in 0..attempts {
        let response = harness.client.request(grant(GRANT)?, launch_operation()?).await?;
        let RpcResponse::Failure(failure) = response else {
            return Err("an occupied worktree must refuse".into());
        };
        assert_eq!(failure.error.code, RpcFailureCode::ExecutionFailed);
        assert!(failure.error.data.is_none());
        let (_, delivered) = timeout(WAIT, harness.delivered.recv()).await?.ok_or("no delivery")?;
        assert!(delivered, "the degraded refusal must reach the client");
    }
    harness.client.shutdown().await?;
    timeout(WAIT, harness.serving).await???;
    Ok(())
}
