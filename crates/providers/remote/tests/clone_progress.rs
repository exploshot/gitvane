#![cfg(unix)]

use futures_util::{SinkExt, StreamExt};
use providers_remote::{
    AuthSecret, Cancellation, CloneProgressReceiver, CloneProgressSink, ReadHandler, RemoteClient,
    RemoteServer, TransportLimits, clone_progress_channel,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_clone::{
    CloneCompletion, CloneDestination, CloneJobUpdate, CloneProgressFrame, CloneProgressMethod,
    CloneProgressUpdate, CloneStage,
};
use shared_types::remote_codec::{decode_hello, decode_welcome, encode_hello, encode_welcome};
use shared_types::remote_events::ServerMessage;
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION,
    RemoteCloneJobId, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId, RpcMethod,
    RpcOperation, RpcRequest, RpcResponse, ServerWelcome,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(2);
const GRANT: &str = "clone-fixture-grant-one";
const HOST_GRANT: &str = "clone-fixture-host-grant";
const JOB: &str = "clone-fixture-job-one";
const SESSION: &str = "clone-fixture-session";
const INCARNATION: &str = "clone-fixture-daemon";
const FOREIGN_SESSION: &str = "clone-foreign-session";
const FOREIGN_INCARNATION: &str = "clone-foreign-daemon";
const DESTINATION: &str = "/srv/repositories/fixture";
const HEAD_OID_HEX_DIGITS: usize = 40;
const GUARDED_REFUSALS: [RemoteCloneRefusal; 4] = [
    RemoteCloneRefusal::InvalidFrame,
    RemoteCloneRefusal::StaleSequence,
    RemoteCloneRefusal::StageRegressed,
    RemoteCloneRefusal::TerminalAlreadyDelivered,
];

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

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Operation {
    value: u32,
}

impl RpcOperation for Operation {
    fn method(&self) -> RpcMethod {
        RpcMethod::RepositoryRead
    }
}

#[derive(Default)]
struct Fixtures {
    progress: Mutex<Option<CloneProgressSink>>,
}

struct Handler(Arc<Fixtures>);

impl ReadHandler for Handler {
    type Operation = Operation;
    type Output = u32;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        catalog(welcome).map(Some)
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
        operation.value == *result
    }

    async fn execute(&self, request: RpcRequest<Operation>, _: Cancellation) -> Result<u32> {
        Ok(request.params.value)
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
