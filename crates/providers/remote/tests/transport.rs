#![cfg(unix)]

use futures_util::{SinkExt, StreamExt};
use providers_remote::{
    AuthSecret, Cancellation, ReadHandler, RemoteClient, RemoteServer, TransportLimits,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, RemoteProtocolRefusal, Result};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_codec::{decode_hello, decode_welcome, encode_hello};
use shared_types::remote_events::InvalidationKind;
use shared_types::remote_protocol::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, oneshot};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(2);
const COUNT_POLL: Duration = Duration::from_millis(1);
const REQUEST_BUFFER_COPIES: usize = 2;
const POLL_RESPONSE_BYTES: usize = 256;
const POLLS: u32 = 3;
const CLIENT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const CLIENT_HEARTBEAT_EXPIRY: Duration = Duration::from_secs(11);
const AUTH_SECRET_BYTES: usize = 32;
const AUTH_SECRET_HEX_BYTE: &str = "07";
const SOCKET_URL: &str = "ws://localhost/gitvane";
const CAPACITY_EXHAUSTED: &str = "client request capacity exhausted";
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
    Poll { value: u32 },
    Mutation { value: u32 },
    HeldMutation { value: u32 },
    DatabaseNewer { value: u32 },
    GitExitMutation { value: u32 },
    OccupiedMutation { value: u32 },
    PaddedMutation { padding: String },
}

impl RpcOperation for Operation {
    fn method(&self) -> RpcMethod {
        match self {
            Self::Mutation { .. }
            | Self::HeldMutation { .. }
            | Self::DatabaseNewer { .. }
            | Self::GitExitMutation { .. }
            | Self::OccupiedMutation { .. } => RpcMethod::RepositoryMutation,
            Self::PaddedMutation { .. } => RpcMethod::RepositoryMutation,
            Self::Immediate { .. } | Self::Held { .. } | Self::Stuck { .. } | Self::Poll { .. } => {
                RpcMethod::RepositoryRead
            }
        }
    }
    fn expected_response_bytes(&self) -> Option<usize> {
        matches!(self, Self::Poll { .. }).then_some(POLL_RESPONSE_BYTES)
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
            | Operation::Poll { value }
            | Operation::Mutation { value }
            | Operation::HeldMutation { value }
            | Operation::DatabaseNewer { value }
            | Operation::GitExitMutation { value }
            | Operation::OccupiedMutation { value } => value == result,
            Operation::PaddedMutation { padding } => padding.len() == *result as usize,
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
            Operation::DatabaseNewer { .. } => {
                return Err(Error::PeerDatabaseNewer { version_found: 126, version_expected: 125 });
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
            Operation::Immediate { value } | Operation::Mutation { value } => value,
            Operation::PaddedMutation { padding } => {
                assert!(padding.bytes().all(|byte| byte == b'x'));
                u32::try_from(padding.len()).map_err(|_| Error::Validation {
                    reason: "fixture payload exceeds u32".to_owned(),
                })?
            }
            Operation::Held { value }
            | Operation::HeldMutation { value }
            | Operation::Poll { value } => {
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
        let mut entry = request(&welcome)?;
        entry.method = RpcMethod::RepositoryMutation;
        entry.params =
            Operation::PaddedMutation { padding: "x".repeat(MAX_CHUNKED_REQUEST_BYTES + 1) };
        let encoded = serde_json::to_vec(&entry)?;
        let mut chunks = encoded.chunks(request_bytes - REQUEST_CHUNK_MARKER_BYTES);
        let first = chunks.next().ok_or("missing first chunk")?;
        let mut first_frame = vec![REQUEST_CHUNK_CONTINUATION];
        first_frame.extend_from_slice(first);
        socket.send(Message::Binary(first_frame.into())).await?;
        if interrupted {
            socket.send(Message::Text(serde_json::to_string(&request(&welcome)?)?.into())).await?;
        } else {
            for chunk in chunks {
                let mut frame = vec![REQUEST_CHUNK_CONTINUATION];
                frame.extend_from_slice(chunk);
                socket.send(Message::Binary(frame.into())).await?;
            }
        }
        let result = timeout(WAIT, task).await??;
        if interrupted {
            assert!(matches!(
                result,
                Err(Error::RemoteTransport { reason: "request chunks interrupted" })
            ));
        } else {
            assert!(matches!(
                result,
                Err(Error::RemoteProtocol { reason: RemoteProtocolRefusal::FrameTooLarge })
            ));
        }
        assert_eq!(state.started.load(Ordering::SeqCst), 0);
    }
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
async fn waiting_polls_leave_the_byte_budget_to_ordinary_reads() -> TestResult {
    let state = Arc::new(State::default());
    let mut bounded = limits();
    bounded.buffered_bytes = reservation(&bounded) * 2;
    let (client, task) =
        connect_with(server(Arc::clone(&state), bounded.clone())?, bounded).await?;
    let client = Arc::new(client);
    let mut polls = Vec::new();
    for poll in 0..POLLS {
        polls.push(spawn_request(&client, Operation::Poll { value: poll }).await);
        count(&state.started, polls.len()).await?;
    }
    let read = timeout(WAIT, client.request(grant()?, Operation::Immediate { value: 9 })).await??;
    assert_eq!(value(read)?, 9);
    state.release.notify_waiters();
    for (poll, expected) in polls.into_iter().zip(0..POLLS) {
        assert_eq!(value(timeout(WAIT, poll).await???)?, expected);
    }
    client.close().await?;
    timeout(WAIT, task).await???;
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

type Fixture<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const SCRIPTED_SESSION: &str = "scripted-session";

const SCRIPTED_INCARNATION: &str = "scripted-incarnation";

const SCRIPTED_VERSION: &str = "scripted-version";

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
