use crate::agent_run_egress::ProviderSessionGateway;
use agents::microvm::session::{
    EgressDenyReason, GatewayEgressBody, GatewayEgressMethod, GatewayEgressRequest,
    GatewayEgressVerdict, SessionGateway,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{FutureExt, stream};
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use providers::egress::{
    MAX_EGRESS_BODY_BYTES, MAX_GUEST_HEADER_VALUE_BYTES, MAX_RESPONSE_BYTES,
    egress_timeout_contract,
};
use shared_errors::{
    AgentRunError, Error, HostFailureCause, HostFailureSource, HostOperation, HostPredicate,
    MicroVmRefusal, MicroVmSessionId, MicroVmStage, ModelKeyRefusal, Result,
};
use shared_types::{account_registry::AccountId, agent_runtime::AgentRunId};
use std::{
    convert::Infallible,
    io::{Cursor, ErrorKind},
    net::Ipv4Addr,
    panic::AssertUnwindSafe,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    task::{JoinError, JoinHandle, JoinSet},
};

const RANDOM_BYTES: usize = 32;
const REVISION: u64 = 1;
const BEARER: &[u8] = b"Bearer ";
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HTTP_HEADERS: usize = 99;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PENDING_HEADERS: usize = 8;
const MAX_AUTHENTICATED_REQUESTS: usize = 32;
const ACCEPT_RETRY_PAUSE: Duration = Duration::from_millis(100);
const AUTHENTICATION_ERROR: &str = "authentication_error";
const PERMISSION_ERROR: &str = "permission_error";
const RATE_LIMIT_ERROR: &str = "rate_limit_error";
const API_ERROR: &str = "api_error";
const REFUSAL: &[u8] = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const FORWARDED_HEADERS: [&str; 3] = ["accept", "anthropic-version", "anthropic-beta"];

type Body = UnsyncBoxBody<Bytes, Error>;

pub struct HostRunValue(String);

impl HostRunValue {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

struct AddressState {
    gateway: ProviderSessionGateway,
    session: MicroVmSessionId,
    nonce: [u8; RANDOM_BYTES],
    capability: Vec<u8>,
    value: HostRunValue,
    authority: String,
    revoked: AtomicBool,
    last_error: watch::Sender<Option<Error>>,
}

pub struct HostKeyAddress {
    state: Arc<AddressState>,
    base_url: String,
    shutdown: watch::Sender<bool>,
    task: Option<JoinHandle<Result<()>>>,
}

impl HostKeyAddress {
    pub async fn open(
        gateway: ProviderSessionGateway,
        account: AccountId,
        run: AgentRunId,
    ) -> Result<Self> {
        let gateway = gateway.for_host_key(account.clone())?;
        let mut nonce = [0; RANDOM_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| random_unavailable())?;
        let session = MicroVmSessionId::try_from(AgentRunId::generate()?.to_hex())?;
        let capability = gateway.issue(&session, &nonce, REVISION, Some(&account))?;
        gateway.bind_run(&session, run)?;
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(|_| address_unavailable())?;
        let authority = listener.local_addr().map_err(|_| address_unavailable())?.to_string();
        let base_url = format!("http://{authority}");
        let state = Arc::new(AddressState {
            gateway,
            session,
            nonce,
            capability,
            value: HostRunValue(URL_SAFE_NO_PAD.encode(nonce)),
            authority,
            revoked: AtomicBool::new(false),
            last_error: watch::channel(None).0,
        });
        let task_state = Arc::clone(&state);
        let (shutdown, stopping) = watch::channel(false);
        let task = tokio::spawn(async move {
            let result = match AssertUnwindSafe(listen(listener, Arc::clone(&task_state), stopping))
                .catch_unwind()
                .await
            {
                Ok(result) => result,
                Err(_) => Err(task_failure(HostFailureSource::TaskPanicked)),
            };
            if let Err(error) = &result {
                task_state.record(error.clone());
            }
            task_state.revoked.store(true, Ordering::SeqCst);
            result
        });
        Ok(Self { state, base_url, shutdown, task: Some(task) })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }
    pub fn run_value(&self) -> &HostRunValue {
        &self.state.value
    }
    pub fn revoke(&self) {
        self.state.revoked.store(true, Ordering::SeqCst);
    }
    pub fn last_error(&self) -> Option<Error> {
        self.state.last_error.borrow().clone()
    }

    pub async fn close(mut self) -> Result<()> {
        self.revoke();
        self.shutdown.send_replace(true);
        let task = self.task.take().ok_or_else(denied)?;
        task.await.map_err(|error| {
            let error = join_failure(&error);
            self.state.record(error.clone());
            error
        })?
    }
}

impl AddressState {
    fn record(&self, error: Error) {
        self.last_error.send_replace(Some(error));
    }
}

impl Drop for HostKeyAddress {
    fn drop(&mut self) {
        self.revoke();
        self.shutdown.send_replace(true);
    }
}

async fn listen(
    listener: TcpListener,
    state: Arc<AddressState>,
    mut stopping: watch::Receiver<bool>,
) -> Result<()> {
    let headers = Arc::new(Semaphore::new(MAX_PENDING_HEADERS));
    let authenticated = Arc::new(Semaphore::new(MAX_AUTHENTICATED_REQUESTS));
    let mut connections = JoinSet::new();
    let result = loop {
        tokio::select! {
            changed = stopping.changed() => {
                break changed.map_err(|_| denied());
            }
            Some(result) = connections.join_next(), if !connections.is_empty() => {
                record_connection(&state, result);
            }
            accepted = listener.accept() => {
                let (socket, _) = match accepted {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        let failure = io_failure(&error, HostPredicate::Open);
                        if temporary_accept_error(&error) {
                            state.record(failure);
                            tokio::select! {
                                changed = stopping.changed() => {
                                    break changed.map_err(|_| denied());
                                }
                                () = tokio::time::sleep(ACCEPT_RETRY_PAUSE) => {}
                            }
                            continue;
                        }
                        break Err(failure);
                    }
                };
                let permit = match Arc::clone(&headers).try_acquire_owned() {
                    Ok(permit) => permit,
                    Err(tokio::sync::TryAcquireError::NoPermits) => {
                        state.record(io_failure(
                            &std::io::Error::from_raw_os_error(libc::EBUSY),
                            HostPredicate::Open,
                        ));
                        drop(socket);
                        continue;
                    }
                    Err(tokio::sync::TryAcquireError::Closed) => break Err(denied()),
                };
                connections.spawn(serve(
                    socket,
                    Arc::clone(&state),
                    permit,
                    Arc::clone(&authenticated),
                ));
            }
        }
    };
    drop(listener);
    state.revoked.store(true, Ordering::SeqCst);
    connections.abort_all();
    while let Some(result) = connections.join_next().await {
        record_connection(&state, result);
    }
    result
}

fn record_connection(state: &AddressState, result: std::result::Result<Result<()>, JoinError>) {
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => state.record(error),
        Err(error) => state.record(join_failure(&error)),
    }
}

fn temporary_accept_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::ConnectionAborted | ErrorKind::Interrupted | ErrorKind::WouldBlock
    ) || matches!(
        error.raw_os_error(),
        Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS | libc::ENOMEM)
    )
}

async fn serve(
    mut socket: TcpStream,
    state: Arc<AddressState>,
    permit: OwnedSemaphorePermit,
    slots: Arc<Semaphore>,
) -> Result<()> {
    let prefix = match tokio::time::timeout(CLIENT_TIMEOUT, read_headers(&mut socket)).await {
        Ok(Ok(prefix)) => prefix,
        Ok(Err(error)) => {
            state.record(error);
            tokio::time::timeout(CLIENT_TIMEOUT, socket.write_all(REFUSAL))
                .await
                .map_err(|_| stalled())?
                .map_err(|error| io_failure(&error, HostPredicate::OperationSucceeded))?;
            return Ok(());
        }
        Err(_) => {
            state.record(stalled());
            tokio::time::timeout(CLIENT_TIMEOUT, socket.write_all(REFUSAL))
                .await
                .map_err(|_| stalled())?
                .map_err(|error| io_failure(&error, HostPredicate::OperationSucceeded))?;
            return Ok(());
        }
    };
    let (reader, writer) = socket.into_split();
    let io = tokio::io::join(Cursor::new(prefix).chain(reader), writer);
    let (progress, mut activity) = tokio::sync::watch::channel(());
    let contract = egress_timeout_contract()?;
    let idle_timeout = Duration::from_secs(
        contract.first_reply_seconds.checked_sub(contract.total_seconds).ok_or_else(denied)?,
    );
    let inactivity = async move {
        let mut timeout = Duration::from_secs(contract.first_reply_seconds);
        loop {
            tokio::time::timeout(timeout, activity.changed())
                .await
                .map_err(|_| stalled())?
                .map_err(|_| denied())?;
            timeout = idle_timeout;
        }
    };
    let permit = Arc::new(tokio::sync::Mutex::new(Some(permit)));
    let mut builder = http1::Builder::new();
    let connection = builder
        .keep_alive(false)
        .max_headers(MAX_HTTP_HEADERS)
        .max_buf_size(MAX_HEADER_BYTES)
        .timer(TokioTimer::new())
        .header_read_timeout(CLIENT_TIMEOUT)
        .serve_connection(
            TokioIo::new(io),
            service_fn(move |request| {
                let state = Arc::clone(&state);
                let progress = progress.clone();
                let permit = Arc::clone(&permit);
                let slots = Arc::clone(&slots);
                async move {
                    let authenticated = authenticates(&request, &state);
                    let permit = permit.lock().await.take();
                    let response = match respond(
                        request,
                        &state,
                        progress.clone(),
                        authenticated,
                        permit,
                        slots,
                    )
                    .await
                    {
                        Ok(response) => response,
                        Err(error) => {
                            let reply = refusal_response(&error, authenticated);
                            state.record(error);
                            reply
                        }
                    };
                    progress.send_replace(());
                    Ok::<_, Infallible>(response)
                }
            }),
        );
    tokio::select! {
        result = connection => result.map_err(connection_failure),
        result = inactivity => result,
    }
}

async fn read_headers(socket: &mut TcpStream) -> Result<Vec<u8>> {
    let mut prefix = Vec::new();
    while !prefix.ends_with(b"\r\n\r\n") {
        if prefix.len() == MAX_HEADER_BYTES {
            return Err(denied());
        }
        prefix.push(
            socket
                .read_u8()
                .await
                .map_err(|error| io_failure(&error, HostPredicate::OperationSucceeded))?,
        );
    }
    let mut headers = [httparse::EMPTY_HEADER; MAX_HTTP_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    if !request.parse(&prefix).map_err(|_| denied())?.is_complete()
        || request.headers.iter().any(|header| {
            header.value.len() > MAX_GUEST_HEADER_VALUE_BYTES
                || header.name.eq_ignore_ascii_case("transfer-encoding")
        })
        || request
            .headers
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case("content-length"))
            .count()
            > 1
    {
        return Err(denied());
    }
    Ok(prefix)
}

async fn respond(
    request: Request<Incoming>,
    state: &Arc<AddressState>,
    progress: tokio::sync::watch::Sender<()>,
    authenticated: bool,
    permit: Option<OwnedSemaphorePermit>,
    slots: Arc<Semaphore>,
) -> Result<Response<Body>> {
    let headers = request.headers();
    if !authenticated
        || state.revoked.load(Ordering::SeqCst)
        || request.version() != hyper::Version::HTTP_11
        || request.uri().scheme().is_some()
        || request.uri().authority().is_some()
        || headers.get_all("host").iter().count() != 1
        || headers.get("host").ok_or_else(denied)?.as_bytes() != state.authority.as_bytes()
        || headers.contains_key("origin")
        || headers.contains_key("upgrade")
        || headers.contains_key("transfer-encoding")
        || headers.keys().any(|name| name.as_str().starts_with("sec-websocket-"))
        || headers.get_all("connection").iter().any(|value| {
            value
                .as_bytes()
                .split(|byte| *byte == b',')
                .any(|token| token.trim_ascii().eq_ignore_ascii_case(b"upgrade"))
        })
    {
        return Err(denied());
    }
    let method = match *request.method() {
        hyper::Method::GET => GatewayEgressMethod::Get,
        hyper::Method::POST => GatewayEgressMethod::Post,
        _ => return Err(denied()),
    };
    if headers.values().any(|value| value.len() > MAX_GUEST_HEADER_VALUE_BYTES)
        || headers.get_all("content-length").iter().count() > 1
    {
        return Err(denied());
    }
    drop(permit.ok_or_else(denied)?);
    let permit = slots.acquire_owned().await.map_err(|_| denied())?;
    if state.revoked.load(Ordering::SeqCst) {
        return Err(denied());
    }
    let (account, _, credentials) = state.gateway.host_key_configuration()?;
    let url = credentials.model_request_url(account.id.as_str(), &request.uri().to_string())?;
    let mut forwarded = Vec::new();
    for (name, value) in headers {
        if FORWARDED_HEADERS.contains(&name.as_str()) {
            forwarded
                .push((name.as_str().to_owned(), value.to_str().map_err(|_| denied())?.to_owned()));
        }
    }
    let length = headers
        .get("content-length")
        .map(|value| value.to_str().map_err(|_| denied())?.parse::<usize>().map_err(|_| denied()))
        .transpose()?;
    if length.is_some_and(|length| length > MAX_EGRESS_BODY_BYTES)
        || (matches!(method, GatewayEgressMethod::Post) && length.is_none())
    {
        return Err(denied());
    }
    let body = tokio::time::timeout(
        CLIENT_TIMEOUT,
        Limited::new(request.into_body(), MAX_EGRESS_BODY_BYTES).collect(),
    )
    .await
    .map_err(|_| denied())?
    .map_err(|_| denied())?
    .to_bytes()
    .to_vec();
    if state.revoked.load(Ordering::SeqCst) {
        return Err(denied());
    }
    let outcome = state
        .gateway
        .request(
            state.session.clone(),
            state.nonce,
            REVISION,
            GatewayEgressRequest {
                capability: state.capability.clone(),
                url,
                method,
                account_id: account.id.as_str().to_owned(),
                body,
                headers: forwarded,
            },
        )
        .await?;
    let reply = outcome.response.map_err(|error| {
        if matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::EgressDenied, .. })
            && outcome.decisions.iter().any(|decision| {
                matches!(
                    decision.verdict,
                    GatewayEgressVerdict::Denied(EgressDenyReason::CredentialUnavailable)
                )
            })
        {
            Error::ModelKeyMissing
        } else {
            error
        }
    })?;
    let (body, events) = match reply.body {
        GatewayEgressBody::Complete(bytes) if bytes.len() <= MAX_RESPONSE_BYTES => {
            (full(bytes), false)
        }
        GatewayEgressBody::Streaming(receiver) => (stream_body(receiver, progress), true),
        GatewayEgressBody::Chunked(receiver) => (stream_body(receiver, progress), false),
        GatewayEgressBody::Complete(_) => return Err(denied()),
        GatewayEgressBody::WebSocket { .. } => return Err(denied()),
    };
    let stream_state = Arc::clone(state);
    let body = body
        .map_err(move |error| {
            stream_state.record(error.clone());
            error
        })
        .map_frame(move |frame| {
            let _permit = &permit;
            frame
        })
        .boxed_unsync();
    Ok(response(StatusCode::from_u16(reply.status).map_err(|_| denied())?, body, events))
}

fn full(bytes: Vec<u8>) -> Body {
    Full::new(Bytes::from(bytes)).map_err(|never| match never {}).boxed_unsync()
}

fn stream_body(
    receiver: tokio::sync::mpsc::Receiver<Result<Option<Vec<u8>>>>,
    progress: tokio::sync::watch::Sender<()>,
) -> Body {
    let chunks = stream::try_unfold(
        (receiver, progress, 0_usize),
        move |(mut receiver, progress, total)| async move {
            match receiver.recv().await.ok_or_else(denied)?? {
                Some(bytes) => {
                    let total = total
                        .checked_add(bytes.len())
                        .filter(|total| *total <= MAX_RESPONSE_BYTES)
                        .ok_or_else(denied)?;
                    if bytes.is_empty() {
                        return Err(denied());
                    }
                    progress.send_replace(());
                    Ok(Some((Frame::data(Bytes::from(bytes)), (receiver, progress, total))))
                }
                None => Ok(None),
            }
        },
    );
    StreamBody::new(chunks).boxed_unsync()
}

fn response(status: StatusCode, body: Body, events: bool) -> Response<Body> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response.headers_mut().insert("connection", hyper::header::HeaderValue::from_static("close"));
    response.headers_mut().insert(
        "content-type",
        hyper::header::HeaderValue::from_static(if events {
            "text/event-stream"
        } else {
            "application/json"
        }),
    );
    response
}

fn denied() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Egress, reason: MicroVmRefusal::EgressDenied }
}
fn random_unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::RandomUnavailable }
}

fn authenticates(request: &Request<Incoming>, state: &AddressState) -> bool {
    let headers = request.headers();
    let mut auth =
        headers.get_all("authorization").iter().chain(headers.get_all("x-api-key").iter());
    let Some(supplied) = auth.next() else {
        return false;
    };
    let supplied = supplied.as_bytes();
    let supplied = if supplied.starts_with(BEARER) { &supplied[BEARER.len()..] } else { supplied };
    auth.next().is_none() && bool::from(state.value.0.as_bytes().ct_eq(supplied))
}

fn refusal_response(error: &Error, authenticated: bool) -> Response<Body> {
    if !authenticated {
        return response(StatusCode::FORBIDDEN, full(Vec::new()), false);
    }
    let (status, kind, public_error) = match error {
        Error::ModelKeyRefused {
            reason:
                ModelKeyRefusal::SpendingLimit
                | ModelKeyRefusal::NoCredit
                | ModelKeyRefusal::RateLimited,
        } => (StatusCode::TOO_MANY_REQUESTS, RATE_LIMIT_ERROR, error.clone()),
        Error::ModelKeyMissing
        | Error::ModelKeyInvalid
        | Error::ModelKeyRefused { reason: ModelKeyRefusal::InvalidKey } => {
            (StatusCode::UNAUTHORIZED, AUTHENTICATION_ERROR, error.clone())
        }
        Error::OpenAiKeysDisabled
        | Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable } => {
            (StatusCode::FORBIDDEN, PERMISSION_ERROR, error.clone())
        }
        Error::ModelKeyRefused { reason: ModelKeyRefusal::Unreachable }
        | Error::MicroVmFailed { stage: MicroVmStage::Egress, .. }
        | Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDnsTimedOut | MicroVmRefusal::EgressSocketStalled,
        } => (
            StatusCode::SERVICE_UNAVAILABLE,
            API_ERROR,
            Error::ModelKeyRefused { reason: ModelKeyRefusal::Unreachable },
        ),
        Error::ModelKeyRefused { .. } => (StatusCode::FORBIDDEN, PERMISSION_ERROR, error.clone()),
        Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDenied,
        } => (StatusCode::FORBIDDEN, PERMISSION_ERROR, denied()),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            API_ERROR,
            Error::ModelKeyRefused { reason: ModelKeyRefusal::Unreachable },
        ),
    };
    let body = serde_json::json!({
        "type": "error",
        "error": { "type": kind, "code": public_error.code(), "message": public_error.to_string() }
    })
    .to_string()
    .into_bytes();
    response(status, full(body), false)
}

fn stalled() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Egress,
        reason: MicroVmRefusal::EgressSocketStalled,
    }
}

fn io_failure(error: &std::io::Error, predicate: HostPredicate) -> Error {
    let mut cause = HostFailureCause::new(HostOperation::Egress, MicroVmStage::Egress, predicate);
    cause.source = HostFailureSource::Io;
    cause.os_error = error.raw_os_error();
    Error::MicroVmHostRejected { cause: Box::new(cause) }
}

fn task_failure(source: HostFailureSource) -> Error {
    let mut cause = HostFailureCause::new(
        HostOperation::EgressJoin,
        MicroVmStage::Egress,
        HostPredicate::TaskCompleted,
    );
    cause.source = source;
    Error::MicroVmHostRejected { cause: Box::new(cause) }
}

fn join_failure(error: &JoinError) -> Error {
    task_failure(if error.is_cancelled() {
        HostFailureSource::TaskCancelled
    } else {
        HostFailureSource::TaskPanicked
    })
}

fn address_unavailable() -> Error {
    Error::ModelKeyRefused { reason: ModelKeyRefusal::LocalAddressUnavailable }
}

fn connection_failure(error: hyper::Error) -> Error {
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        if let Some(error) = cause.downcast_ref::<Error>() {
            return error.clone();
        }
        if let Some(error) = cause.downcast_ref::<std::io::Error>() {
            return io_failure(error, HostPredicate::OperationSucceeded);
        }
        source = cause.source();
    }
    if error.is_timeout() { stalled() } else { denied() }
}
