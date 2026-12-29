use crate::agent_run_egress::ProviderSessionGateway;
use agents::microvm::session::{
    GatewayEgressBody, GatewayEgressMethod, GatewayEgressRequest, GatewayEgressVerdict,
    SessionGateway, ends_run,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::stream;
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
use shared_types::{
    account_registry::AccountId, agent_runtime::AgentRunId, microvm::EgressDenyReason,
};
use std::{
    collections::VecDeque,
    convert::Infallible,
    io::ErrorKind,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    task::{AbortHandle, JoinError, JoinHandle, JoinSet},
};

const RANDOM_BYTES: usize = 32;
const REVISION: u64 = 1;
const BEARER: &[u8] = b"Bearer ";
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HTTP_HEADERS: usize = 99;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PENDING_HEADERS: usize = 64;
const MAX_AUTHENTICATED_REQUESTS: usize = 32;
const MAX_PENDING_BODY_MIB: usize = 128;
const BYTES_PER_MIB: usize = 1024 * 1024;
const ACCEPT_RETRY_PAUSE: Duration = Duration::from_millis(100);
const AUTHENTICATION_ERROR: &str = "authentication_error";
const PERMISSION_ERROR: &str = "permission_error";
const RATE_LIMIT_ERROR: &str = "rate_limit_error";
const API_ERROR: &str = "api_error";
const FORWARDED_HEADERS: [&str; 3] = ["accept", "anthropic-version", "anthropic-beta"];

type Body = UnsyncBoxBody<Bytes, Error>;
type PendingHeaders = Arc<Mutex<VecDeque<AbortHandle>>>;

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
    revoked: watch::Sender<bool>,
    refusal: watch::Sender<Option<Error>>,
    bodies: Semaphore,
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
            revoked: watch::channel(false).0,
            refusal: watch::channel(None).0,
            bodies: Semaphore::new(MAX_PENDING_BODY_MIB),
        });
        let (shutdown, stopping) = watch::channel(false);
        let task = tokio::spawn(listen(listener, Arc::clone(&state), stopping));
        Ok(Self { state, base_url, shutdown, task: Some(task) })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }
    pub fn run_value(&self) -> &HostRunValue {
        &self.state.value
    }
    pub fn revoke(&self) {
        self.state.revoked.send_replace(true);
    }
    pub fn refusal(&self) -> watch::Receiver<Option<Error>> {
        self.state.refusal.subscribe()
    }

    pub async fn close(mut self) -> Result<()> {
        self.revoke();
        self.shutdown.send_replace(true);
        let task = self.task.take().ok_or_else(denied)?;
        task.await.map_err(|error| join_failure(&error))?
    }
}

impl AddressState {
    fn record(&self, error: &Error) {
        if ends_run(error) {
            self.refusal.send_if_modified(|refusal| {
                let first = refusal.is_none();
                refusal.get_or_insert_with(|| error.clone());
                first
            });
        }
    }

    fn require_active(&self) -> Result<()> {
        if *self.revoked.borrow() {
            return Err(denied());
        }
        Ok(())
    }
}

impl Drop for HostKeyAddress {
    fn drop(&mut self) {
        self.revoke();
        self.shutdown.send_replace(true);
    }
}

struct HostKeyLeaseAdapter(HostKeyAddress);

impl agents::HostKeyLease for HostKeyLeaseAdapter {
    fn base_url(&self) -> &str {
        self.0.base_url()
    }

    fn run_value(&self) -> &str {
        self.0.run_value().as_str()
    }

    fn revoke(&self) {
        self.0.revoke();
    }

    fn refusal(&self) -> watch::Receiver<Option<Error>> {
        self.0.refusal()
    }
}

pub fn host_key_lease_opener(
    store: Arc<store::SqlStore>,
    profile_root: std::path::PathBuf,
    injected_credentials: workspace_runtime::agent_run_credential::InjectedCredentials,
) -> agents::HostKeyLeaseOpener {
    Arc::new(move |account: AccountId, run: AgentRunId| {
        let gateway = ProviderSessionGateway::configured(Arc::clone(&store))
            .with_profile_root(profile_root.clone())
            .with_injected_credentials(injected_credentials.clone());
        Box::pin(async move {
            let address = HostKeyAddress::open(gateway, account, run).await?;
            Ok(Box::new(HostKeyLeaseAdapter(address)) as Box<dyn agents::HostKeyLease>)
        })
    })
}

async fn listen(
    listener: TcpListener,
    state: Arc<AddressState>,
    mut stopping: watch::Receiver<bool>,
) -> Result<()> {
    let headers: PendingHeaders = Arc::new(Mutex::new(VecDeque::new()));
    let authenticated = Arc::new(Semaphore::new(MAX_AUTHENTICATED_REQUESTS));
    let mut connections = JoinSet::new();
    let result = loop {
        tokio::select! {
            changed = stopping.changed() => {
                break changed.map_err(|_| denied());
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept() => {
                let (socket, _) = match accepted {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        if temporary_accept_error(&error) {
                            tokio::select! {
                                changed = stopping.changed() => {
                                    break changed.map_err(|_| denied());
                                }
                                () = tokio::time::sleep(ACCEPT_RETRY_PAUSE) => {}
                            }
                            continue;
                        }
                        break Err(io_failure(&error));
                    }
                };
                let mut pending = headers.lock().map_err(|_| denied())?;
                pending.retain(|connection| !connection.is_finished());
                if pending.len() == MAX_PENDING_HEADERS {
                    pending.pop_front().ok_or_else(denied)?.abort();
                }
                pending.push_back(connections.spawn(serve(
                    socket,
                    Arc::clone(&state),
                    Arc::clone(&headers),
                    Arc::clone(&authenticated),
                )));
            }
        }
    };
    drop(listener);
    state.revoked.send_replace(true);
    connections.abort_all();
    while connections.join_next().await.is_some() {}
    result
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
    socket: TcpStream,
    state: Arc<AddressState>,
    headers: PendingHeaders,
    slots: Arc<Semaphore>,
) -> Result<()> {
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
    let connection_id = tokio::task::try_id().ok_or_else(denied)?;
    let service = service_fn(move |request| {
        let state = Arc::clone(&state);
        let headers = Arc::clone(&headers);
        let progress = progress.clone();
        let slots = Arc::clone(&slots);
        async move {
            let authenticated = {
                let mut pending = match headers.lock() {
                    Ok(pending) => pending,
                    Err(_) => return Ok::<_, Infallible>(refusal_response(&denied(), false)),
                };
                let authenticated = authenticates(&request, &state);
                pending.retain(|connection| connection.id() != connection_id);
                authenticated
            };
            let mut revoked = state.revoked.subscribe();
            let response = tokio::select! {
                biased;
                _ = revoked.wait_for(|revoked| *revoked) => Err(denied()),
                response = respond(request, &state, progress.clone(), authenticated, slots) => response,
            };
            progress.send_replace(());
            Ok::<_, Infallible>(match response {
                Ok(response) => response,
                Err(error) => refusal_response(&error, authenticated),
            })
        }
    });
    let connection = http1::Builder::new()
        .keep_alive(false)
        .max_headers(MAX_HTTP_HEADERS)
        .max_buf_size(MAX_HEADER_BYTES)
        .timer(TokioTimer::new())
        .header_read_timeout(CLIENT_TIMEOUT)
        .serve_connection(TokioIo::new(socket), service);
    tokio::select! {
        result = connection => result.map_err(|_| denied()),
        result = inactivity => result,
    }
}

async fn respond(
    request: Request<Incoming>,
    state: &Arc<AddressState>,
    progress: tokio::sync::watch::Sender<()>,
    authenticated: bool,
    slots: Arc<Semaphore>,
) -> Result<Response<Body>> {
    let headers = request.headers();
    if !authenticated {
        return Err(denied());
    }
    state.require_active()?;
    if request.version() != hyper::Version::HTTP_11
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
    if headers.values().any(|value| value.len() > MAX_GUEST_HEADER_VALUE_BYTES) {
        return Err(denied());
    }
    let permit = slots.acquire_owned().await.map_err(|_| denied())?;
    state.require_active()?;
    let (account, _, credentials) =
        state.gateway.host_key_configuration().inspect_err(|error| state.record(error))?;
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
    let declared = match (&method, length) {
        (GatewayEgressMethod::Post, Some(length)) if length <= MAX_EGRESS_BODY_BYTES => length,
        (GatewayEgressMethod::Get, None | Some(0)) => 0,
        _ => return Err(denied()),
    };
    let size = u32::try_from(declared.div_ceil(BYTES_PER_MIB)).map_err(|_| denied())?;
    let _held = state.bodies.acquire_many(size).await.map_err(|_| denied())?;
    let body =
        tokio::time::timeout(CLIENT_TIMEOUT, Limited::new(request.into_body(), declared).collect())
            .await
            .map_err(|_| denied())?
            .map_err(|_| denied())?
            .to_bytes()
            .to_vec();
    state.require_active()?;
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
        .await
        .inspect_err(|error| state.record(error))?;
    let reply = outcome
        .response
        .map_err(|error| {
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
        })
        .inspect_err(|error| state.record(error))?;
    let (body, events) = match reply.body {
        GatewayEgressBody::Complete(bytes) if bytes.len() <= MAX_RESPONSE_BYTES => {
            (full(bytes), false)
        }
        GatewayEgressBody::Streaming(receiver) => {
            (stream_body(receiver, progress, state.revoked.subscribe()), true)
        }
        GatewayEgressBody::Chunked(receiver) => {
            (stream_body(receiver, progress, state.revoked.subscribe()), false)
        }
        GatewayEgressBody::Complete(_) => return Err(denied()),
        GatewayEgressBody::WebSocket { .. } | GatewayEgressBody::Tunnel { .. } => {
            return Err(denied());
        }
    };
    let stream_state = Arc::clone(state);
    let body = body
        .map_err(move |error| {
            stream_state.record(&error);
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
    revoked: watch::Receiver<bool>,
) -> Body {
    let chunks = stream::try_unfold(
        (receiver, progress, 0_usize, revoked),
        move |(mut receiver, progress, total, mut revoked)| async move {
            let chunk = tokio::select! {
                biased;
                _ = revoked.wait_for(|revoked| *revoked) => return Err(denied()),
                chunk = receiver.recv() => chunk.ok_or_else(denied)??,
            };
            match chunk {
                Some(bytes) => {
                    let total = total
                        .checked_add(bytes.len())
                        .filter(|total| *total <= MAX_RESPONSE_BYTES)
                        .ok_or_else(denied)?;
                    if bytes.is_empty() {
                        return Err(denied());
                    }
                    progress.send_replace(());
                    Ok(Some((
                        Frame::data(Bytes::from(bytes)),
                        (receiver, progress, total, revoked),
                    )))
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
    let (status, kind) = match error {
        Error::ModelKeyRefused {
            reason:
                ModelKeyRefusal::SpendingLimit
                | ModelKeyRefusal::NoCredit
                | ModelKeyRefusal::RateLimited,
        } => (StatusCode::TOO_MANY_REQUESTS, RATE_LIMIT_ERROR),
        Error::ModelKeyMissing
        | Error::ModelKeyInvalid
        | Error::ModelKeyRefused { reason: ModelKeyRefusal::InvalidKey } => {
            (StatusCode::UNAUTHORIZED, AUTHENTICATION_ERROR)
        }
        Error::ModelKeyRefused { reason: ModelKeyRefusal::Unreachable } => {
            (StatusCode::SERVICE_UNAVAILABLE, API_ERROR)
        }
        Error::OpenAiKeysDisabled
        | Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable }
        | Error::ModelKeyRefused { .. }
        | Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDenied,
        } => (StatusCode::FORBIDDEN, PERMISSION_ERROR),
        _ => (StatusCode::SERVICE_UNAVAILABLE, API_ERROR),
    };
    let public_error = if status == StatusCode::SERVICE_UNAVAILABLE {
        Error::ModelKeyRefused { reason: ModelKeyRefusal::Unreachable }
    } else {
        error.clone()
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

fn io_failure(error: &std::io::Error) -> Error {
    let mut cause =
        HostFailureCause::new(HostOperation::Egress, MicroVmStage::Egress, HostPredicate::Open);
    cause.source = HostFailureSource::Io;
    cause.os_error = error.raw_os_error();
    Error::MicroVmHostRejected { cause: Box::new(cause) }
}

fn join_failure(error: &JoinError) -> Error {
    let mut cause = HostFailureCause::new(
        HostOperation::EgressJoin,
        MicroVmStage::Egress,
        HostPredicate::TaskCompleted,
    );
    cause.source = if error.is_cancelled() {
        HostFailureSource::TaskCancelled
    } else {
        HostFailureSource::TaskPanicked
    };
    Error::MicroVmHostRejected { cause: Box::new(cause) }
}

fn address_unavailable() -> Error {
    Error::ModelKeyRefused { reason: ModelKeyRefusal::LocalAddressUnavailable }
}
