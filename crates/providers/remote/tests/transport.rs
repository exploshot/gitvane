#![cfg(unix)]

use std::net::Shutdown;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use providers_remote::{
    AuthSecret, Cancellation, ReadHandler, RemoteClient, RemoteServer, TransportLimits,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use shared_errors::{Error, RemoteProtocolRefusal, Result};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_codec::{
    ProtocolBinding, decode_hello, decode_welcome, encode_hello, encode_welcome,
};
use shared_types::remote_connect::RemoteLossLimit;
use shared_types::remote_events::{InvalidationKind, MAX_INVALIDATION_BYTES};
use shared_types::remote_protocol::*;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, oneshot};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const WAIT: Duration = Duration::from_secs(2);
const COUNT_POLL: Duration = Duration::from_millis(1);
const REAP_GRACE_EXCEEDED: Duration = Duration::from_secs(1);
const MUTATION_REAP_TEST_TIMEOUT: Duration = Duration::from_millis(250);
const STUCK_READ_BURST: usize = 32;
const PARTIAL_CHUNKS_FOR_BUDGET: usize = 2;
const REQUEST_BUFFER_COPIES: usize = 2;
const CONCURRENT_LARGE_REQUESTS: usize = 2;
const LARGE_REQUEST_PADDING_FRAMES: usize = 5;
const SESSION_CLOSE_LIMIT: Duration = Duration::from_millis(750);
const CLIENT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const CLIENT_HEARTBEAT_EXPIRY: Duration = Duration::from_secs(11);
const READ_REQUEST_DEADLINE: Duration = Duration::from_secs(2);
const CANCELLATION_EXPIRY: Duration = Duration::from_secs(11);
const AUTH_SECRET_BYTES: usize = 32;
const AUTH_SECRET_HEX_BYTE: &str = "07";
const SOCKET_URL: &str = "ws://localhost/gitvane";
const CAPACITY_EXHAUSTED: &str = "client request capacity exhausted";
const ADMISSION_TIMED_OUT: &str = "client request admission timed out";
const INVALIDATION_VALIDATION_FAILED: &str = "fixture invalidation validation failed";
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const PONG_DEADLINE: Duration = Duration::from_secs(10);
const DRIVER_TICK: Duration = Duration::from_millis(50);
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(10);
const SHORT_READ_DEADLINE: Duration = Duration::from_millis(100);
const SCRIPTED_SESSION: &str = "scripted-session";
const SCRIPTED_INCARNATION: &str = "scripted-incarnation";
const SCRIPTED_VERSION: &str = "scripted-version";
const AFTER_TERMINAL_READ_VALUE: u32 = 2;
const GRANT: &str = "fixture-grant-one";
const HOST_REPOSITORY_ROOT: &str = "/fixture/repository";
const CANONICAL_TARGET_NAME: &str = "canon\tsitory\u{e9}";
const CANONICAL_TARGET_QUOTED: &str = "canon\\tsitory\\303\\251";
const CANONICAL_TARGET_MIXED: &str = "canon\\tsitory\u{e9}";
const LATE_REPOSITORY_ROOT: &str = "/fixture/late-root";
const LATE_GRANT: &str = "fixture-grant-late";
const HOST_WORKTREE_RELATIVE: &str = "worktrees/feature";
const HOST_GRANT: &str = "fixture-host-grant-one";
const LOWER_PROTOCOL_VERSION: u16 = REMOTE_PROTOCOL_VERSION - 1;
const HIGHER_PROTOCOL_VERSION: u16 = REMOTE_PROTOCOL_VERSION + 1;
fn pinned_refusal_frame() -> String {
    format!(
        r#"{{"kind":"protocolVersionRefusal","serverVersion":{REMOTE_PROTOCOL_VERSION},"clientVersion":{LOWER_PROTOCOL_VERSION}}}"#
    )
}
fn grant() -> Result<RemoteGrantId> {
    RemoteGrantId::try_from(GRANT.to_owned())
}

fn host_grant() -> Result<RemoteGrantId> {
    RemoteGrantId::try_from(HOST_GRANT.to_owned())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", deny_unknown_fields)]
enum Operation {
    Immediate { value: u32 },
    Held { value: u32 },
    Stuck { value: u32 },
    Mutation { value: u32 },
    HeldMutation { value: u32 },
    RefusedMutation { value: u32 },
    InvalidMutation { value: u32 },
    DatabaseNewer { value: u32 },
    OldDatabaseNewer { value: u32 },
    UncertainMutation { value: u32 },
    GitExitMutation { value: u32 },
    OccupiedMutation { value: u32 },
    UncertainTransport { value: u32 },
    Padded { value: u32, padding: String },
    PaddedMutation { padding: String },
    Counted { value: CountedValue },
}

#[derive(Clone, Debug)]
struct CountedValue {
    value: u32,
    encoded: Arc<AtomicUsize>,
}

impl Serialize for CountedValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.encoded.fetch_add(1, Ordering::SeqCst);
        self.value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for CountedValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        Ok(Self { value: u32::deserialize(deserializer)?, encoded: Arc::default() })
    }
}

impl RpcOperation for Operation {
    fn method(&self) -> RpcMethod {
        match self {
            Self::Mutation { .. }
            | Self::HeldMutation { .. }
            | Self::RefusedMutation { .. }
            | Self::InvalidMutation { .. }
            | Self::DatabaseNewer { .. }
            | Self::OldDatabaseNewer { .. }
            | Self::GitExitMutation { .. }
            | Self::OccupiedMutation { .. } => RpcMethod::RepositoryMutation,
            Self::PaddedMutation { .. } => RpcMethod::RepositoryMutation,
            Self::UncertainMutation { .. } => RpcMethod::RepositoryMutation,
            Self::UncertainTransport { .. } => RpcMethod::RepositoryTransport,
            Self::Immediate { .. }
            | Self::Held { .. }
            | Self::Stuck { .. }
            | Self::Padded { .. }
            | Self::Counted { .. } => RpcMethod::RepositoryRead,
        }
    }
}

#[derive(Default)]
struct State {
    sessions: AtomicUsize,
    grant_revoked: AtomicBool,
    started: AtomicUsize,
    cancelled: AtomicUsize,
    finished: AtomicUsize,
    release: Notify,
    close_on_open: Mutex<Option<StdUnixStream>>,
    symlinked_grant: Mutex<Option<(String, String)>>,
    late_root: AtomicBool,
    external_stderr: Option<String>,
}

impl State {
    fn granted_root(&self) -> String {
        match self.symlinked_grant.lock().expect("symlinked grant lock").as_ref() {
            Some((granted, _)) => granted.clone(),
            None => HOST_REPOSITORY_ROOT.to_owned(),
        }
    }
    fn git_exit_stderr(&self) -> String {
        if let Some(stderr) = &self.external_stderr {
            return stderr.clone();
        }
        let root = self.granted_root();
        let canonical = self.symlinked_grant.lock().expect("symlinked grant lock").clone();
        if self.late_root.load(Ordering::SeqCst) {
            return format!("fatal: cannot lock {LATE_REPOSITORY_ROOT}/.git/index.lock");
        }
        match canonical {
            Some((_, directory)) => format!(
                "fatal: cannot lock {root}/.git/index.lock \"{directory}/{CANONICAL_TARGET_QUOTED}/x\" {directory}/{CANONICAL_TARGET_MIXED}/y"
            ),
            None => format!("fatal: cannot lock {root}/.git/index.lock"),
        }
    }
}

struct Handler(Arc<State>);
impl ReadHandler for Handler {
    type Operation = Operation;
    type Output = u32;
    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        self.0.sessions.fetch_add(1, Ordering::SeqCst);
        if let Some(stream) = self.0.close_on_open.lock().expect("close fixture lock").take() {
            stream.shutdown(Shutdown::Both).expect("close fixture socket");
        }
        Ok(())
    }
    fn session_closed(&self, _: &RemoteSessionId) {
        self.0.sessions.fetch_sub(1, Ordering::SeqCst);
    }
    fn resolve_grant(&self, request: &RpcRequest<Operation>) -> Result<RemoteGrantId> {
        let grant = grant()?;
        if request.grant_id != grant || self.0.grant_revoked.load(Ordering::SeqCst) {
            return Err(Error::RepositoryNotInSession { path: None });
        }
        Ok(grant)
    }
    fn matches_result(&self, operation: &Operation, result: &u32) -> bool {
        match operation {
            Operation::Immediate { value }
            | Operation::Held { value }
            | Operation::Stuck { value }
            | Operation::Mutation { value }
            | Operation::HeldMutation { value }
            | Operation::RefusedMutation { value }
            | Operation::InvalidMutation { value }
            | Operation::DatabaseNewer { value }
            | Operation::OldDatabaseNewer { value }
            | Operation::UncertainMutation { value }
            | Operation::GitExitMutation { value }
            | Operation::OccupiedMutation { value }
            | Operation::UncertainTransport { value }
            | Operation::Padded { value, .. } => value == result,
            Operation::PaddedMutation { padding } => padding.len() == *result as usize,
            Operation::Counted { value } => value.value == *result,
        }
    }
    async fn execute(
        &self,
        request: RpcRequest<Operation>,
        cancellation: Cancellation,
    ) -> Result<u32> {
        self.0.started.fetch_add(1, Ordering::SeqCst);
        let value = match request.params {
            Operation::Stuck { .. } => {
                cancellation.cancelled().await;
                self.0.cancelled.fetch_add(1, Ordering::SeqCst);
                std::future::pending().await
            }
            Operation::RefusedMutation { value } => {
                return Err(Error::RevertMainlineRequired { commit_oid: format!("{value:040x}") });
            }
            Operation::InvalidMutation { .. } => {
                return Err(Error::Validation { reason: "invalid remote input".to_owned() });
            }
            Operation::DatabaseNewer { .. } => {
                return Err(Error::PeerDatabaseNewer { version_found: 126, version_expected: 125 });
            }
            Operation::OldDatabaseNewer { .. } => {
                return Err(Error::RemoteCall {
                    code: "peer_database_newer",
                    class: shared_errors::ErrorClass::Refused,
                    message:
                        "gv is older than the database schema (found version 126, expected 125)"
                            .to_owned(),
                });
            }
            Operation::GitExitMutation { .. } => {
                return Err(Error::GitExit {
                    operation: "fixture",
                    exit_code: 128,
                    stdout: String::new(),
                    stderr: self.0.git_exit_stderr(),
                });
            }
            Operation::OccupiedMutation { .. } => {
                return Err(Error::WorktreeOccupiedByAgent {
                    worktree_path: format!("{}/{HOST_WORKTREE_RELATIVE}", self.0.granted_root()),
                    owner: "remote:fixture-owner".to_owned(),
                    task_id: "occupying-task".to_owned(),
                });
            }
            Operation::UncertainMutation { .. } | Operation::UncertainTransport { .. } => {
                return Err(Error::RemoteTransport { reason: "remote effect unconfirmed" });
            }
            Operation::Immediate { value }
            | Operation::Mutation { value }
            | Operation::Padded { value, .. } => value,
            Operation::PaddedMutation { padding } => {
                assert!(padding.bytes().all(|byte| byte == b'x'));
                u32::try_from(padding.len()).map_err(|_| Error::Validation {
                    reason: "fixture payload exceeds u32".to_owned(),
                })?
            }
            Operation::Counted { value } => value.value,
            Operation::Held { value } | Operation::HeldMutation { value } => {
                let release = self.0.release.notified();
                tokio::pin!(release);
                release.as_mut().enable();
                tokio::select! {
                    _ = release.as_mut() => {},
                    _ = cancellation.cancelled() => {
                        self.0.cancelled.fetch_add(1, Ordering::SeqCst);
                        release.await;
                    },
                }
                value
            }
        };
        self.0.finished.fetch_add(1, Ordering::SeqCst);
        Ok(value)
    }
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
        client_nonce: HandshakeNonce::try_from("fixture-client-nonce".to_owned())?,
        client_version: ProtocolText::try_from("fixture".to_owned())?,
    })
}
fn server(state: Arc<State>, limits: TransportLimits) -> Result<Arc<RemoteServer<Handler>>> {
    Ok(Arc::new(RemoteServer::new(
        Handler(state),
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        limits,
    )?))
}
async fn pair<H: ReadHandler>(
    server: Arc<RemoteServer<H>>,
) -> std::result::Result<
    (UnixStream, tokio::task::JoinHandle<Result<()>>),
    Box<dyn std::error::Error>,
> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("remote.sock");
    let listener = UnixListener::bind(&path)?;
    let client = UnixStream::connect(&path).await?;
    let (stream, _) = listener.accept().await?;
    let task = tokio::spawn(async move { server.serve_private_stream(stream).await });
    Ok((client, task))
}
async fn connect(
    server: Arc<RemoteServer<Handler>>,
) -> std::result::Result<
    (RemoteClient<Operation, u32>, tokio::task::JoinHandle<Result<()>>),
    Box<dyn std::error::Error>,
> {
    connect_with(server, limits()).await
}
async fn connect_with(
    server: Arc<RemoteServer<Handler>>,
    client_limits: TransportLimits,
) -> std::result::Result<
    (RemoteClient<Operation, u32>, tokio::task::JoinHandle<Result<()>>),
    Box<dyn std::error::Error>,
> {
    let (stream, task) = pair(server).await?;
    let client = RemoteClient::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        client_limits,
    )
    .await?;
    Ok((client, task))
}

#[tokio::test]
async fn mismatched_client_hello_versions_receive_bounded_typed_refusals_and_close() -> TestResult {
    for client_version in [LOWER_PROTOCOL_VERSION, HIGHER_PROTOCOL_VERSION] {
        let state = Arc::new(State::default());
        let (stream, task) = pair(server(Arc::clone(&state), limits())?).await?;
        let mut request = SOCKET_URL.into_client_request()?;
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {}", AUTH_SECRET_HEX_BYTE.repeat(AUTH_SECRET_BYTES)).parse()?,
        );
        let (mut socket, _) = tokio_tungstenite::client_async(request, stream).await?;
        let mut hello = hello()?;
        hello.protocol_version = client_version;
        socket.send(Message::Text(serde_json::to_string(&hello)?.into())).await?;
        let frame = timeout(WAIT, socket.next()).await?.ok_or("missing refusal frame")??;
        let text = frame.into_text()?;
        assert!(text.len() <= MIN_FRAME_BYTES);
        let refusal: ServerVersionRefusal = serde_json::from_str(&text)?;
        assert_eq!(refusal.server_version, REMOTE_PROTOCOL_VERSION);
        assert_eq!(refusal.client_version, client_version);
        assert!(matches!(
            decode_welcome(text.as_bytes(), &hello),
            Err(Error::RemoteProtocolVersionMismatch { server_version, client_version: observed })
                if server_version == REMOTE_PROTOCOL_VERSION && observed == client_version
        ));
        let close = timeout(WAIT, socket.next()).await?.ok_or("missing close frame")??;
        assert!(matches!(close, Message::Close(_)));
        assert!(matches!(
            timeout(WAIT, task).await??,
            Err(Error::RemoteProtocolVersionMismatch { server_version, client_version: observed })
                if server_version == REMOTE_PROTOCOL_VERSION && observed == client_version
        ));
        assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
        assert_eq!(state.started.load(Ordering::SeqCst), 0);
    }
    Ok(())
}

#[test]
fn refusal_codec_rejects_oversized_and_unbound_versions() -> TestResult {
    let hello = hello()?;
    assert!(matches!(
        decode_welcome(&vec![b'x'; MIN_FRAME_BYTES + 1], &hello),
        Err(Error::RemoteProtocol { reason: RemoteProtocolRefusal::FrameTooLarge })
    ));
    for refusal in [
        ServerVersionRefusal {
            kind: ServerVersionRefusalKind::ProtocolVersionRefusal,
            server_version: LOWER_PROTOCOL_VERSION,
            client_version: HIGHER_PROTOCOL_VERSION,
        },
        ServerVersionRefusal {
            kind: ServerVersionRefusalKind::ProtocolVersionRefusal,
            server_version: REMOTE_PROTOCOL_VERSION,
            client_version: REMOTE_PROTOCOL_VERSION,
        },
    ] {
        let bytes = serde_json::to_vec(&refusal)?;
        assert!(matches!(
            decode_welcome(&bytes, &hello),
            Err(Error::RemoteProtocol { reason: RemoteProtocolRefusal::InvalidEnvelope })
        ));
    }
    Ok(())
}

#[test]
fn refusal_codec_decodes_pinned_wire_fixture_without_encoding() -> TestResult {
    let mut hello = hello()?;
    hello.protocol_version = LOWER_PROTOCOL_VERSION;
    assert!(matches!(
        decode_welcome(pinned_refusal_frame().as_bytes(), &hello),
        Err(Error::RemoteProtocolVersionMismatch { server_version, client_version })
            if server_version == REMOTE_PROTOCOL_VERSION && client_version == LOWER_PROTOCOL_VERSION
    ));
    let missing_kind = format!(
        r#"{{"serverVersion":{REMOTE_PROTOCOL_VERSION},"clientVersion":{LOWER_PROTOCOL_VERSION}}}"#
    );
    assert!(matches!(
        decode_welcome(missing_kind.as_bytes(), &hello),
        Err(Error::RemoteProtocol { reason: RemoteProtocolRefusal::InvalidEnvelope })
    ));
    Ok(())
}

#[tokio::test]
async fn client_connect_maps_version_refusal_with_both_versions() -> TestResult {
    let (client_stream, server_stream) = UnixStream::pair()?;
    let task = tokio::spawn(async move {
        let mut socket = tokio_tungstenite::accept_async(server_stream).await?;
        let frame = socket.next().await.ok_or("missing client hello")??;
        let hello = decode_hello(frame.into_text()?.as_bytes())?;
        let refusal = ServerVersionRefusal {
            kind: ServerVersionRefusalKind::ProtocolVersionRefusal,
            server_version: LOWER_PROTOCOL_VERSION,
            client_version: hello.protocol_version,
        };
        socket.send(Message::Text(serde_json::to_string(&refusal)?.into())).await?;
        socket.send(Message::Close(None)).await?;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    let result = RemoteClient::<Operation, u32>::connect_private_stream(
        client_stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        limits(),
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::RemoteProtocolVersionMismatch { server_version, client_version })
            if server_version == LOWER_PROTOCOL_VERSION && client_version == REMOTE_PROTOCOL_VERSION
    ));
    timeout(WAIT, task).await??.map_err(|error| error as Box<dyn std::error::Error>)?;
    Ok(())
}

#[tokio::test]
async fn equal_protocol_version_opens_session() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(Arc::clone(&state), limits())?).await?;
    assert_eq!(state.sessions.load(Ordering::SeqCst), 1);
    client.shutdown().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn revoked_grant_returns_authorization_refusals_without_closing_session() -> TestResult {
    let state = Arc::new(State::default());
    let server = server(Arc::clone(&state), limits())?;
    let (client, task) = connect(server).await?;
    let granted = grant()?;
    state.grant_revoked.store(true, Ordering::SeqCst);
    for value in [1, 2] {
        let response =
            timeout(WAIT, client.request(granted.clone(), Operation::Immediate { value }))
                .await??;
        assert!(
            matches!(response, RpcResponse::Failure(failure) if failure.error.code == RpcFailureCode::Unauthorized)
        );
        assert_eq!(state.sessions.load(Ordering::SeqCst), 1);
    }
    state.grant_revoked.store(false, Ordering::SeqCst);
    let response =
        timeout(WAIT, client.request(granted, Operation::Immediate { value: 3 })).await??;
    assert!(matches!(response, RpcResponse::Success(success) if success.result == 3));
    client.shutdown().await?;
    timeout(WAIT, task).await???;
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    Ok(())
}
async fn scripted_handshake(
    stream: UnixStream,
) -> Fixture<(WebSocketStream<UnixStream>, ServerWelcome)> {
    use shared_types::remote_codec::{decode_hello, encode_welcome};
    let mut socket = tokio_tungstenite::accept_async(stream).await?;
    let hello_frame = socket.next().await.ok_or("missing client hello")??;
    let hello_text = hello_frame.into_text()?;
    let client_hello = decode_hello(hello_text.as_bytes())?;
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: client_hello.client_nonce.clone(),
        session_id: RemoteSessionId::try_from(SCRIPTED_SESSION.to_owned())?,
        incarnation: RemoteIncarnationId::try_from(SCRIPTED_INCARNATION.to_owned())?,
        daemon_version: ProtocolText::try_from(SCRIPTED_VERSION.to_owned())?,
        request_bytes: limits().request_bytes,
        response_bytes: limits().response_bytes,
    };
    let catalog = RepositoryGrants {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: CatalogMethod::RepositoryGrants,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        host_grant_id: host_grant()?,
        repositories: vec![GrantedRepository {
            grant_id: grant()?,
            label: ProtocolText::try_from("Scripted repository".to_owned())?,
            repository_path: HOST_REPOSITORY_ROOT.to_owned(),
        }],
    };
    catalog.validate()?;
    socket
        .send(Message::Text(String::from_utf8(encode_welcome(&welcome, &client_hello)?)?.into()))
        .await?;
    socket.send(Message::Text(serde_json::to_string(&catalog)?.into())).await?;
    Ok((socket, welcome))
}
fn reservation(limits: &TransportLimits) -> usize {
    limits.request_bytes * REQUEST_BUFFER_COPIES + limits.response_bytes
}
async fn spawn_request(
    client: &Arc<RemoteClient<Operation, u32>>,
    operation: Operation,
) -> tokio::task::JoinHandle<Result<RpcResponse<u32>>> {
    let caller = Arc::clone(client);
    let mut request = Box::pin(async move { caller.request(grant()?, operation).await });
    assert!(
        futures_util::poll!(request.as_mut()).is_pending(),
        "a request must enter admission before it is spawned"
    );
    tokio::spawn(request)
}
async fn count(counter: &AtomicUsize, expected: usize) -> TestResult {
    timeout(WAIT, async {
        while counter.load(Ordering::SeqCst) != expected {
            tokio::time::sleep(COUNT_POLL).await;
        }
    })
    .await
    .map_err(|_| format!("counter did not reach {expected}"))?;
    Ok(())
}
fn value(response: RpcResponse<u32>) -> std::result::Result<u32, Box<dyn std::error::Error>> {
    match response {
        RpcResponse::Success(response) => Ok(response.result),
        RpcResponse::Failure(_) => Err("unexpected failure response".into()),
    }
}

#[tokio::test]
async fn wrong_token_and_origin_never_open_a_session() -> TestResult {
    let state = Arc::new(State::default());
    let server = server(Arc::clone(&state), limits())?;
    let (stream, task) = pair(Arc::clone(&server)).await?;
    let result = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([8; 32]),
        hello()?,
        limits(),
    )
    .await;
    let Err(error) = result else { panic!("wrong token must not open a session") };
    assert!(matches!(error, Error::Authentication { .. }));
    let observed = timeout(WAIT, task).await??;
    let Err(error) = observed else { panic!("server task must observe the same refusal") };
    let Error::RemoteTransport { reason } = error else {
        panic!("expected RemoteTransport, got {error:?}")
    };
    assert_eq!(reason, "HTTP authentication or upgrade failed");
    let (stream, task) = pair(server).await?;
    let mut request = SOCKET_URL.into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", AUTH_SECRET_HEX_BYTE.repeat(AUTH_SECRET_BYTES)).parse()?,
    );
    request.headers_mut().insert("origin", "https://untrusted.example".parse()?);
    let upgrade = tokio_tungstenite::client_async(request, stream).await;
    let Err(error) = upgrade else { panic!("wrong origin must not upgrade") };
    let tokio_tungstenite::tungstenite::Error::Http(response) = error else {
        panic!("expected an HTTP error, got {error:?}")
    };
    assert_eq!(response.status(), tokio_tungstenite::tungstenite::http::StatusCode::UNAUTHORIZED);
    let observed = timeout(WAIT, task).await??;
    let Err(error) = observed else { panic!("server task must observe the same refusal") };
    let Error::RemoteTransport { reason } = error else {
        panic!("expected RemoteTransport, got {error:?}")
    };
    assert_eq!(reason, "HTTP authentication or upgrade failed");
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    assert_eq!(state.started.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn authenticated_client_close_before_hello_is_typed() -> TestResult {
    let state = Arc::new(State::default());
    let server = server(Arc::clone(&state), limits())?;
    let (stream, task) = pair(server).await?;
    let mut request = SOCKET_URL.into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", AUTH_SECRET_HEX_BYTE.repeat(AUTH_SECRET_BYTES)).parse()?,
    );
    let (mut socket, _) = tokio_tungstenite::client_async(request, stream).await?;
    socket.send(Message::Close(None)).await?;
    drop(socket);
    let observed = timeout(WAIT, task).await??;
    assert!(matches!(observed, Err(Error::RemotePeerClosed)));
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn client_close_during_http_upgrade_is_typed() -> TestResult {
    let state = Arc::new(State::default());
    let server = server(Arc::clone(&state), limits())?;
    let (stream, task) = pair(server).await?;
    drop(stream);
    let observed = timeout(WAIT, task).await??;
    assert!(matches!(observed, Err(Error::RemotePeerClosed)));
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn idle_http_handshakes_remain_transport_errors_before_a_session_exists() -> TestResult {
    let (client_stream, _server_stream) = UnixStream::pair()?;
    let client_task = tokio::spawn(async move {
        RemoteClient::<Operation, u32>::connect_private_stream(
            client_stream,
            &AuthSecret::from_bytes([7; AUTH_SECRET_BYTES]),
            hello()?,
            limits(),
        )
        .await
    });
    let (server_stream, _client_stream) = UnixStream::pair()?;
    let server_task = tokio::spawn(async move {
        server(Arc::new(State::default()), limits())?.serve_private_stream(server_stream).await
    });
    tokio::task::yield_now().await;
    tokio::time::pause();
    tokio::time::advance(HANDSHAKE_DEADLINE).await;
    tokio::time::resume();
    let client_result = timeout(WAIT, client_task).await??;
    let Err(Error::RemoteTransport { reason: client_reason }) = client_result else {
        panic!("idle client handshake must be a transport error")
    };
    assert_eq!(client_reason, "HTTP handshake timed out");
    let server_result = timeout(WAIT, server_task).await??;
    let Err(Error::RemoteTransport { reason: server_reason }) = server_result else {
        panic!("idle server handshake must be a transport error")
    };
    assert_eq!(server_reason, "HTTP handshake timed out");
    Ok(())
}

#[tokio::test]
async fn client_close_during_welcome_write_is_typed() -> TestResult {
    let state = Arc::new(State::default());
    let server = server(Arc::clone(&state), limits())?;
    let (stream, task) = pair(server).await?;
    let stream = stream.into_std()?;
    let close = stream.try_clone()?;
    *state.close_on_open.lock().expect("close fixture lock") = Some(close);
    let stream = UnixStream::from_std(stream)?;
    let mut request = SOCKET_URL.into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", AUTH_SECRET_HEX_BYTE.repeat(AUTH_SECRET_BYTES)).parse()?,
    );
    let (mut socket, _) = tokio_tungstenite::client_async(request, stream).await?;
    socket.send(Message::Text(String::from_utf8(encode_hello(&hello()?)?)?.into())).await?;
    let observed = timeout(WAIT, task).await??;
    assert!(state.close_on_open.lock().expect("close fixture lock").is_none());
    assert!(matches!(observed, Err(Error::RemotePeerClosed)));
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn server_closes_during_established_read_as_peer_closed() -> TestResult {
    let state = Arc::new(State::default());
    let (client, server_task) = connect(server(Arc::clone(&state), limits())?).await?;
    let client = Arc::new(client);
    let request = spawn_request(&client, Operation::Held { value: 1 }).await;
    count(&state.started, 1).await?;
    server_task.abort();
    let terminated = server_task.await.expect_err("server task must terminate");
    assert!(terminated.is_cancelled());
    let result = timeout(WAIT, request).await??;
    assert!(matches!(&result, Err(Error::RemotePeerClosed)), "{result:?}");
    let later =
        client.request(grant()?, Operation::Immediate { value: AFTER_TERMINAL_READ_VALUE }).await;
    assert!(matches!(later, Err(Error::RemotePeerClosed)));
    assert_eq!(
        client.loss_limit(),
        Some(shared_types::remote_connect::RemoteLossLimit::PeerClosed)
    );
    assert!(matches!(timeout(WAIT, client.shutdown()).await?, Err(Error::RemotePeerClosed)));
    Ok(())
}

#[tokio::test]
async fn multiplexed_reads_complete_out_of_order() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(Arc::clone(&state), limits())?).await?;
    let client = Arc::new(client);
    let held_client = Arc::clone(&client);
    let held =
        tokio::spawn(
            async move { held_client.request(grant()?, Operation::Held { value: 41 }).await },
        );
    count(&state.started, 1).await?;
    let fast =
        timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 42 })).await??;
    assert_eq!(value(fast)?, 42);
    assert!(!held.is_finished());
    state.release.notify_waiters();
    assert_eq!(value(timeout(WAIT, held).await???)?, 41);
    assert_eq!(state.finished.load(Ordering::SeqCst), 2);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn disconnected_cancelled_read_releases_server_capacity() -> TestResult {
    let state = Arc::new(State::default());
    let mut constrained = limits();
    constrained.pending = 1;
    let server = server(Arc::clone(&state), constrained)?;
    let (client, task) = connect(Arc::clone(&server)).await?;
    let client = Arc::new(client);
    let held_client = Arc::clone(&client);
    let held =
        tokio::spawn(
            async move { held_client.request(grant()?, Operation::Held { value: 1 }).await },
        );
    count(&state.started, 1).await?;
    held.abort();
    let Err(join) = held.await else { panic!("aborted request must fail") };
    assert!(join.is_cancelled(), "{join:?}");
    count(&state.cancelled, 1).await?;
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    client.close().await?;
    timeout(WAIT, task).await???;
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    let (next, next_task) = connect(Arc::clone(&server)).await?;
    let admitted =
        timeout(WAIT, next.request(grant()?, Operation::Immediate { value: 3 })).await??;
    assert_eq!(value(admitted)?, 3);
    assert!(!next_task.is_finished());
    count(&state.finished, 1).await?;
    assert_eq!(state.started.load(Ordering::SeqCst), 2);
    next.close().await?;
    timeout(WAIT, next_task).await???;
    Ok(())
}

#[tokio::test]
async fn stuck_cancelled_read_is_aborted_and_releases_server_capacity() -> TestResult {
    let state = Arc::new(State::default());
    let mut constrained = limits();
    constrained.pending = 1;
    let (client, task) = connect(server(Arc::clone(&state), constrained)?).await?;
    let client = Arc::new(client);
    let stuck_client = Arc::clone(&client);
    let stuck =
        tokio::spawn(
            async move { stuck_client.request(grant()?, Operation::Stuck { value: 1 }).await },
        );
    count(&state.started, 1).await?;
    stuck.abort();
    let Err(join) = stuck.await else { panic!("aborted request must fail") };
    assert!(join.is_cancelled(), "{join:?}");
    count(&state.cancelled, 1).await?;
    tokio::time::sleep(REAP_GRACE_EXCEEDED).await;
    let replacement =
        timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 2 })).await??;
    assert_eq!(value(replacement)?, 2);
    assert_eq!(state.started.load(Ordering::SeqCst), 2);
    assert_eq!(state.finished.load(Ordering::SeqCst), 1);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn session_close_reaps_stuck_read_burst_within_one_grace_period() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.pending = STUCK_READ_BURST;
    bounded.buffered_bytes = reservation(&bounded) * STUCK_READ_BURST;
    let (mut socket, welcome, task) = raw(server(Arc::clone(&state), bounded)?).await?;
    for index in 0..STUCK_READ_BURST {
        let mut entry = request(&welcome)?;
        entry.id = RequestId::new(index as u64 + 1)?;
        entry.params = Operation::Stuck { value: index as u32 };
        socket.send(Message::Text(serde_json::to_string(&entry)?.into())).await?;
    }
    count(&state.started, STUCK_READ_BURST).await?;
    socket.close(None).await?;
    timeout(SESSION_CLOSE_LIMIT, task).await???;
    assert_eq!(state.started.load(Ordering::SeqCst), STUCK_READ_BURST);
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn cancelled_mutation_retains_server_capacity_past_read_reap_grace() -> TestResult {
    let state = Arc::new(State::default());
    let mut constrained = limits();
    constrained.pending = 1;
    let (client, task) = connect(server(Arc::clone(&state), constrained)?).await?;
    let client = Arc::new(client);
    let mutation_client = Arc::clone(&client);
    let mutation = tokio::spawn(async move {
        mutation_client.request(grant()?, Operation::HeldMutation { value: 1 }).await
    });
    count(&state.started, 1).await?;
    mutation.abort();
    let Err(join) = mutation.await else { panic!("aborted request must fail") };
    assert!(join.is_cancelled(), "{join:?}");
    count(&state.cancelled, 1).await?;
    tokio::time::sleep(REAP_GRACE_EXCEEDED).await;
    let refused =
        timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 2 })).await??;
    let RpcResponse::Failure(refused) = refused else {
        panic!("admitted mutation must retain server capacity");
    };
    assert_eq!(refused.error.code, RpcFailureCode::ExecutionFailed);
    let typed = refused.error.typed.ok_or("capacity refusal must be typed")?;
    assert_eq!(typed.code()?, "remote_request_capacity_busy");
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    state.release.notify_waiters();
    count(&state.finished, 1).await?;
    let replacement =
        timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 2 })).await??;
    assert_eq!(value(replacement)?, 2);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn disconnect_and_server_task_abort_cancel_reads_and_close_sessions() -> TestResult {
    for abort in [false, true] {
        let state = Arc::new(State::default());
        let (client, task) = connect(server(Arc::clone(&state), limits())?).await?;
        let client = Arc::new(client);
        let held_client = Arc::clone(&client);
        let held = tokio::spawn(async move {
            held_client.request(grant()?, Operation::Held { value: 1 }).await
        });
        count(&state.started, 1).await?;
        if abort {
            task.abort();
            let Err(join) = task.await else { panic!("aborted server task must fail") };
            assert!(join.is_cancelled(), "{join:?}");
            assert_eq!(state.finished.load(Ordering::SeqCst), 0);
        } else {
            client.close().await?;
            assert_eq!(state.finished.load(Ordering::SeqCst), 0);
            count(&state.cancelled, 1).await?;
            state.release.notify_waiters();
            count(&state.finished, 1).await?;
            timeout(WAIT, task).await???;
        }
        count(&state.sessions, 0).await?;
        let held_result = timeout(WAIT, held).await??;
        let Err(error) = held_result else { panic!("held request must fail after disconnect") };
        assert!(matches!(&error, Error::RemotePeerClosed), "{error:?}");
    }
    Ok(())
}

#[tokio::test]
async fn peer_close_keeps_later_requests_typed() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(Arc::clone(&state), limits())?).await?;
    let client = Arc::new(client);
    let waiting = Arc::clone(&client);
    let pending =
        tokio::spawn(async move { waiting.request(grant()?, Operation::Held { value: 1 }).await });
    count(&state.started, 1).await?;
    task.abort();
    let Err(join) = task.await else { panic!("server task must abort") };
    assert!(join.is_cancelled());
    let first = timeout(WAIT, pending).await??;
    assert!(matches!(first, Err(Error::RemotePeerClosed)));
    assert_eq!(client.loss_limit(), Some(RemoteLossLimit::PeerClosed));
    let later = timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 2 })).await?;
    assert!(matches!(later, Err(Error::RemotePeerClosed)));
    Ok(())
}

#[tokio::test]
async fn abrupt_disconnect_drains_shutdown_and_removes_socket() -> TestResult {
    let directory = tempfile::tempdir()?;
    let socket_path = directory.path().join("remote.sock");
    let listener = UnixListener::bind(&socket_path)?;
    let state = Arc::new(State::default());
    let server = server(Arc::clone(&state), limits())?;
    let (shutdown, requested) = oneshot::channel();
    let cleanup_path = socket_path.clone();
    let daemon = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let session = server.serve_private_stream(stream).await;
        requested.await.map_err(std::io::Error::other)?;
        session.map_err(|error| std::io::Error::other(error.to_string()))?;
        std::fs::remove_file(cleanup_path)
    });
    let stream = UnixStream::connect(&socket_path).await?;
    let mut request = SOCKET_URL.into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", AUTH_SECRET_HEX_BYTE.repeat(AUTH_SECRET_BYTES)).parse()?,
    );
    let (mut socket, _) = tokio_tungstenite::client_async(request, stream).await?;
    socket.send(Message::Text(String::from_utf8(encode_hello(&hello()?)?)?.into())).await?;
    timeout(WAIT, socket.next()).await?.ok_or("missing welcome")??;
    timeout(WAIT, socket.next()).await?.ok_or("missing catalog")??;
    assert_eq!(state.sessions.load(Ordering::SeqCst), 1);
    drop(socket);
    count(&state.sessions, 0).await?;
    assert!(shutdown.send(()).is_ok());
    let exit = timeout(WAIT, daemon).await??;
    assert!(exit.is_ok() && !socket_path.exists(), "exit={exit:?}, socket={socket_path:?}");
    Ok(())
}

async fn raw(
    server: Arc<RemoteServer<Handler>>,
) -> std::result::Result<
    (
        tokio_tungstenite::WebSocketStream<UnixStream>,
        ServerWelcome,
        tokio::task::JoinHandle<Result<()>>,
    ),
    Box<dyn std::error::Error>,
> {
    let (stream, task) = pair(server).await?;
    let mut request = SOCKET_URL.into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", AUTH_SECRET_HEX_BYTE.repeat(AUTH_SECRET_BYTES)).parse()?,
    );
    let (mut socket, _) = tokio_tungstenite::client_async(request, stream).await?;
    let hello = hello()?;
    socket.send(Message::Text(String::from_utf8(encode_hello(&hello)?)?.into())).await?;
    let frame = timeout(WAIT, socket.next()).await?.ok_or("missing welcome")??;
    let welcome = decode_welcome(frame.into_text()?.as_bytes(), &hello)?;
    let catalog_frame = timeout(WAIT, socket.next()).await?.ok_or("missing catalog")??;
    let catalog: shared_types::remote_catalog::RepositoryGrants =
        serde_json::from_str(&catalog_frame.into_text()?)?;
    catalog.validate()?;
    assert_eq!(catalog.session_id, welcome.session_id);
    Ok((socket, welcome, task))
}

async fn stalled_peer(
    client_limits: TransportLimits,
) -> std::result::Result<
    (RemoteClient<Operation, u32>, tokio::task::JoinHandle<()>, oneshot::Receiver<()>),
    Box<dyn std::error::Error>,
> {
    let (client_stream, server_stream) = UnixStream::pair()?;
    let (request_seen, request_received) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let mut socket = tokio_tungstenite::accept_async(server_stream).await.expect("upgrade");
        let hello_frame = socket.next().await.expect("hello frame").expect("hello socket");
        let hello =
            decode_hello(hello_frame.into_text().expect("hello text").as_bytes()).expect("hello");
        let session_id =
            RemoteSessionId::try_from("stalled-session-one".to_owned()).expect("session id");
        let incarnation =
            RemoteIncarnationId::try_from("stalled-incarnation".to_owned()).expect("incarnation");
        let welcome = ServerWelcome {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: hello.client_nonce.clone(),
            session_id: session_id.clone(),
            incarnation: incarnation.clone(),
            daemon_version: ProtocolText::try_from("fixture".to_owned()).expect("version"),
            request_bytes: limits().request_bytes,
            response_bytes: limits().response_bytes,
        };
        socket
            .send(Message::Text(
                String::from_utf8(encode_welcome(&welcome, &hello).expect("welcome"))
                    .expect("welcome text")
                    .into(),
            ))
            .await
            .expect("send welcome");
        let catalog = RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id,
            incarnation,
            host_grant_id: host_grant().expect("host grant"),
            repositories: vec![GrantedRepository {
                grant_id: grant().expect("repository grant"),
                label: ProtocolText::try_from("fixture".to_owned()).expect("label"),
                repository_path: "/repo".to_owned(),
            }],
        };
        socket
            .send(Message::Text(serde_json::to_string(&catalog).expect("catalog").into()))
            .await
            .expect("send catalog");
        let frame = socket.next().await.expect("request frame").expect("request socket");
        assert!(frame.is_text());
        assert!(request_seen.send(()).is_ok());
        let held_socket = socket;
        std::future::pending::<()>().await;
        drop(held_socket);
    });
    let client = RemoteClient::connect_private_stream(
        client_stream,
        &AuthSecret::from_bytes([7; AUTH_SECRET_BYTES]),
        hello()?,
        client_limits,
    )
    .await?;
    Ok((client, server_task, request_received))
}
fn request(welcome: &ServerWelcome) -> Result<RpcRequest<Operation>> {
    Ok(RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        id: RequestId::new(1)?,
        grant_id: grant()?,
        method: RpcMethod::RepositoryRead,
        params: Operation::Immediate { value: 1 },
    })
}

#[tokio::test]
async fn malformed_session_grant_and_oversize_frames_have_no_handler_effects() -> TestResult {
    for case in ["session", "grant", "oversize", "binary"] {
        let state = Arc::new(State::default());
        let (mut socket, welcome, task) = raw(server(Arc::clone(&state), limits())?).await?;
        let mut request = request(&welcome)?;
        match case {
            "session" => {
                request.session_id = RemoteSessionId::try_from("different-session".to_owned())?
            }
            "grant" => request.grant_id = RemoteGrantId::try_from("different-grant-id".to_owned())?,
            _ => {}
        }
        let frame = match case {
            "oversize" => Message::Text("x".repeat(1025).into()),
            "binary" => Message::Binary(vec![1, b'x'].into()),
            _ => Message::Text(serde_json::to_string(&request)?.into()),
        };
        socket.send(frame).await?;
        if case == "grant" {
            let frame = timeout(WAIT, socket.next()).await?.ok_or("missing refusal")??;
            let response: RpcResponse<u32> = serde_json::from_str(&frame.into_text()?)?;
            assert!(matches!(
                response,
                RpcResponse::Failure(failure)
                    if failure.error.code == RpcFailureCode::Unauthorized
            ));
            socket.send(Message::Close(None)).await?;
            timeout(WAIT, task).await???;
            assert_eq!(state.started.load(Ordering::SeqCst), 0, "{case}");
            continue;
        }
        let refusal = timeout(WAIT, task).await??;
        let Err(error) = refusal else { panic!("{case} must be refused before handler effects") };
        match case {
            "session" => {
                let Error::RemoteProtocol { reason } = error else {
                    panic!("expected RemoteProtocol, got {error:?}")
                };
                assert_eq!(reason, RemoteProtocolRefusal::SessionMismatch);
            }
            _ => {
                let Error::RemoteTransport { reason } = error else {
                    panic!("expected RemoteTransport, got {error:?}")
                };
                let expected = if case == "binary" {
                    "request chunk has no start"
                } else {
                    "request frame exceeds limit"
                };
                assert_eq!(reason, expected);
            }
        }
        assert_eq!(state.started.load(Ordering::SeqCst), 0, "{case}");
    }
    Ok(())
}

#[tokio::test]
async fn chunked_mutation_accepts_four_mibibytes_and_rejects_the_next_byte_unsent() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.request_bytes = MAX_REQUEST_BYTES;
    bounded.buffered_bytes = MAX_CHUNKED_REQUEST_WIRE_BYTES * 2 + bounded.response_bytes;
    let (client, task) =
        connect_with(server(Arc::clone(&state), bounded.clone())?, bounded).await?;
    let padding = MAX_CHUNKED_REQUEST_BYTES;
    let response = timeout(
        WAIT,
        client.request(grant()?, Operation::PaddedMutation { padding: "x".repeat(padding) }),
    )
    .await??;
    assert_eq!(value(response)?, u32::try_from(padding)?);
    let refused = client
        .request(grant()?, Operation::PaddedMutation { padding: "x".repeat(padding + 1) })
        .await;
    assert!(matches!(
        refused,
        Err(Error::RemoteProtocol { reason: RemoteProtocolRefusal::FrameTooLarge })
    ));
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn oversized_or_interrupted_request_chunks_never_execute() -> TestResult {
    for interrupted in [false, true] {
        let state = Arc::new(State::default());
        let mut bounded = limits();
        bounded.request_bytes = MAX_REQUEST_BYTES;
        bounded.buffered_bytes = MAX_CHUNKED_REQUEST_WIRE_BYTES * 2 + bounded.response_bytes;
        let request_bytes = bounded.request_bytes;
        let (mut socket, welcome, task) = raw(server(Arc::clone(&state), bounded)?).await?;
        if interrupted {
            socket.send(Message::Binary(vec![0, b'{'].into())).await?;
            socket.send(Message::Text(serde_json::to_string(&request(&welcome)?)?.into())).await?;
        } else {
            let mut chunk = vec![b'x'; request_bytes];
            chunk[0] = 0;
            let chunk_payload_bytes = request_bytes - 1;
            for _ in 0..MAX_CHUNKED_REQUEST_WIRE_BYTES / chunk_payload_bytes {
                socket.send(Message::Binary(chunk.clone().into())).await?;
            }
            let remainder = MAX_CHUNKED_REQUEST_WIRE_BYTES % chunk_payload_bytes;
            let mut final_chunk = vec![b'x'; remainder + 2];
            final_chunk[0] = 1;
            socket.send(Message::Binary(final_chunk.into())).await?;
        }
        let result = timeout(WAIT, task).await??;
        let Err(Error::RemoteTransport { reason }) = result else {
            panic!("invalid request chunks must close the session: {result:?}");
        };
        let expected =
            if interrupted { "request chunks interrupted" } else { "request chunk exceeds limit" };
        assert_eq!(reason, expected);
        assert_eq!(state.started.load(Ordering::SeqCst), 0);
    }
    Ok(())
}

#[tokio::test]
async fn unfinished_request_chunks_time_out_without_execution() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.request_timeout = Duration::from_millis(100);
    let (mut socket, _, task) = raw(server(Arc::clone(&state), bounded)?).await?;
    socket.send(Message::Binary(vec![0, b'{'].into())).await?;
    let result = timeout(WAIT, task).await??;
    let Err(Error::RemoteTransport { reason }) = result else {
        panic!("unfinished request chunks must time out: {result:?}");
    };
    assert_eq!(reason, "request chunks timed out");
    assert_eq!(state.started.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn partial_request_chunks_hold_shared_bytes_until_disconnect() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = reservation(&bounded);
    let server = server(Arc::clone(&state), bounded.clone())?;
    let (mut socket, _, chunk_task) = raw(Arc::clone(&server)).await?;
    let mut chunk = vec![b'x'; bounded.request_bytes];
    chunk[0] = REQUEST_CHUNK_CONTINUATION;
    for _ in 0..PARTIAL_CHUNKS_FOR_BUDGET {
        socket.send(Message::Binary(chunk.clone().into())).await?;
    }
    socket.send(Message::Ping(Vec::new().into())).await?;
    let acknowledged =
        timeout(WAIT, socket.next()).await?.ok_or("missing chunk acknowledgement")??;
    assert!(acknowledged.is_pong());
    let (bystander, bystander_task) = connect(server).await?;
    let refused =
        timeout(WAIT, bystander.request(grant()?, Operation::Immediate { value: 1 })).await??;
    assert!(matches!(
        refused,
        RpcResponse::Failure(failure) if failure.error.code == RpcFailureCode::ExecutionFailed
    ));
    assert_eq!(state.started.load(Ordering::SeqCst), 0);
    socket.send(Message::Close(None)).await?;
    timeout(WAIT, chunk_task).await???;
    let response =
        timeout(WAIT, bystander.request(grant()?, Operation::Immediate { value: 2 })).await??;
    assert_eq!(value(response)?, 2);
    bystander.close().await?;
    timeout(WAIT, bystander_task).await???;
    Ok(())
}

#[tokio::test]
async fn replayed_read_and_mutation_are_rejected_before_second_execution() -> TestResult {
    for mutation in [false, true] {
        let state = Arc::new(State::default());
        let (mut socket, welcome, task) = raw(server(Arc::clone(&state), limits())?).await?;
        let mut entry = request(&welcome)?;
        if mutation {
            entry.params = Operation::Mutation { value: 1 };
            entry.method = RpcMethod::RepositoryMutation;
        }
        let frame = Message::Text(serde_json::to_string(&entry)?.into());
        socket.send(frame.clone()).await?;
        let response = timeout(WAIT, socket.next()).await?.ok_or("missing response")??;
        assert!(response.is_text());
        socket.send(frame).await?;
        let replayed = timeout(WAIT, task).await??;
        let Err(error) = replayed else { panic!("a replayed request must be refused") };
        let Error::RemoteProtocol { reason } = error else {
            panic!("expected RemoteProtocol, got {error:?}")
        };
        assert_eq!(reason, RemoteProtocolRefusal::ReplayedRequest);
        assert_eq!(state.started.load(Ordering::SeqCst), 1);
    }
    Ok(())
}

#[tokio::test]
async fn heartbeat_remains_responsive_while_a_read_is_running() -> TestResult {
    let state = Arc::new(State::default());
    let (mut socket, welcome, task) =
        timeout(WAIT, raw(server(Arc::clone(&state), limits())?)).await??;
    let mut request = request(&welcome)?;
    request.params = Operation::Held { value: 9 };
    timeout(WAIT, socket.send(Message::Text(serde_json::to_string(&request)?.into()))).await??;
    count(&state.started, 1).await?;
    tokio::time::pause();
    for _ in 0..2 {
        tokio::time::advance(Duration::from_secs(5)).await;
        let frame = timeout(WAIT, socket.next()).await?.ok_or("missing heartbeat")??;
        assert!(frame.is_ping());
        timeout(WAIT, socket.flush()).await??;
        tokio::task::yield_now().await;
    }
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    tokio::time::resume();
    timeout(WAIT, socket.send(Message::Pong(vec![0].into()))).await??;
    count(&state.cancelled, 1).await?;
    state.release.notify_waiters();
    count(&state.finished, 1).await?;
    let unexpected_pong = timeout(WAIT, task).await??;
    let Err(error) = unexpected_pong else { panic!("an unexpected pong must be refused") };
    let Error::RemoteTransport { reason } = error else {
        panic!("expected RemoteTransport, got {error:?}")
    };
    assert_eq!(reason, "unexpected heartbeat response");
    Ok(())
}

#[tokio::test]
async fn missing_pong_disconnects_at_the_heartbeat_deadline() -> TestResult {
    let state = Arc::new(State::default());
    let (_socket, _, task) = raw(server(Arc::clone(&state), limits())?).await?;
    tokio::time::pause();
    tokio::time::advance(CLIENT_HEARTBEAT_INTERVAL).await;
    tokio::task::yield_now().await;
    tokio::time::advance(CLIENT_HEARTBEAT_EXPIRY).await;
    let missed_pong = timeout(WAIT, task).await??;
    assert!(matches!(missed_pong, Err(Error::RemotePeerClosed)));
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn stalled_peer_heartbeat_marks_granted_reads_as_session_loss() -> TestResult {
    let (client, peer, request_received) = stalled_peer(limits()).await?;
    let client = Arc::new(client);
    let held = spawn_request(&client, Operation::Held { value: 1 }).await;
    request_received.await?;
    tokio::time::advance(CLIENT_HEARTBEAT_INTERVAL).await;
    tokio::task::yield_now().await;
    tokio::time::advance(CLIENT_HEARTBEAT_EXPIRY).await;
    assert!(matches!(timeout(WAIT, held).await??, Err(Error::RemotePeerClosed)));
    assert_eq!(client.loss_limit(), Some(RemoteLossLimit::PongTimeout));
    let later = client.request(grant()?, Operation::Immediate { value: 2 }).await;
    assert!(matches!(later, Err(Error::RemotePeerClosed)));
    peer.abort();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn unacknowledged_read_cancellation_marks_later_reads_as_session_loss() -> TestResult {
    let mut bounded = limits();
    bounded.request_timeout = READ_REQUEST_DEADLINE;
    let (client, peer, request_received) = stalled_peer(bounded).await?;
    let client = Arc::new(client);
    let held = spawn_request(&client, Operation::Held { value: 1 }).await;
    request_received.await?;
    tokio::time::advance(READ_REQUEST_DEADLINE).await;
    let timed_out = timeout(WAIT, held).await??;
    assert!(matches!(timed_out, Err(Error::RemoteTransport { reason: "remote read timed out" })));
    tokio::time::advance(CANCELLATION_EXPIRY).await;
    let later = client.request(grant()?, Operation::Immediate { value: 2 }).await;
    assert!(matches!(later, Err(Error::RemotePeerClosed)));
    assert_eq!(client.loss_limit(), Some(RemoteLossLimit::PeerClosed));
    peer.abort();
    Ok(())
}

#[tokio::test]
async fn client_missed_pong_ends_in_flight_and_later_granted_reads_as_peer_closed() -> TestResult {
    let (client_stream, server_stream) = UnixStream::pair()?;
    let (received, ready) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let (mut socket, _) = scripted_handshake(server_stream).await?;
        let frame = socket.next().await.ok_or("missing granted read")??;
        assert!(frame.is_text());
        received.send(()).map_err(|_| "read signal receiver closed")?;
        std::future::pending::<()>().await;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    let client = Arc::new(
        RemoteClient::<Operation, u32>::connect_private_stream(
            client_stream,
            &AuthSecret::from_bytes([7; AUTH_SECRET_BYTES]),
            hello()?,
            limits(),
        )
        .await?,
    );
    let in_flight = spawn_request(&client, Operation::Held { value: 1 }).await;
    timeout(WAIT, ready).await??;
    tokio::time::pause();
    tokio::time::advance(HEARTBEAT_INTERVAL).await;
    tokio::task::yield_now().await;
    tokio::time::advance(PONG_DEADLINE).await;
    tokio::time::advance(DRIVER_TICK).await;
    tokio::time::resume();
    let first = timeout(WAIT, in_flight).await??;
    assert!(matches!(first, Err(Error::RemotePeerClosed)));
    assert_eq!(client.loss_limit(), Some(RemoteLossLimit::PongTimeout));
    let later = timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 2 })).await?;
    assert!(matches!(later, Err(Error::RemotePeerClosed)));
    assert!(matches!(timeout(WAIT, client.shutdown()).await?, Err(Error::RemotePeerClosed)));
    server_task.abort();
    let _joined = server_task.await;
    Ok(())
}

#[tokio::test]
async fn unacknowledged_read_cancellation_ends_the_client_session() -> TestResult {
    let (client_stream, server_stream) = UnixStream::pair()?;
    let (received, ready) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let (mut socket, _) = scripted_handshake(server_stream).await?;
        let frame = socket.next().await.ok_or("missing granted read")??;
        assert!(frame.is_text());
        received.send(()).map_err(|_| "read signal receiver closed")?;
        std::future::pending::<()>().await;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    let mut bounded = limits();
    bounded.request_timeout = SHORT_READ_DEADLINE;
    let client = Arc::new(
        RemoteClient::<Operation, u32>::connect_private_stream(
            client_stream,
            &AuthSecret::from_bytes([7; AUTH_SECRET_BYTES]),
            hello()?,
            bounded,
        )
        .await?,
    );
    let timed_read = spawn_request(&client, Operation::Held { value: 1 }).await;
    timeout(WAIT, ready).await??;
    tokio::time::pause();
    tokio::time::advance(SHORT_READ_DEADLINE + DRIVER_TICK).await;
    tokio::task::yield_now().await;
    tokio::time::advance(HANDSHAKE_DEADLINE + DRIVER_TICK).await;
    tokio::time::resume();
    let first = timeout(WAIT, timed_read).await??;
    assert!(matches!(first, Err(Error::RemoteTransport { reason: "remote read timed out" })));
    let later = timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 2 })).await?;
    assert!(matches!(later, Err(Error::RemotePeerClosed)));
    assert_eq!(client.loss_limit(), Some(RemoteLossLimit::PeerClosed));
    assert!(matches!(timeout(WAIT, client.shutdown()).await?, Err(Error::RemotePeerClosed)));
    server_task.abort();
    let _joined = server_task.await;
    Ok(())
}

#[tokio::test]
async fn oversized_server_frames_keep_limit_failures_as_transport_errors() -> TestResult {
    for limit in [RemoteLossLimit::InvalidationSize, RemoteLossLimit::FrameSize] {
        let (client_stream, server_stream) = UnixStream::pair()?;
        let server_task = tokio::spawn(async move {
            let (mut socket, welcome) = scripted_handshake(server_stream).await?;
            let mut frame = match limit {
                RemoteLossLimit::InvalidationSize => {
                    let event = notification(&welcome, 1)?;
                    serde_json::to_string(&event)?
                }
                RemoteLossLimit::FrameSize => {
                    let request = socket.next().await.ok_or("missing read request")??;
                    let request: RpcRequest<Operation> =
                        serde_json::from_str(&request.into_text()?)?;
                    serde_json::to_string(&RpcResponse::Success(RpcSuccess {
                        jsonrpc: request.jsonrpc,
                        protocol_version: request.protocol_version,
                        session_id: request.session_id,
                        incarnation: request.incarnation,
                        id: request.id,
                        grant_id: request.grant_id,
                        result: 1u32,
                    }))?
                }
                _ => return Err("unexpected fixture limit".into()),
            };
            let padding = match limit {
                RemoteLossLimit::InvalidationSize => MAX_INVALIDATION_BYTES,
                RemoteLossLimit::FrameSize => limits().response_bytes,
                _ => return Err("unexpected fixture limit".into()),
            };
            frame.push_str(&" ".repeat(padding));
            socket.send(Message::Text(frame.into())).await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });
        let client = Arc::new(
            RemoteClient::<Operation, u32>::connect_private_stream(
                client_stream,
                &AuthSecret::from_bytes([7; AUTH_SECRET_BYTES]),
                hello()?,
                limits(),
            )
            .await?,
        );
        let pending = if limit == RemoteLossLimit::FrameSize {
            Some(spawn_request(&client, Operation::Immediate { value: 1 }).await)
        } else {
            None
        };
        timeout(WAIT, client.clone_progress_disconnected()).await?;
        timeout(WAIT, server_task).await??.map_err(|error| error.to_string())?;
        assert_eq!(client.loss_limit(), Some(limit));
        if let Some(pending) = pending {
            let read = timeout(WAIT, pending).await??;
            assert!(matches!(read, Err(Error::RemoteTransport { .. })));
        }
        let later =
            timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 2 })).await?;
        assert!(matches!(later, Err(Error::RemoteTransport { .. })));
        assert!(matches!(
            timeout(WAIT, client.shutdown()).await?,
            Err(Error::RemoteTransport { .. })
        ));
    }
    Ok(())
}

#[tokio::test]
async fn aggregate_byte_budget_refuses_a_bystander_request_without_closing_sessions() -> TestResult
{
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = bounded.response_bytes + bounded.request_bytes * 2;
    let server = server(Arc::clone(&state), bounded)?;
    let (client, task) = connect(Arc::clone(&server)).await?;
    let client = Arc::new(client);
    let held_client = Arc::clone(&client);
    let held =
        tokio::spawn(
            async move { held_client.request(grant()?, Operation::Held { value: 1 }).await },
        );
    count(&state.started, 1).await?;
    let (bystander, bystander_task) = connect(server).await?;
    let refused =
        timeout(WAIT, bystander.request(grant()?, Operation::Immediate { value: 2 })).await??;
    assert!(
        matches!(refused, RpcResponse::Failure(failure) if failure.error.code == RpcFailureCode::ExecutionFailed)
    );
    let refused_mutation =
        timeout(WAIT, bystander.request(grant()?, Operation::Mutation { value: 4 })).await??;
    assert!(
        matches!(refused_mutation, RpcResponse::Failure(failure) if failure.error.code == RpcFailureCode::ExecutionFailed)
    );
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    assert_eq!(state.cancelled.load(Ordering::SeqCst), 0);
    assert_eq!(state.sessions.load(Ordering::SeqCst), 2);
    assert!(!task.is_finished());
    assert!(!bystander_task.is_finished());
    state.release.notify_waiters();
    assert_eq!(value(timeout(WAIT, held).await???)?, 1);
    let later =
        timeout(WAIT, bystander.request(grant()?, Operation::Immediate { value: 3 })).await??;
    assert_eq!(value(later)?, 3);
    assert_eq!(state.started.load(Ordering::SeqCst), 2);
    client.close().await?;
    bystander.close().await?;
    timeout(WAIT, task).await???;
    timeout(WAIT, bystander_task).await???;
    Ok(())
}

async fn held_burst_queues_beyond_active_bytes_and_completes(
    active: usize,
    burst: usize,
) -> TestResult {
    assert!(active < burst, "the burst must exceed the active byte capacity");
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = reservation(&bounded) * active;
    bounded.pending = burst;
    let (client, task) = connect_with(server(Arc::clone(&state), limits())?, bounded).await?;
    let client = Arc::new(client);
    let mut requests = Vec::with_capacity(burst);
    for value in 0..burst {
        requests.push(spawn_request(&client, Operation::Held { value: value as u32 }).await);
    }
    count(&state.started, active).await?;
    assert!(requests.len() > active, "the burst must contain queued requests");
    assert!(requests.iter().all(|request| !request.is_finished()));
    let mut admitted = active;
    while admitted < burst {
        state.release.notify_waiters();
        count(&state.finished, admitted).await?;
        let next = burst.min(admitted + active);
        count(&state.started, next).await?;
        admitted = next;
    }
    state.release.notify_waiters();
    count(&state.finished, burst).await?;
    let mut values = Vec::with_capacity(burst);
    for request in requests {
        values.push(value(timeout(WAIT, request).await???)?);
    }
    values.sort_unstable();
    assert_eq!(values, (0..burst as u32).collect::<Vec<_>>());
    assert_eq!(state.started.load(Ordering::SeqCst), burst);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn burst_beyond_active_byte_capacity_within_pending_completes_without_refusal() -> TestResult
{
    held_burst_queues_beyond_active_bytes_and_completes(2, 4).await
}

#[tokio::test]
async fn minimum_valid_byte_budget_admits_one_request_and_queues_the_next() -> TestResult {
    held_burst_queues_beyond_active_bytes_and_completes(1, 2).await
}

#[tokio::test]
async fn concurrent_large_requests_acquire_full_byte_reservations_without_deadlock() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    let initial = reservation(&bounded);
    bounded.buffered_bytes = initial * (CONCURRENT_LARGE_REQUESTS + 1);
    bounded.pending = CONCURRENT_LARGE_REQUESTS + 1;
    let (client, task) =
        connect_with(server(Arc::clone(&state), limits())?, bounded.clone()).await?;
    let client = Arc::new(client);
    let padding = "x".repeat(bounded.request_bytes * LARGE_REQUEST_PADDING_FRAMES);
    let mut frame = request(client.welcome())?;
    frame.id = RequestId::new(u64::MAX)?;
    frame.method = RpcMethod::RepositoryMutation;
    frame.params = Operation::PaddedMutation { padding: padding.clone() };
    let binding = ProtocolBinding::from_welcome(&hello()?, client.welcome())?;
    let full =
        binding.transfer_request_len(&frame)? * REQUEST_BUFFER_COPIES + bounded.response_bytes;
    assert!(full > initial * CONCURRENT_LARGE_REQUESTS && full <= bounded.buffered_bytes);

    let held = spawn_request(&client, Operation::Held { value: 1 }).await;
    count(&state.started, 1).await?;
    let first =
        spawn_request(&client, Operation::PaddedMutation { padding: padding.clone() }).await;
    let second =
        spawn_request(&client, Operation::PaddedMutation { padding: padding.clone() }).await;
    state.release.notify_waiters();

    assert_eq!(value(timeout(WAIT, held).await???)?, 1);
    let expected = u32::try_from(padding.len())?;
    assert_eq!(value(timeout(WAIT, first).await???)?, expected);
    assert_eq!(value(timeout(WAIT, second).await???)?, expected);
    assert_eq!(state.started.load(Ordering::SeqCst), CONCURRENT_LARGE_REQUESTS + 1);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn queued_client_request_waits_for_bytes_before_encoding() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = reservation(&bounded);
    bounded.pending = 2;
    let (client, task) = connect_with(server(Arc::clone(&state), limits())?, bounded).await?;
    let client = Arc::new(client);
    let held = spawn_request(&client, Operation::Held { value: 1 }).await;
    count(&state.started, 1).await?;
    let encoded = Arc::new(AtomicUsize::new(0));
    let queued = spawn_request(
        &client,
        Operation::Counted { value: CountedValue { value: 2, encoded: Arc::clone(&encoded) } },
    )
    .await;
    tokio::task::yield_now().await;
    assert_eq!(encoded.load(Ordering::SeqCst), 0);
    state.release.notify_waiters();
    assert_eq!(value(timeout(WAIT, held).await???)?, 1);
    assert_eq!(value(timeout(WAIT, queued).await???)?, 2);
    assert!(encoded.load(Ordering::SeqCst) > 0);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn dropped_queued_request_sends_nothing_and_releases_its_admission_slot() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = reservation(&bounded);
    bounded.pending = 2;
    let (client, task) = connect_with(server(Arc::clone(&state), limits())?, bounded).await?;
    let client = Arc::new(client);
    let active = spawn_request(&client, Operation::Held { value: 1 }).await;
    count(&state.started, 1).await?;
    let queued = spawn_request(&client, Operation::Immediate { value: 2 }).await;
    let overflow =
        timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 3 })).await?;
    let Err(Error::RemoteTransport { reason }) = overflow else {
        panic!("a queued request holds an admission slot: {overflow:?}")
    };
    assert_eq!(reason, CAPACITY_EXHAUSTED);
    queued.abort();
    let Err(join) = queued.await else { panic!("aborted queued request must fail") };
    assert!(join.is_cancelled(), "{join:?}");
    let replacement = spawn_request(&client, Operation::Immediate { value: 4 }).await;
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    state.release.notify_waiters();
    assert_eq!(value(timeout(WAIT, active).await???)?, 1);
    assert_eq!(value(timeout(WAIT, replacement).await???)?, 4);
    assert_eq!(state.started.load(Ordering::SeqCst), 2, "the dropped request was never sent");
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn close_and_driver_failure_wake_queued_mutations_as_unsent() -> TestResult {
    for abort in [false, true] {
        let state = Arc::new(State::default());
        let mut bounded = limits();
        bounded.buffered_bytes = reservation(&bounded);
        let (client, task) = connect_with(server(Arc::clone(&state), limits())?, bounded).await?;
        let client = Arc::new(client);
        let attempted = spawn_request(&client, Operation::HeldMutation { value: 1 }).await;
        count(&state.started, 1).await?;
        let queued = spawn_request(&client, Operation::HeldMutation { value: 2 }).await;
        if abort {
            task.abort();
            let Err(join) = task.await else { panic!("aborted server task must fail") };
            assert!(join.is_cancelled(), "{join:?}");
        } else {
            client.close().await?;
            timeout(WAIT, task).await???;
        }
        let unsent = timeout(WAIT, queued).await??;
        let Err(error) = unsent else { panic!("an unsent mutation must not report unknown") };
        assert!(matches!(&error, Error::RemotePeerClosed), "abort={abort}: {error:?}");
        assert_unknown(timeout(WAIT, attempted).await???);
        count(&state.cancelled, 1).await?;
        assert_eq!(state.started.load(Ordering::SeqCst), 1, "abort={abort}");
        state.release.notify_waiters();
        count(&state.finished, 1).await?;
    }
    Ok(())
}

#[tokio::test]
async fn clean_close_fences_an_admitted_and_a_queued_read() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = reservation(&bounded);
    let (client, task) = connect_with(server(Arc::clone(&state), limits())?, bounded).await?;
    let client = Arc::new(client);
    let admitted = spawn_request(&client, Operation::Held { value: 1 }).await;
    count(&state.started, 1).await?;
    let queued =
        spawn_request(&client, Operation::Immediate { value: AFTER_TERMINAL_READ_VALUE }).await;
    client.close().await?;
    timeout(WAIT, task).await???;
    assert!(matches!(timeout(WAIT, admitted).await??, Err(Error::RemotePeerClosed)));
    assert!(matches!(timeout(WAIT, queued).await??, Err(Error::RemotePeerClosed)));
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    let later =
        client.request(grant()?, Operation::Immediate { value: AFTER_TERMINAL_READ_VALUE }).await;
    assert!(matches!(later, Err(Error::RemotePeerClosed)));
    count(&state.cancelled, 1).await?;
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn byte_admission_timeout_returns_an_unsent_error() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = reservation(&bounded);
    bounded.request_timeout = Duration::from_secs(2);
    let (client, task) = connect_with(server(Arc::clone(&state), limits())?, bounded).await?;
    let client = Arc::new(client);
    let active = spawn_request(&client, Operation::Held { value: 1 }).await;
    count(&state.started, 1).await?;
    let queued = spawn_request(&client, Operation::Mutation { value: 2 }).await;
    for _ in 0..3 {
        tokio::time::advance(Duration::from_secs(1)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
    let timed_out = timeout(WAIT, queued).await??;
    let Err(error) = timed_out else { panic!("an unadmitted mutation is not unknown") };
    let Error::RemoteTransport { reason } = error else {
        panic!("expected RemoteTransport, got {error:?}")
    };
    assert_eq!(reason, ADMISSION_TIMED_OUT);
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    let active_result = timeout(WAIT, active).await??;
    let Err(Error::RemoteTransport { reason }) = active_result else {
        panic!("the active read must time out: {active_result:?}");
    };
    assert_eq!(reason, "remote read timed out");
    count(&state.cancelled, 1).await?;
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn request_that_fits_only_with_a_narrow_id_is_rejected_unsent_without_leaking_admission()
-> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = reservation(&bounded);
    bounded.pending = 1;
    let request_bytes = bounded.request_bytes;
    let (client, task) = connect_with(server(Arc::clone(&state), limits())?, bounded).await?;
    let mut narrow = request(client.welcome())?;
    narrow.params = Operation::Padded { value: 5, padding: String::new() };
    let base = serde_json::to_vec(&narrow)?.len();
    let widest_id_growth = u64::MAX.to_string().len() - narrow.id.value().to_string().len();
    assert!(base + widest_id_growth < request_bytes);
    let boundary = request_bytes - base - 1;
    for padding in [boundary, request_bytes * 2] {
        let rejected = client
            .request(grant()?, Operation::Padded { value: 5, padding: "x".repeat(padding) })
            .await;
        let Err(error) = rejected else { panic!("padding {padding} must be refused") };
        let Error::RemoteProtocol { reason } = error else {
            panic!("expected RemoteProtocol, got {error:?}")
        };
        assert_eq!(reason, RemoteProtocolRefusal::FrameTooLarge, "padding {padding}");
    }
    assert_eq!(state.started.load(Ordering::SeqCst), 0);
    let fitting = boundary - widest_id_growth;
    let accepted = timeout(
        WAIT,
        client.request(grant()?, Operation::Padded { value: 6, padding: "x".repeat(fitting) }),
    )
    .await??;
    assert_eq!(value(accepted)?, 6);
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

struct EventHandler {
    reads: Handler,
    events: std::sync::Mutex<Option<providers_remote::InvalidationReceiver>>,
}
impl ReadHandler for EventHandler {
    type Operation = Operation;
    type Output = u32;
    fn session_opened(&self, welcome: &ServerWelcome) -> Result<()> {
        self.reads.session_opened(welcome)
    }
    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> Result<Option<shared_types::remote_catalog::RepositoryGrants>> {
        use shared_types::remote_catalog::*;
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: host_grant()?,
            repositories: [(GRANT, self.reads.0.granted_root())]
                .into_iter()
                .chain(
                    self.reads
                        .0
                        .late_root
                        .load(Ordering::SeqCst)
                        .then(|| (LATE_GRANT, LATE_REPOSITORY_ROOT.to_owned())),
                )
                .map(|(grant_id, repository_path)| {
                    Ok(GrantedRepository {
                        grant_id: RemoteGrantId::try_from(grant_id.to_owned())?,
                        label: ProtocolText::try_from("Fixture repository".to_owned())?,
                        repository_path,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
        }))
    }
    fn session_closed(&self, session: &RemoteSessionId) {
        self.reads.session_closed(session);
    }
    fn take_invalidations(
        &self,
        _: &ServerWelcome,
    ) -> Result<Option<providers_remote::InvalidationReceiver>> {
        Ok(self
            .events
            .lock()
            .map_err(|_| Error::RemoteTransport { reason: "fixture event lock" })?
            .take())
    }
    fn resolve_grant(&self, request: &RpcRequest<Operation>) -> Result<RemoteGrantId> {
        self.reads.resolve_grant(request)
    }
    fn matches_result(&self, operation: &Operation, result: &u32) -> bool {
        self.reads.matches_result(operation, result)
    }
    async fn execute(
        &self,
        request: RpcRequest<Operation>,
        cancellation: Cancellation,
    ) -> Result<u32> {
        self.reads.execute(request, cancellation).await
    }
}
fn notification(
    welcome: &ServerWelcome,
    sequence: u64,
) -> Result<shared_types::remote_events::RepositoryInvalidation> {
    use shared_types::remote_events::*;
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
        head_oid: Some("a".repeat(40)),
        updated_refs: vec!["refs/heads/main".to_owned()],
        dirty_worktrees: vec![grant()?],
        timestamp: RequestId::new(1)?,
    })
}

#[tokio::test]
async fn invalidations_and_reads_share_a_connection_without_blocking_each_other() -> TestResult {
    let (sink, events) = providers_remote::invalidation_channel();
    let server = Arc::new(RemoteServer::new(
        EventHandler {
            reads: Handler(Arc::new(State::default())),
            events: std::sync::Mutex::new(Some(events)),
        },
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        limits(),
    )?);
    let (stream, task) = pair(server).await?;
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        limits(),
    )
    .await?;
    assert_eq!(client.repository_grants().repositories.len(), 1);
    let mut received = client.take_invalidations().ok_or("missing event receiver")?;
    sink.publish(providers_remote::PendingInvalidation::new(
        notification(client.welcome(), 1)?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    let read = client.request(grant()?, Operation::Immediate { value: 18 }).await?;
    assert_eq!(value(read)?, 18);
    let event = timeout(WAIT, received.next()).await??;
    assert_eq!(event.sequence.value(), 1);
    assert_eq!(event.updated_refs, vec!["refs/heads/main"]);
    client.close().await?;
    timeout(WAIT, task).await???;
    let closed = timeout(WAIT, received.next()).await?;
    let Err(error) = closed else { panic!("a closed invalidation channel must be refused") };
    assert!(matches!(&error, Error::RemotePeerClosed), "{error:?}");
    Ok(())
}

#[tokio::test]
async fn slow_grant_validation_keeps_reads_responsive_and_overflow_requires_resync() -> TestResult {
    let (sink, events) = providers_remote::invalidation_channel();
    let server = Arc::new(RemoteServer::new(
        EventHandler {
            reads: Handler(Arc::new(State::default())),
            events: std::sync::Mutex::new(Some(events)),
        },
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        limits(),
    )?);
    let (stream, task) = pair(server).await?;
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        limits(),
    )
    .await?;
    let mut received = client.take_invalidations().ok_or("missing event receiver")?;
    let started = Arc::new(AtomicUsize::new(0));
    let validation = Arc::clone(&started);
    sink.publish(providers_remote::PendingInvalidation::new(
        notification(client.welcome(), 1)?,
        async move {
            validation.store(1, Ordering::SeqCst);
            std::future::pending().await
        },
        || Ok(()),
    )?)?;
    count(&started, 1).await?;
    assert_eq!(
        value(timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 19 })).await??)?,
        19
    );
    for sequence in 2..=18 {
        sink.publish(providers_remote::PendingInvalidation::new(
            notification(client.welcome(), sequence)?,
            async { Ok(()) },
            || Ok(()),
        )?)?;
    }
    let resync = timeout(WAIT, received.next()).await??;
    assert_eq!(resync.kind, InvalidationKind::ResyncRequired);
    assert_eq!(resync.sequence.value(), 19);
    assert_eq!(
        value(timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 20 })).await??)?,
        20
    );
    sink.publish(providers_remote::PendingInvalidation::new(
        notification(client.welcome(), 19)?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    let changed = timeout(WAIT, received.next()).await??;
    assert_eq!(changed.kind, InvalidationKind::Changed);
    assert_eq!(changed.sequence.value(), 20);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

async fn discontinuity_supersedes_validation(validation_result: Result<()>) -> TestResult {
    let (sink, events) = providers_remote::invalidation_channel();
    let server = Arc::new(RemoteServer::new(
        EventHandler {
            reads: Handler(Arc::new(State::default())),
            events: std::sync::Mutex::new(Some(events)),
        },
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        limits(),
    )?);
    let (stream, task) = pair(server).await?;
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        limits(),
    )
    .await?;
    let mut received = client.take_invalidations().ok_or("missing event receiver")?;
    let validated = Arc::new(AtomicUsize::new(0));
    let validation_count = Arc::clone(&validated);
    let invalidations = sink.clone();
    sink.publish(providers_remote::PendingInvalidation::new(
        notification(client.welcome(), 1)?,
        async move {
            validation_count.fetch_add(1, Ordering::SeqCst);
            invalidations.discontinue()?;
            validation_result
        },
        || Ok(()),
    )?)?;
    let resync = timeout(WAIT, received.next()).await??;
    assert_eq!(validated.load(Ordering::SeqCst), 1);
    assert_eq!(resync.kind, InvalidationKind::ResyncRequired);
    assert_eq!(resync.sequence.value(), 2);
    assert_eq!(
        value(
            timeout(
                WAIT,
                client.request(grant()?, Operation::Immediate { value: AFTER_TERMINAL_READ_VALUE })
            )
            .await??
        )?,
        AFTER_TERMINAL_READ_VALUE
    );
    sink.publish(providers_remote::PendingInvalidation::new(
        notification(client.welcome(), 2)?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    let changed = timeout(WAIT, received.next()).await??;
    assert_eq!(changed.kind, InvalidationKind::Changed);
    assert_eq!(changed.sequence.value(), 3);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn discontinuity_supersedes_in_flight_changed_validation() -> TestResult {
    discontinuity_supersedes_validation(Ok(())).await
}

#[tokio::test]
async fn discontinuity_supersedes_in_flight_failed_validation() -> TestResult {
    discontinuity_supersedes_validation(Err(Error::RemoteTransport {
        reason: INVALIDATION_VALIDATION_FAILED,
    }))
    .await
}

#[tokio::test]
async fn stalled_invalidation_validation_is_a_server_error() -> TestResult {
    let (sink, events) = providers_remote::invalidation_channel();
    let state = Arc::new(State::default());
    let server = Arc::new(RemoteServer::new(
        EventHandler {
            reads: Handler(Arc::clone(&state)),
            events: std::sync::Mutex::new(Some(events)),
        },
        AuthSecret::from_bytes([7; AUTH_SECRET_BYTES]),
        RemoteIncarnationId::try_from(SCRIPTED_INCARNATION.to_owned())?,
        ProtocolText::try_from(SCRIPTED_VERSION.to_owned())?,
        limits(),
    )?);
    let (stream, task) = pair(server).await?;
    let client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([7; AUTH_SECRET_BYTES]),
        hello()?,
        limits(),
    )
    .await?;
    let (entered, ready) = oneshot::channel();
    sink.publish(providers_remote::PendingInvalidation::new(
        notification(client.welcome(), 1)?,
        async move {
            entered
                .send(())
                .map_err(|_| Error::RemoteTransport { reason: "fixture signal closed" })?;
            std::future::pending().await
        },
        || Ok(()),
    )?)?;
    timeout(WAIT, ready).await??;
    tokio::time::pause();
    tokio::time::advance(HANDSHAKE_DEADLINE).await;
    tokio::time::resume();
    let result = timeout(WAIT, task).await??;
    assert!(matches!(
        result,
        Err(Error::RemoteTransport { reason: "invalidation grant validation timed out" })
    ));
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn mutation_and_read_use_their_registered_methods_and_complete_once() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(Arc::clone(&state), limits())?).await?;
    for (operation, expected) in
        [(Operation::Mutation { value: 7 }, 7), (Operation::Immediate { value: 8 }, 8)]
    {
        let response = client.request(grant()?, operation).await?;
        assert_eq!(value(response)?, expected);
    }
    assert_eq!(state.started.load(Ordering::SeqCst), 2);
    assert_eq!(state.finished.load(Ordering::SeqCst), 2);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn method_operation_mismatch_is_rejected_before_handler_effects() -> TestResult {
    for mutation_payload in [false, true] {
        let state = Arc::new(State::default());
        let (mut socket, welcome, task) = raw(server(Arc::clone(&state), limits())?).await?;
        let mut entry = request(&welcome)?;
        if mutation_payload {
            entry.params = Operation::Mutation { value: 1 };
        } else {
            entry.method = RpcMethod::RepositoryMutation;
        }
        socket.send(Message::Text(serde_json::to_string(&entry)?.into())).await?;
        let mismatched = timeout(WAIT, task).await??;
        let Err(error) = mismatched else { panic!("a method/operation mismatch must be refused") };
        let Error::RemoteTransport { reason } = error else {
            panic!("expected RemoteTransport, got {error:?}")
        };
        assert_eq!(reason, "method does not match registered operation");
        assert_eq!(state.started.load(Ordering::SeqCst), 0);
    }
    Ok(())
}

fn assert_unknown(response: RpcResponse<u32>) {
    match response {
        RpcResponse::Failure(failure) => {
            assert_eq!(failure.error.code, RpcFailureCode::OutcomeUnknown)
        }
        RpcResponse::Success(_) => panic!("incomplete mutation cannot report success"),
    }
}

#[tokio::test]
async fn disconnect_after_mutation_admission_reports_unknown_and_retains_worker() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(Arc::clone(&state), limits())?).await?;
    let client = Arc::new(client);
    let caller = Arc::clone(&client);
    let request = tokio::spawn(async move {
        caller.request(grant()?, Operation::HeldMutation { value: 21 }).await
    });
    count(&state.started, 1).await?;
    client.close().await?;
    assert_unknown(timeout(WAIT, request).await???);
    timeout(WAIT, task).await???;
    count(&state.cancelled, 1).await?;
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    assert_eq!(state.started.load(Ordering::SeqCst), 1, "no mutation replay");
    state.release.notify_waiters();
    count(&state.finished, 1).await?;
    Ok(())
}

#[tokio::test]
async fn disconnected_mutation_ignoring_cancellation_releases_server_capacity() -> TestResult {
    let state = Arc::new(State::default());
    let mut constrained = limits();
    constrained.pending = 1;
    constrained.request_timeout = MUTATION_REAP_TEST_TIMEOUT;
    let server = server(Arc::clone(&state), constrained)?;
    let (client, task) = connect(Arc::clone(&server)).await?;
    let client = Arc::new(client);
    let caller = Arc::clone(&client);
    let mutation: tokio::task::JoinHandle<Result<RpcResponse<u32>>> = tokio::spawn(async move {
        caller.request(grant()?, Operation::HeldMutation { value: 1 }).await
    });
    count(&state.started, 1).await?;
    client.close().await?;
    assert_unknown(timeout(WAIT, mutation).await???);
    timeout(WAIT, task).await???;
    count(&state.cancelled, 1).await?;
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    tokio::time::sleep(REAP_GRACE_EXCEEDED).await;
    let (next, next_task) = connect(Arc::clone(&server)).await?;
    let replacement =
        timeout(WAIT, next.request(grant()?, Operation::Immediate { value: 2 })).await??;
    assert_eq!(value(replacement)?, 2);
    assert_eq!(state.started.load(Ordering::SeqCst), 2);
    assert_eq!(state.finished.load(Ordering::SeqCst), 1);
    next.close().await?;
    timeout(WAIT, next_task).await???;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn mutation_timeout_reports_unknown_without_replaying_or_freeing_worker() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(Arc::clone(&state), limits())?).await?;
    let client = Arc::new(client);
    let caller = Arc::clone(&client);
    let request = tokio::spawn(async move {
        caller.request(grant()?, Operation::HeldMutation { value: 31 }).await
    });
    count(&state.started, 1).await?;
    for _ in 0..31 {
        tokio::time::advance(Duration::from_secs(1)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
    assert_unknown(timeout(WAIT, request).await???);
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    state.release.notify_waiters();
    count(&state.finished, 1).await?;
    client.close().await?;
    let _connection_result = timeout(WAIT, task).await??;
    Ok(())
}

#[tokio::test]
async fn mutation_rejected_before_send_is_known_not_submitted() -> TestResult {
    let state = Arc::new(State::default());
    let server = server(Arc::clone(&state), limits())?;
    let (stream, task) = pair(server).await?;
    let mut client_limits = limits();
    client_limits.pending = 1;
    let client = Arc::new(
        RemoteClient::<Operation, u32>::connect_private_stream(
            stream,
            &AuthSecret::from_bytes([7; 32]),
            hello()?,
            client_limits,
        )
        .await?,
    );
    let caller = Arc::clone(&client);
    let held =
        tokio::spawn(async move { caller.request(grant()?, Operation::Held { value: 1 }).await });
    count(&state.started, 1).await?;
    let refused = client.request(grant()?, Operation::Mutation { value: 2 }).await;
    assert!(matches!(
        refused,
        Err(Error::RemoteTransport { reason }) if reason == CAPACITY_EXHAUSTED
    ));
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    state.release.notify_waiters();
    assert_eq!(value(timeout(WAIT, held).await???)?, 1);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn shutdown_joins_driver_and_settles_admitted_read() -> TestResult {
    let state = Arc::new(State::default());
    let (mut client, server_task) = connect(server(Arc::clone(&state), limits())?).await?;
    let mut invalidations = client.take_invalidations().ok_or("missing invalidations")?;
    let client = Arc::new(client);
    let caller = Arc::clone(&client);
    let request =
        tokio::spawn(async move { caller.request(grant()?, Operation::Held { value: 41 }).await });
    count(&state.started, 1).await?;
    let shutdown = timeout(WAIT, client.shutdown()).await;
    let response = timeout(WAIT, request).await;
    let disconnected = timeout(WAIT, invalidations.next()).await;
    state.release.notify_waiters();
    count(&state.finished, 1).await?;
    timeout(WAIT, server_task).await???;
    shutdown??;
    let admitted_read = response??;
    let Err(error) = admitted_read else { panic!("an admitted read must fail after shutdown") };
    assert!(matches!(error, Error::RemotePeerClosed));
    let later =
        client.request(grant()?, Operation::Immediate { value: AFTER_TERMINAL_READ_VALUE }).await;
    assert!(matches!(later, Err(Error::RemotePeerClosed)));
    let disconnected = disconnected?;
    let Err(error) = disconnected else { panic!("invalidations must end after shutdown") };
    assert!(matches!(&error, Error::RemotePeerClosed), "{error:?}");
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    assert_eq!(state.sessions.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn shutdown_preserves_attempted_mutation_outcome_unknown() -> TestResult {
    let state = Arc::new(State::default());
    let (client, server_task) = connect(server(Arc::clone(&state), limits())?).await?;
    let client = Arc::new(client);
    let caller = Arc::clone(&client);
    let request = tokio::spawn(async move {
        caller.request(grant()?, Operation::HeldMutation { value: 42 }).await
    });
    count(&state.started, 1).await?;
    let shutdown = timeout(WAIT, client.shutdown()).await;
    let response = timeout(WAIT, request).await;
    let finished_at_client_join = state.finished.load(Ordering::SeqCst);
    state.release.notify_waiters();
    count(&state.finished, 1).await?;
    timeout(WAIT, server_task).await???;
    shutdown??;
    assert_unknown(response???);
    assert_eq!(finished_at_client_join, 0);
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn close_remains_enqueue_only_and_shutdown_observes_it() -> TestResult {
    let state = Arc::new(State::default());
    let (client, server_task) = connect(server(Arc::clone(&state), limits())?).await?;
    assert_eq!(value(client.request(grant()?, Operation::Immediate { value: 43 }).await?)?, 43);
    client.close().await?;
    timeout(WAIT, client.shutdown()).await??;
    timeout(WAIT, server_task).await???;
    assert!(matches!(
        client.request(grant()?, Operation::Immediate { value: 43 }).await,
        Err(Error::RemotePeerClosed)
    ));
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    assert_eq!(state.finished.load(Ordering::SeqCst), 1);
    assert!(matches!(
        client.shutdown().await,
        Err(Error::RemoteTransport { reason: "client driver already observed" })
    ));
    Ok(())
}

#[tokio::test]
async fn shutdown_after_driver_failure_discards_buffered_invalidations() -> TestResult {
    use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
    use shared_types::remote_codec::{decode_hello, encode_welcome};
    let (client_stream, server_stream) = UnixStream::pair()?;
    let server_task = tokio::spawn(async move {
        let mut socket = tokio_tungstenite::accept_async(server_stream).await.expect("upgrade");
        let text = socket
            .next()
            .await
            .expect("hello frame")
            .expect("hello read")
            .into_text()
            .expect("text hello");
        let hello = decode_hello(text.as_bytes()).expect("valid hello");
        let welcome = ServerWelcome {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: hello.client_nonce.clone(),
            session_id: RemoteSessionId::try_from("shutdown-session".to_owned()).expect("session"),
            incarnation: RemoteIncarnationId::try_from("shutdown-incarnation".to_owned())
                .expect("incarnation"),
            daemon_version: ProtocolText::try_from("fixture".to_owned()).expect("version"),
            request_bytes: limits().request_bytes,
            response_bytes: limits().response_bytes,
        };
        let catalog = RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: host_grant().expect("host grant"),
            repositories: vec![GrantedRepository {
                grant_id: grant().expect("grant"),
                label: ProtocolText::try_from("Populated fixture".to_owned()).expect("label"),
                repository_path: HOST_REPOSITORY_ROOT.to_owned(),
            }],
        };
        catalog.validate().expect("valid populated catalog");
        assert_eq!(catalog.repositories.len(), 1);
        socket
            .send(Message::Text(
                String::from_utf8(encode_welcome(&welcome, &hello).expect("welcome encoding"))
                    .expect("utf8")
                    .into(),
            ))
            .await
            .expect("welcome write");
        socket
            .send(Message::Text(serde_json::to_string(&catalog).expect("catalog encoding").into()))
            .await
            .expect("catalog write");
        socket
            .send(Message::Text(
                serde_json::to_string(&notification(&welcome, 1).expect("invalidation"))
                    .expect("invalidation encoding")
                    .into(),
            ))
            .await
            .expect("invalidation write");
        socket.send(Message::Text("{}".into())).await.expect("malformed frame write");
        let _closed = timeout(WAIT, socket.next()).await;
    });
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        client_stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        limits(),
    )
    .await?;
    assert_eq!(client.repository_grants().repositories.len(), 1);
    let mut events = client.take_invalidations().ok_or("missing invalidations")?;
    let failed_read =
        timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 1 })).await?;
    assert!(matches!(
        failed_read,
        Err(Error::RemoteTransport { reason: "invalid server envelope" })
    ));
    let result = timeout(WAIT, client.shutdown()).await?;
    timeout(WAIT, server_task).await??;
    assert!(matches!(result, Err(Error::RemoteTransport { reason: "invalid server envelope" })));
    let later =
        client.request(grant()?, Operation::Immediate { value: AFTER_TERMINAL_READ_VALUE }).await;
    assert!(matches!(later, Err(Error::RemoteTransport { reason: "invalid server envelope" })));
    let driver_failure = timeout(WAIT, events.next()).await?;
    let Err(error) = driver_failure else { panic!("invalidations must end after driver failure") };
    assert!(matches!(&error, Error::RemotePeerClosed), "{error:?}");
    Ok(())
}

#[tokio::test]
async fn remote_mutation_preserves_missing_mainline_refusal() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(state, limits())?).await?;
    let response = client.request(grant()?, Operation::RefusedMutation { value: 7 }).await?;
    let RpcResponse::Failure(failure) = response else {
        panic!("missing mainline must fail");
    };
    assert_eq!(failure.error.code, RpcFailureCode::RevertMainlineRequired);
    assert_eq!(
        failure.error.message.as_str(),
        format!("commit {:040x} is a merge but no -m option was given", 7)
    );
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn remote_git_exit_and_occupied_refusal_carry_no_host_path() -> TestResult {
    let directory = tempfile::tempdir()?;
    let canonical_directory = directory.path().canonicalize()?;
    let target = canonical_directory.join(CANONICAL_TARGET_NAME);
    std::fs::create_dir(&target)?;
    let granted = canonical_directory.join("granted");
    std::os::unix::fs::symlink(&target, &granted)?;
    let state = Arc::new(State::default());
    *state.symlinked_grant.lock().expect("symlinked grant lock") = Some((
        granted.to_str().ok_or("granted path")?.to_owned(),
        canonical_directory.to_str().ok_or("canonical directory")?.to_owned(),
    ));
    let server = Arc::new(RemoteServer::new(
        EventHandler { reads: Handler(state), events: std::sync::Mutex::new(None) },
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        limits(),
    )?);
    let (stream, task) = pair(server).await?;
    let client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        limits(),
    )
    .await?;
    let RpcResponse::Failure(git) =
        client.request(grant()?, Operation::GitExitMutation { value: 1 }).await?
    else {
        panic!("a failing git exit must fail");
    };
    let RpcResponse::Failure(occupied) =
        client.request(grant()?, Operation::OccupiedMutation { value: 2 }).await?
    else {
        panic!("an occupied worktree must refuse");
    };
    let exit = git.error.git_exit.as_ref().ok_or("missing git exit")?;
    assert!(!exit.stderr.is_empty());
    assert!(exit.stderr.contains(".git/index.lock"));
    assert!(!exit.stderr.contains("sitory"), "{}", exit.stderr);
    assert!(!exit.stderr.contains(canonical_directory.to_str().ok_or("canonical directory")?));
    let refusal = occupied.error.data.as_ref().ok_or("missing occupied payload")?;
    assert_eq!(refusal.worktree, HOST_WORKTREE_RELATIVE);
    for failure in [&git, &occupied] {
        let wire = serde_json::to_string(&failure.error)?;
        assert!(!wire.contains(HOST_REPOSITORY_ROOT), "{wire}");
        assert!(!wire.contains("sitory"), "{wire}");
    }
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn remote_mutation_preserves_validation_code_and_class() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(state, limits())?).await?;
    let response = client.request(grant()?, Operation::InvalidMutation { value: 7 }).await?;
    let RpcResponse::Failure(failure) = response else {
        panic!("invalid mutation must fail");
    };
    assert_eq!(failure.error.code, RpcFailureCode::ExecutionFailed);
    let wire = serde_json::to_value(&failure.error)?;
    assert_eq!(wire["typed"]["code"], "validation");
    assert_eq!(wire["typed"]["class"], "invalid_input");
    assert_eq!(failure.error.message.as_str(), "validation rejected input: invalid remote input");
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn remote_mutation_and_transport_errors_keep_outcomes_unknown() -> TestResult {
    let state = Arc::new(State::default());
    let (client, task) = connect(server(state, limits())?).await?;
    for operation in
        [Operation::UncertainMutation { value: 7 }, Operation::UncertainTransport { value: 8 }]
    {
        let response = client.request(grant()?, operation).await?;
        let RpcResponse::Failure(failure) = response else {
            panic!("unconfirmed remote effect must fail");
        };
        assert_eq!(failure.error.code, RpcFailureCode::OutcomeUnknown);
        assert!(failure.error.typed.is_none());
    }
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

async fn schema_refusal(operation: Operation, expected_code: &str) -> TestResult {
    let state = Arc::new(State::default());
    let server = Arc::new(RemoteServer::new(
        Handler(Arc::clone(&state)),
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("daemon-old".to_owned())?,
        limits(),
    )?);
    let (stream, task) = pair(server).await?;
    let mut identity = hello()?;
    identity.client_version = ProtocolText::try_from("gv-new".to_owned())?;
    let client: RemoteClient<Operation, u32> = RemoteClient::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([7; 32]),
        identity,
        limits(),
    )
    .await?;
    let RpcResponse::Failure(failure) = client.request(grant()?, operation).await? else {
        panic!("schema mismatch must refuse admission");
    };
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    let typed = failure.error.typed.as_ref().expect("typed schema refusal");
    assert_eq!(typed.code()?, expected_code);
    assert_eq!(typed.class()?, shared_errors::ErrorClass::Refused);
    let message = failure.error.message.as_str();
    assert!(message.contains("gv/client gv-new; daemon daemon-old"));
    assert!(message.contains("126"));
    assert!(message.contains("125"));
    assert!(
        message
            .contains("Drain active work; deploy compatible gv + gitvane-daemon; restart daemon")
    );
    assert!(message.contains("Do not downgrade DB."));
    let response = client.request(grant()?, Operation::Immediate { value: 42 }).await?;
    assert!(matches!(response, RpcResponse::Success(value) if value.result == 42));
    assert_eq!(state.finished.load(Ordering::SeqCst), 1);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn schema_refusal_keeps_both_versions_and_actionable_typed_diagnostic() -> TestResult {
    schema_refusal(Operation::DatabaseNewer { value: 7 }, "peer_database_newer").await
}

#[tokio::test]
async fn older_daemon_wire_failure_gains_binary_versions_without_parsing_schema_text() -> TestResult
{
    schema_refusal(Operation::OldDatabaseNewer { value: 7 }, "peer_database_newer").await
}

#[tokio::test]
async fn unreadable_response_names_the_request_method() -> TestResult {
    let (client_stream, server_stream) = UnixStream::pair()?;
    let server_task = tokio::spawn(async move {
        let (mut socket, _) = scripted_handshake(server_stream).await?;
        let frame = socket.next().await.ok_or("missing read")??;
        let request: serde_json::Value = serde_json::from_str(frame.into_text()?.as_str())?;
        let reply = serde_json::json!({
            "jsonrpc": "2.0",
            "protocolVersion": REMOTE_PROTOCOL_VERSION,
            "sessionId": SCRIPTED_SESSION,
            "incarnation": SCRIPTED_INCARNATION,
            "id": request["id"],
            "grantId": grant()?.as_str(),
            "result": "not a number",
        });
        socket.send(Message::Text(serde_json::to_string(&reply)?.into())).await?;
        let _closed = timeout(WAIT, socket.next()).await;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    let client = RemoteClient::<Operation, u32>::connect_private_stream(
        client_stream,
        &AuthSecret::from_bytes([7; AUTH_SECRET_BYTES]),
        hello()?,
        limits(),
    )
    .await?;
    let failed = timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 1 })).await?;
    let Err(Error::RemoteCall { code, message, .. }) = failed else {
        return Err("an unreadable response must be a typed remote call error".into());
    };
    assert_eq!(code, "remote_protocol_version_mismatch");
    assert!(message.contains("repository.read"), "{message}");
    assert!(message.contains("shape mismatch"), "{message}");
    assert!(message.contains("reopen the repository"), "{message}");
    server_task.abort();
    Ok(())
}

#[tokio::test]
async fn remote_git_exit_redacts_a_root_granted_after_session_start() -> TestResult {
    let state = Arc::new(State::default());
    let server = Arc::new(RemoteServer::new(
        EventHandler { reads: Handler(Arc::clone(&state)), events: std::sync::Mutex::new(None) },
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        limits(),
    )?);
    let (stream, task) = pair(server).await?;
    let client = RemoteClient::<Operation, u32>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        limits(),
    )
    .await?;
    state.late_root.store(true, Ordering::SeqCst);
    let RpcResponse::Failure(git) =
        client.request(grant()?, Operation::GitExitMutation { value: 1 }).await?
    else {
        panic!("a failing git exit must fail");
    };
    let exit = git.error.git_exit.as_ref().ok_or("missing git exit")?;
    assert!(exit.stderr.contains(".git/index.lock"), "{}", exit.stderr);
    assert!(!exit.stderr.contains(LATE_REPOSITORY_ROOT), "{}", exit.stderr);
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn git_failure_redacts_absolute_paths_outside_registered_roots() -> TestResult {
    let state = Arc::new(State {
        external_stderr: Some("fatal:/opt/private-hook failed; '/opt/private hooks/pre-commit' failed; /var/private-tmp/index.lock; \"/srv/secret\\303\\251/file\"; https://example.test/repo; file:///opt/private-repo; relative/file".to_owned()),
        ..State::default()
    });
    let (client, task) = connect(server(state, limits())?).await?;
    let RpcResponse::Failure(failure) =
        client.request(grant()?, Operation::GitExitMutation { value: 1 }).await?
    else {
        panic!("expected git failure");
    };
    let stderr = &failure.error.git_exit.as_ref().expect("git exit").stderr;
    assert!(stderr.contains("<host-path>"), "{stderr}");
    assert!(!stderr.contains("private"), "{stderr}");
    assert!(!stderr.contains("secret"), "{stderr}");
    assert!(stderr.contains("https://example.test/repo"), "{stderr}");
    assert!(stderr.contains("relative/file"), "{stderr}");
    client.close().await?;
    timeout(WAIT, task).await???;
    Ok(())
}

#[tokio::test]
async fn parked_admission_after_overflow_resyncs_and_keeps_sequence_contiguous() -> TestResult {
    let (client_stream, server_stream) = UnixStream::pair()?;
    let (continue_tx, continue_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        let (mut socket, welcome) = scripted_handshake(server_stream).await?;
        let pending = RemoteGrantId::try_from(LATE_GRANT.to_owned())?;
        for sequence in 1..=66 {
            let mut event = notification(&welcome, sequence)?;
            event.grant_id = pending.clone();
            event.dirty_worktrees = vec![pending.clone()];
            socket.send(Message::Text(serde_json::to_string(&event)?.into())).await?;
        }
        socket
            .send(Message::Text(serde_json::to_string(&notification(&welcome, 1)?)?.into()))
            .await?;
        continue_rx.await?;
        let mut next = notification(&welcome, 67)?;
        next.grant_id = pending.clone();
        next.dirty_worktrees = vec![pending];
        socket.send(Message::Text(serde_json::to_string(&next)?.into())).await?;
        finish_rx.await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    });
    let mut client = RemoteClient::<Operation, u32>::connect_private_stream(
        client_stream,
        &AuthSecret::from_bytes([7; 32]),
        hello()?,
        limits(),
    )
    .await?;
    let mut received = client.take_invalidations().expect("receiver");
    let marker = timeout(WAIT, received.next()).await??;
    assert_eq!(marker.grant_id, grant()?);
    client.admit_grant(RemoteGrantId::try_from(LATE_GRANT.to_owned())?)?;
    let resync = timeout(WAIT, received.next()).await??;
    assert_eq!(resync.kind, InvalidationKind::ResyncRequired);
    assert_eq!(resync.sequence.value(), 65);
    let changed = timeout(WAIT, received.next()).await??;
    assert_eq!(changed.sequence.value(), 66);
    continue_tx.send(()).expect("continue");
    let next = timeout(WAIT, received.next()).await??;
    assert_eq!(next.sequence.value(), 67);
    assert_eq!(next.kind, InvalidationKind::Changed);
    client.close().await?;
    finish_tx.send(()).expect("finish");
    timeout(WAIT, task).await?.expect("server task").expect("script");
    Ok(())
}
