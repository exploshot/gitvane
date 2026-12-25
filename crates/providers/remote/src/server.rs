use shared_types::remote_protocol::{
    MAX_CHUNKED_REQUEST_WIRE_BYTES, REQUEST_CHUNK_CONTINUATION, REQUEST_CHUNK_FINAL, RpcMethod,
    RpcOperation,
};
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

const WORKTREE_OCCUPIED: &str = "Worktree is occupied by an agent lease";
const GIT_COMMAND_FAILED: &str = "Git command failed";
const GIT_EXIT_STREAM_CAP_BYTES: usize = 64 * 1024;
const GIT_EXIT_ENVELOPE_RESERVE_BYTES: usize = 896;
const JSON_ESCAPE_EXPANSION: usize = 6;
const GIT_EXIT_STREAM_COUNT: usize = 2;

use crate::events::{
    CLONE_PROGRESS_STREAM_CLOSED, CloneProgressReceiver, InvalidationReceiver, PendingInvalidation,
    WORKER_OUTPUT_STREAM_CLOSED, WorkerFrameReceiver, clone_refusal,
};
use futures_util::{FutureExt, SinkExt, StreamExt, future::BoxFuture};
use serde::{Serialize, de::DeserializeOwned};
use shared_errors::{Error, ErrorClass, MessageAudience, RemoteCloneRefusal, Result};
use shared_types::remote_catalog::{CatalogMethod, RepositoryGrants};
use shared_types::remote_clone::MAX_CLONE_PROGRESS_BYTES;
use shared_types::remote_codec::{
    ProtocolBinding, RequestReplayGuard, RequestTransferBudget, decode_hello_unchecked,
    encode_version_refusal, encode_welcome,
};
use shared_types::remote_events::{InvalidationOrder, RepositoryInvalidation};
use shared_types::remote_leases::RemoteOccupiedRefusal;
use shared_types::remote_protocol::{
    ClientMessage, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGitExit,
    RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure,
    RpcFailureCode, RpcRequest, RpcResponse, RpcSuccess, RpcTypedFailure, ServerWelcome,
};
use shared_types::remote_workers::WORKER_OUTPUT_FOREIGN_SESSION;
use tokio::net::UnixStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, timeout, timeout_at};
use tokio_tungstenite::accept_hdr_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::error::{Error as WebSocketError, ProtocolError};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::connection::{
    self, AuthSecret, Cancellation, ENDPOINT, HANDSHAKE_TIMEOUT, Heartbeat, HeartbeatTick,
    REQUEST_BUFFER_COPIES, Socket, TICK, TransportLimits, send, transport,
};
use crate::host_paths::HostPaths;

const READ_CANCELLATION_GRACE: Duration = Duration::from_millis(250);
#[derive(Default)]
struct RequestChunks {
    decoded_budget: RequestTransferBudget,
    bytes: Vec<u8>,
    permit: Option<OwnedSemaphorePermit>,
    started: Option<Instant>,
}

impl RequestChunks {
    fn accept(
        &mut self,
        frame: &[u8],
        limit: usize,
        budget: &Arc<Semaphore>,
    ) -> Result<Option<(Vec<u8>, OwnedSemaphorePermit)>> {
        let Some((&kind, payload)) = frame.split_first() else {
            return Err(transport("empty request chunk"));
        };
        if frame.len() > limit
            || payload.is_empty()
            || payload.len() > MAX_CHUNKED_REQUEST_WIRE_BYTES - self.bytes.len()
        {
            return Err(transport("request chunk exceeds limit"));
        }
        if self.started.is_none() {
            if kind != REQUEST_CHUNK_CONTINUATION {
                return Err(transport("request chunk has no start"));
            }
            self.started = Some(Instant::now());
        }
        if kind != REQUEST_CHUNK_CONTINUATION && kind != REQUEST_CHUNK_FINAL {
            return Err(transport("invalid request chunk marker"));
        }
        self.decoded_budget.accept(payload)?;
        let reservation = payload
            .len()
            .checked_mul(REQUEST_BUFFER_COPIES)
            .and_then(|bytes| u32::try_from(bytes).ok())
            .ok_or_else(|| transport("request chunk byte reservation overflows"))?;
        let permit = Arc::clone(budget)
            .try_acquire_many_owned(reservation)
            .map_err(|_| transport("request chunk byte capacity exhausted"))?;
        match &mut self.permit {
            Some(held) => held.merge(permit),
            None => self.permit = Some(permit),
        }
        self.bytes.extend_from_slice(payload);
        match kind {
            REQUEST_CHUNK_CONTINUATION => Ok(None),
            REQUEST_CHUNK_FINAL => {
                self.started = None;
                self.decoded_budget = RequestTransferBudget::default();
                let permit =
                    self.permit.take().ok_or_else(|| transport("request chunk permit missing"))?;
                Ok(Some((std::mem::take(&mut self.bytes), permit)))
            }
            _ => Err(transport("invalid request chunk marker")),
        }
    }
}

struct AuthenticateUpgrade {
    secret: AuthSecret,
}
impl tokio_tungstenite::tungstenite::handshake::server::Callback for AuthenticateUpgrade {
    fn on_request(
        self,
        request: &Request,
        response: Response,
    ) -> std::result::Result<Response, ErrorResponse> {
        let headers = request.headers().get_all("authorization");
        let allowed = headers.iter().count() == 1
            && headers.iter().next().is_some_and(|header| self.secret.matches(header.as_bytes()))
            && !request.headers().contains_key("origin")
            && request.uri().path() == ENDPOINT
            && request.uri().query().is_none();
        if allowed {
            Ok(response)
        } else {
            let mut refusal = ErrorResponse::new(Some("Remote authentication refused".to_owned()));
            *refusal.status_mut() = StatusCode::UNAUTHORIZED;
            Err(refusal)
        }
    }
}

pub trait ReadHandler: Send + Sync + 'static {
    type Operation: shared_types::remote_protocol::RpcOperation
        + Clone
        + DeserializeOwned
        + Send
        + 'static;
    type Output: Serialize + Send + 'static;

    fn session_opened(&self, welcome: &ServerWelcome) -> Result<()>;
    fn repository_grants(&self, _welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        Ok(None)
    }
    fn take_invalidations(&self, _welcome: &ServerWelcome) -> Result<Option<InvalidationReceiver>> {
        Ok(None)
    }
    fn take_clone_progress(
        &self,
        _welcome: &ServerWelcome,
    ) -> Result<Option<CloneProgressReceiver>> {
        Ok(None)
    }
    fn take_worker_output(&self, _welcome: &ServerWelcome) -> Result<Option<WorkerFrameReceiver>> {
        Ok(None)
    }
    fn response_delivered(
        &self,
        _session: &RemoteSessionId,
        _id: RequestId,
        _delivered: bool,
    ) -> Result<()> {
        Ok(())
    }
    fn session_closed(&self, session: &RemoteSessionId);
    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId>;
    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool;
    fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> impl Future<Output = Result<Self::Output>> + Send;
}

pub struct RemoteServer<H> {
    handler: Arc<H>,
    secret: AuthSecret,
    incarnation: RemoteIncarnationId,
    version: ProtocolText,
    limits: TransportLimits,
    connections: Arc<Semaphore>,
    slots: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
}

struct SessionLease<H: ReadHandler> {
    handler: Arc<H>,
    session: RemoteSessionId,
}

impl<H: ReadHandler> Drop for SessionLease<H> {
    fn drop(&mut self) {
        self.handler.session_closed(&self.session);
    }
}

struct Completion {
    id: RequestId,
    response: Result<Vec<u8>>,
    _slot: OwnedSemaphorePermit,
    _bytes: OwnedSemaphorePermit,
}

#[derive(Default)]
struct ActiveRequests(BTreeMap<RequestId, ActiveRequest>);

impl Drop for ActiveRequests {
    fn drop(&mut self) {
        for request in self.0.values() {
            request.cancellation.request();
            if request.is_read {
                request.task.abort();
            }
        }
    }
}

struct ActiveRequest {
    cancellation: Cancellation,
    deadline: Instant,
    cancelled_at: Option<Instant>,
    is_read: bool,
    task: JoinHandle<Result<()>>,
}

impl ActiveRequests {
    fn request_cancellation(request: &mut ActiveRequest, now: Instant) {
        request.cancellation.request();
        if request.cancelled_at.is_none() {
            request.cancelled_at = Some(now);
        }
    }

    async fn cancel_and_reap(&mut self) -> Result<()> {
        let now = Instant::now();
        let deadline = now + READ_CANCELLATION_GRACE;
        for request in self.0.values_mut() {
            Self::request_cancellation(request, now);
        }
        while let Some((_, mut request)) = self.0.pop_first() {
            if !request.is_read {
                continue;
            }
            let cancelled_at = match request.cancelled_at {
                Some(cancelled_at) => cancelled_at,
                None => return Err(transport("read cancellation state is missing")),
            };
            let request_deadline = (cancelled_at + READ_CANCELLATION_GRACE).min(deadline);
            let remaining = request_deadline.saturating_duration_since(Instant::now());
            match timeout(remaining, &mut request.task).await {
                Ok(Ok(result)) => result?,
                Ok(Err(error)) if error.is_cancelled() => {}
                Ok(Err(_)) => return Err(transport("read handler task failed")),
                Err(_) => {
                    request.task.abort();
                    match request.task.await {
                        Err(error) if error.is_cancelled() => {}
                        Err(_) => return Err(transport("read handler task failed")),
                        Ok(result) => result?,
                    }
                }
            }
        }
        Ok(())
    }
}

impl<H: ReadHandler> RemoteServer<H> {
    pub fn new(
        handler: H,
        secret: AuthSecret,
        incarnation: RemoteIncarnationId,
        version: ProtocolText,
        limits: TransportLimits,
    ) -> Result<Self> {
        limits.validate()?;
        Ok(Self {
            handler: Arc::new(handler),
            secret,
            incarnation,
            version,
            connections: Arc::new(Semaphore::new(limits.pending)),
            slots: Arc::new(Semaphore::new(limits.pending)),
            bytes: Arc::new(Semaphore::new(limits.buffered_bytes)),
            limits,
        })
    }

    pub async fn serve_private_stream(&self, stream: UnixStream) -> Result<()> {
        let _connection = Arc::clone(&self.connections)
            .try_acquire_owned()
            .map_err(|_| transport("connection capacity exhausted"))?;
        connection::check_peer(&stream)?;
        let callback = AuthenticateUpgrade { secret: self.secret.clone() };
        let mut socket = timeout(
            HANDSHAKE_TIMEOUT,
            accept_hdr_async_with_config(
                stream,
                callback,
                Some(connection::config(self.limits.request_bytes)),
            ),
        )
        .await
        .map_err(|_| transport("HTTP handshake timed out"))?
        .map_err(|error| {
            connection::socket_failure(error, "HTTP authentication or upgrade failed")
        })?;
        let hello = decode_hello_unchecked(&connection::text(&mut socket).await?)?;
        if hello.protocol_version != REMOTE_PROTOCOL_VERSION {
            send(
                &mut socket,
                connection::message(encode_version_refusal(hello.protocol_version)?)?,
            )
            .await?;
            send(&mut socket, Message::Close(None)).await?;
            return Err(Error::RemoteProtocolVersionMismatch {
                server_version: REMOTE_PROTOCOL_VERSION,
                client_version: hello.protocol_version,
            });
        }
        let session_text = AuthSecret::generate()?.identifier();
        let welcome = ServerWelcome {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: hello.client_nonce.clone(),
            session_id: RemoteSessionId::try_from(session_text.to_owned())?,
            incarnation: self.incarnation.clone(),
            daemon_version: self.version.clone(),
            request_bytes: self.limits.request_bytes,
            response_bytes: self.limits.response_bytes,
        };
        let binding = ProtocolBinding::from_welcome(&hello, &welcome)?;
        self.handler.session_opened(&welcome)?;
        let _session = SessionLease {
            handler: Arc::clone(&self.handler),
            session: welcome.session_id.clone(),
        };
        async {
            send(&mut socket, connection::message(encode_welcome(&welcome, &hello)?)?).await?;
            let catalog = match self.handler.repository_grants(&welcome)? {
                Some(catalog) => catalog,
                None => RepositoryGrants {
                    jsonrpc: JsonRpcVersion::V2,
                    protocol_version: REMOTE_PROTOCOL_VERSION,
                    method: CatalogMethod::RepositoryGrants,
                    session_id: welcome.session_id.clone(),
                    incarnation: welcome.incarnation.clone(),
                    host_grant_id: RemoteGrantId::try_from(AuthSecret::generate()?.identifier())?,
                    repositories: Vec::new(),
                },
            };
            catalog.validate()?;
            if catalog.session_id != welcome.session_id
                || catalog.incarnation != welcome.incarnation
            {
                return Err(transport("catalog belongs to another session"));
            }
            send(
                &mut socket,
                connection::message(
                    serde_json::to_vec(&catalog)
                        .map_err(|_| transport("catalog encoding failed"))?,
                )?,
            )
            .await?;
            let events = self.handler.take_invalidations(&welcome)?;
            let progress = self.handler.take_clone_progress(&welcome)?;
            let workers = self.handler.take_worker_output(&welcome)?;
            self.drive(
                socket,
                binding,
                welcome.clone(),
                hello.client_version.clone(),
                catalog,
                Streams { events, progress, workers },
            )
            .await
        }
        .await
    }

    async fn drive(
        &self,
        mut socket: Socket,
        binding: ProtocolBinding,
        welcome: ServerWelcome,
        client_version: ProtocolText,
        catalog: RepositoryGrants,
        streams: Streams,
    ) -> Result<()> {
        let host_paths = Arc::new(tokio::sync::Mutex::new(HostPaths::from_catalog(&catalog)?));
        type Validated = (RepositoryInvalidation, Arc<dyn Fn() -> Result<()> + Send + Sync>);
        type Validation = (RemoteGrantId, Result<Validated>);
        let Streams { events, progress, workers } = streams;
        let event_failure = match &events {
            Some(events) => events.discontinuity.clone(),
            None => Cancellation::default(),
        };
        let mut event_receiver = events;
        let mut progress_receiver = progress;
        let mut worker_receiver = workers;
        let mut validating: Option<BoxFuture<'static, Validation>> = None;
        let mut event_order = InvalidationOrder::default();
        let mut replay = RequestReplayGuard::new(binding.clone());
        let mut chunks = RequestChunks::default();
        let (completed, mut completions) = mpsc::channel::<Completion>(self.limits.pending);
        let mut active = ActiveRequests::default();
        let mut heartbeat = Heartbeat::new();
        let mut tick = tokio::time::interval(TICK);
        let result = async {
            loop {
                tokio::select! {
                    _ = event_failure.cancelled() => {
                        let Some(events) = event_receiver.as_mut() else { return Err(transport("invalidation stream closed")); };
                        validating = None;
                        forget_revoked(&mut event_order, events, None)?;
                        for event in events.rearm(&welcome, &catalog.repositories)? {
                            event_order.accept(&event, &welcome.session_id, &welcome.incarnation)?;
                            let bytes = serde_json::to_vec(&event).map_err(|_| transport("invalidation encoding failed"))?;
                            send(&mut socket, connection::message(bytes)?).await?;
                        }
                    }
                    event = async { match &mut event_receiver { Some(events) => events.recv().await, None => std::future::pending().await } }, if validating.is_none() => {
                        let PendingInvalidation { event, validate, checkpoint } = event?.ok_or_else(|| transport("invalidation stream closed"))?;
                        let grant_id = event.grant_id.clone();
                        validating = Some(Box::pin(async move {
                            let validated = match timeout(HANDSHAKE_TIMEOUT, validate).await {
                                Ok(Ok(())) => Ok((event, checkpoint)),
                                Ok(Err(error)) => Err(error),
                                Err(_) => Err(transport("invalidation grant validation timed out")),
                            };
                            (grant_id, validated)
                        }));
                    }
                    (grant_id, validated) = async { match &mut validating { Some(future) => future.await, None => std::future::pending().await } } => {
                        validating = None;
                        let events = event_receiver.as_ref().ok_or_else(|| transport("invalidation stream closed"))?;
                        if events.discontinuity_pending()? {
                            continue;
                        }
                        let (event, checkpoint) = match validated {
                            Ok(validated) => validated,
                            Err(_) if events.grant_revoked(&grant_id)? => continue,
                            Err(error) => return Err(error),
                        };
                        match checkpoint() {
                            Ok(()) => {}
                            Err(_) if events.grant_revoked(&grant_id)? => continue,
                            Err(error) => return Err(error),
                        }
                        if events.discontinuity_pending()? {
                            continue;
                        }
                        if forget_revoked(&mut event_order, events, Some(&grant_id))? {
                            continue;
                        }
                        event_order.accept(&event, &welcome.session_id, &welcome.incarnation)?;
                        let bytes = serde_json::to_vec(&event).map_err(|_| transport("invalidation encoding failed"))?;
                        send(&mut socket, connection::message(bytes)?).await?;
                    }
                    progress = async { match &mut progress_receiver { Some(progress) => progress.receiver.recv().await, None => std::future::pending().await } } => {
                        let progress = progress.ok_or_else(|| transport(CLONE_PROGRESS_STREAM_CLOSED))?;
                        progress.validate()?;
                        if progress.session_id != welcome.session_id || progress.incarnation != welcome.incarnation {
                            return Err(clone_refusal(RemoteCloneRefusal::InvalidFrame));
                        }
                        let bytes = serde_json::to_vec(&progress).map_err(|_| clone_refusal(RemoteCloneRefusal::InvalidFrame))?;
                        if bytes.len() > MAX_CLONE_PROGRESS_BYTES {
                            return Err(clone_refusal(RemoteCloneRefusal::InvalidFrame));
                        }
                        send(&mut socket, connection::message(bytes)?).await?;
                    }
                    output = async { match &mut worker_receiver { Some(workers) => workers.receiver.recv().await, None => std::future::pending().await } } => {
                        let output = output.ok_or_else(|| transport(WORKER_OUTPUT_STREAM_CLOSED))?;
                        if output.frame.session_id() != &welcome.session_id || output.frame.incarnation() != &welcome.incarnation {
                            return Err(transport(WORKER_OUTPUT_FOREIGN_SESSION));
                        }
                        send(&mut socket, connection::message(output.frame.encode()?)?).await?;
                        output.written();
                    }
                    frame = socket.next() => {
                        let message = match frame {
                            Some(Ok(Message::Text(text))) => {
                                if chunks.started.is_some() { return Err(transport("request chunks interrupted")); }
                                if text.len() > self.limits.request_bytes { return Err(transport("request frame exceeds limit")); }
                                let message: ClientMessage<H::Operation> = serde_json::from_str(&text).map_err(|_| transport("invalid client message"))?;
                                Some((message, text.len(), None))
                            }
                            Some(Ok(Message::Binary(frame))) => {
                                match chunks.accept(&frame, self.limits.request_bytes, &self.bytes)? {
                                    Some((bytes, permit)) => {
                                        let request = binding.decode_transfer_request(&bytes)?;
                                        Some((ClientMessage::Request(request), bytes.len(), Some(permit)))
                                    }
                                    None => None,
                                }
                            }
                            Some(Ok(Message::Ping(_))) => { timeout(HANDSHAKE_TIMEOUT, socket.flush()).await.map_err(|_| Error::RemotePeerClosed)?.map_err(|error| connection::socket_failure(error, "pong write failed"))?; None }
                            Some(Ok(Message::Pong(payload))) => { heartbeat.pong(&payload)?; None }
                            Some(Ok(Message::Close(_)))
                            | Some(Err(WebSocketError::ConnectionClosed))
                            | Some(Err(WebSocketError::Protocol(ProtocolError::ResetWithoutClosingHandshake)))
                            | None => return Ok(()),
                            Some(Err(WebSocketError::Io(error)))
                                if matches!(
                                    error.kind(),
                                    std::io::ErrorKind::ConnectionReset
                                        | std::io::ErrorKind::ConnectionAborted
                                        | std::io::ErrorKind::BrokenPipe
                                        | std::io::ErrorKind::UnexpectedEof
                                ) => return Ok(()),
                            Some(Err(WebSocketError::Capacity(_))) => {
                                return Err(transport("request frame exceeds limit"));
                            }
                            _ => return Err(transport("unsupported or failed WebSocket frame")),
                        };
                        if let Some((message, request_size, chunk_permit)) = message {
                                match message {
                                    ClientMessage::Cancel(cancel) => {
                                        binding.validate_cancel(&cancel)?;
                                        if let Some(request) = active.0.get_mut(&cancel.request_id) {
                                            ActiveRequests::request_cancellation(request, Instant::now());
                                        }

                                    }
                                    ClientMessage::Request(request) => {
                                        if request.method != request.params.method() {
                                            return Err(transport("method does not match registered operation"));
                                        }
                                        let grant = match self.handler.resolve_grant(&request) {
                                            Ok(grant) => grant,
                                            Err(error) => {
                                                drop(chunk_permit);
                                                let response: RpcResponse<H::Output> = RpcResponse::Failure(RpcErrorResponse {
                                                    jsonrpc: JsonRpcVersion::V2, protocol_version: request.protocol_version,
                                                    session_id: request.session_id.clone(), incarnation: request.incarnation.clone(),
                                                    id: request.id, grant_id: request.grant_id.clone(),
                                                    error: RpcFailure {
                                                        code: RpcFailureCode::Unauthorized,
                                                        message: ProtocolText::from_diagnostic(&error.user_message(MessageAudience::Remote))?,
                                                        data: None,
                                                        git_exit: None,
                                                        typed: None,
                                                    },
                                                });
                                                send(&mut socket, connection::message(binding.encode_response(&response, &request)?)?).await?;
                                                continue;
                                            }
                                        };
                                        replay.accept(&request, &grant)?;
                                        let reserved_response = self.limits.reserved_response_bytes(&request.params);
                                        let reservation = if chunk_permit.is_none() {
                                            request_size * REQUEST_BUFFER_COPIES + reserved_response
                                        } else {
                                            reserved_response
                                        };
                                        let capacity = (|| {
                                            let slot = Arc::clone(&self.slots).try_acquire_owned().map_err(|_| transport("remote read capacity exhausted"))?;
                                            let bytes = Arc::clone(&self.bytes).try_acquire_many_owned(reservation as u32).map_err(|_| transport("remote read byte capacity exhausted"))?;
                                            Ok::<_, shared_errors::Error>((slot, bytes))
                                        })();
                                        let (slot, byte_permit) = match capacity {
                                            Ok(permits) => permits,
                                            Err(_) => {
                                                drop(chunk_permit);
                                                let response: RpcResponse<H::Output> = RpcResponse::Failure(RpcErrorResponse {
                                                    jsonrpc: JsonRpcVersion::V2, protocol_version: request.protocol_version,
                                                    session_id: request.session_id.clone(), incarnation: request.incarnation.clone(),
                                                    id: request.id, grant_id: request.grant_id.clone(),
                                                    error: failure(request.method, Error::RemoteRequestCapacityBusy, self.limits.response_bytes, &*host_paths.lock().await)?,
                                                });
                                                send(&mut socket, connection::message(binding.encode_response(&response, &request)?)?).await?;
                                                continue;
                                            }
                                        };
                                        let mut bytes = byte_permit;
                                        if let Some(permit) = chunk_permit {
                                            bytes.merge(permit);
                                        }
                                        let cancellation = Cancellation::default();
                                        let active_cancellation = cancellation.clone();
                                        let request_id = request.id;
                                        let is_read = request.method == RpcMethod::RepositoryRead;
                                        let deadline = Instant::now() + self.limits.request_timeout;
                                        let mutation_deadline = deadline + self.limits.request_timeout;
                                        let handler = Arc::clone(&self.handler);
                                        let codec = binding.clone();
                                        let response_bytes = self.limits.response_bytes;
                                        let completed = completed.clone();
                                        let client_version = client_version.clone();
                                        let task_host_paths = Arc::clone(&host_paths);
                                        let daemon_version = welcome.daemon_version.clone();
                                        let task_welcome = welcome.clone();
                                        let task = tokio::spawn(async move {
                                            let id = request.id;
                                            let execution = std::panic::AssertUnwindSafe(Box::pin(handler.execute(request.clone(), cancellation))).catch_unwind();
                                            let output = if is_read {
                                                execution.await.map_err(|_| transport("remote read handler failed"))
                                            } else {
                                                timeout_at(mutation_deadline, execution).await
                                                    .map_err(|_| transport("remote mutation handler timed out"))
                                                    .and_then(|result| result.map_err(|_| transport("remote mutation handler failed")))
                                            }.and_then(|value| value);
                                            let response = match output {
                                                Ok(output) if handler.matches_result(&request.params, &output) => RpcResponse::Success(RpcSuccess {
                                                    jsonrpc: JsonRpcVersion::V2, protocol_version: request.protocol_version,
                                                    session_id: request.session_id.clone(), incarnation: request.incarnation.clone(),
                                                    id, grant_id: request.grant_id.clone(), result: output,
                                                }),
                                                Ok(_) => {
                                                    let completion = Completion { id, response: Err(transport("read result operation mismatch")), _slot: slot, _bytes: bytes };
                                                    return completed.send(completion).await.map_err(|_| transport("session closed before read completion"));
                                                }
                                                Err(error) => {
                                                    let mut paths = task_host_paths.lock().await;
                                                    let refreshed = handler.repository_grants(&task_welcome).and_then(|current| match current {
                                                        Some(catalog) => paths.refresh(&catalog),
                                                        None => Ok(()),
                                                    });
                                                    if let Err(refusal) = refreshed {
                                                        let completion = Completion { id, response: Err(refusal), _slot: slot, _bytes: bytes };
                                                        return completed.send(completion).await.map_err(|_| transport("session closed before read completion"));
                                                    }
                                                    RpcResponse::Failure(RpcErrorResponse {
                                                        jsonrpc: JsonRpcVersion::V2, protocol_version: request.protocol_version,
                                                        session_id: request.session_id.clone(), incarnation: request.incarnation.clone(),
                                                        id, grant_id: request.grant_id.clone(),
                                                        error: failure(request.method, workspace_runtime::database_compatibility::daemon_database_error(error, &client_version, &daemon_version), response_bytes, &paths)?,
                                                    })
                                                }
                                            };
                                            let response = codec.encode_response(&response, &request);
                                            completed.send(Completion { id, response, _slot: slot, _bytes: bytes }).await.map_err(|_| transport("session closed before read completion"))
                                        });
                                        active.0.insert(request_id, ActiveRequest {
                                            cancellation: active_cancellation,
                                            deadline,
                                            cancelled_at: None,
                                            is_read,
                                            task,
                                        });
                                    }
                                }
                        }
                    }
                    completion = completions.recv() => {
                        let completion = completion.ok_or_else(|| transport("completion channel closed"))?;
                        if let Some(request) = active.0.remove(&completion.id) {
                            request.task.await.map_err(|_| transport("read handler task failed"))??;
                        }
                        let delivered = async { send(&mut socket, connection::message(completion.response?)?).await }.await;
                        self.handler.response_delivered(&welcome.session_id, completion.id, delivered.is_ok())?;
                        delivered?;
                    }
                    _ = tick.tick() => {
                        let now = Instant::now();
                        if chunks.started.is_some_and(|started| now.duration_since(started) >= self.limits.request_timeout) {
                            return Err(transport("request chunks timed out"));
                        }
                        for request in active.0.values_mut() {
                            if now >= request.deadline {
                                ActiveRequests::request_cancellation(request, now);
                            }
                        }
                        let expired = active.0.iter()
                            .filter_map(|(id, request)| request.is_read.then_some(request).and_then(|request| request.cancelled_at)
                                .filter(|cancelled_at| now.duration_since(*cancelled_at) >= READ_CANCELLATION_GRACE)
                                .map(|_| *id))
                            .collect::<Vec<_>>();
                        for id in expired {
                            if let Some(request) = active.0.remove(&id) {
                                request.task.abort();
                                match request.task.await {
                                    Err(error) if error.is_cancelled() => {}
                                    Err(_) => return Err(transport("read handler task failed")),
                                    Ok(result) => result?,
                                }
                            }
                        }
                        if let HeartbeatTick::PongTimedOut = heartbeat.tick(&mut socket).await? {
                            return Err(Error::RemotePeerClosed);
                        }
                    }
                }
            }
        }.await;
        active.cancel_and_reap().await?;
        result
    }
}

struct Streams {
    events: Option<InvalidationReceiver>,
    progress: Option<CloneProgressReceiver>,
    workers: Option<WorkerFrameReceiver>,
}

const HOST_CREDENTIAL_UNAVAILABLE: &str = "Remote host credentials are unavailable";

fn truncated_git_output(value: &str, limit: usize) -> (String, bool) {
    let mut end = value.len().min(limit);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    (value[..end].to_owned(), end < value.len())
}

fn redacted_git_output(value: &str, cap: usize, host_paths: &HostPaths) -> (String, bool) {
    let margin = host_paths.longest_needle_bytes();
    let (window, precut) = truncated_git_output(value, cap.saturating_add(margin));
    let mut redacted = host_paths.redact(&window);
    if precut {
        redacted = truncated_git_output(&redacted, redacted.len().saturating_sub(margin)).0;
    }
    let (output, capped) = truncated_git_output(&redacted, cap);
    (output, precut || capped)
}

fn failure(
    method: RpcMethod,
    error: Error,
    response_bytes: usize,
    host_paths: &HostPaths,
) -> Result<RpcFailure> {
    if method == RpcMethod::RepositoryTransport
        && matches!(
            &error,
            Error::MissingCredential { .. }
                | Error::CredentialHelper { .. }
                | Error::AccountRefused { .. }
        )
    {
        return Ok(RpcFailure {
            code: RpcFailureCode::HostCredentialUnavailable,
            message: ProtocolText::try_from(HOST_CREDENTIAL_UNAVAILABLE.to_owned())?,
            data: None,
            git_exit: None,
            typed: None,
        });
    }
    if method == RpcMethod::RepositoryMutation
        && let Error::GitExit { exit_code, stdout, stderr, .. } = &error
    {
        let stream_cap = GIT_EXIT_STREAM_CAP_BYTES.min(
            response_bytes.saturating_sub(GIT_EXIT_ENVELOPE_RESERVE_BYTES)
                / (GIT_EXIT_STREAM_COUNT * JSON_ESCAPE_EXPANSION),
        );
        let (stdout, stdout_truncated) = redacted_git_output(stdout, stream_cap, host_paths);
        let (stderr, stderr_truncated) = redacted_git_output(stderr, stream_cap, host_paths);
        return Ok(RpcFailure {
            code: RpcFailureCode::GitExit,
            message: ProtocolText::try_from(GIT_COMMAND_FAILED.to_owned())?,
            data: None,
            git_exit: Some(RemoteGitExit {
                exit_code: *exit_code,
                stdout,
                stderr,
                stdout_truncated,
                stderr_truncated,
            }),
            typed: None,
        });
    }
    if method == RpcMethod::RepositoryMutation {
        let code = match &error {
            Error::RevertMainlineRequired { .. } => Some(RpcFailureCode::RevertMainlineRequired),
            Error::RevertMainlineInvalid { .. } => Some(RpcFailureCode::RevertMainlineInvalid),
            _ => None,
        };
        if let Some(code) = code {
            return Ok(RpcFailure {
                code,
                message: ProtocolText::try_from(error.to_string())?,
                data: None,
                git_exit: None,
                typed: None,
            });
        }
    }
    if let Error::WorktreeOccupiedByAgent { worktree_path, owner, task_id } = &error {
        let refusal = RemoteOccupiedRefusal {
            worktree: host_paths.relative_worktree(worktree_path),
            owner: owner.clone(),
            task_id: task_id.clone(),
        };
        if refusal.is_bounded() {
            return Ok(RpcFailure {
                code: RpcFailureCode::WorktreeOccupiedByAgent,
                message: ProtocolText::try_from(WORKTREE_OCCUPIED.to_owned())?,
                data: Some(refusal),
                git_exit: None,
                typed: None,
            });
        }
    }
    if matches!(
        method,
        RpcMethod::RepositoryMutation
            | RpcMethod::RepositoryLfsStore
            | RpcMethod::RepositoryJobCancel
            | RpcMethod::RepositoryTransport
            | RpcMethod::RepositoryConflictDispatch
    ) && !matches!(&error, Error::LfsDownload { .. })
        && matches!(error.class(), ErrorClass::Transport | ErrorClass::Internal)
    {
        return Ok(RpcFailure {
            code: RpcFailureCode::OutcomeUnknown,
            message: ProtocolText::from_diagnostic(&error.user_message(MessageAudience::Remote))?,
            data: None,
            typed: None,
            git_exit: None,
        });
    }
    let typed = RpcTypedFailure::from_error(&error)?;
    let message = ProtocolText::from_diagnostic(&error.user_message(MessageAudience::Remote))?;
    Ok(RpcFailure {
        code: RpcFailureCode::ExecutionFailed,
        message,
        data: None,
        typed: Some(Box::new(typed)),
        git_exit: None,
    })
}

fn forget_revoked(
    order: &mut InvalidationOrder,
    events: &InvalidationReceiver,
    probe: Option<&RemoteGrantId>,
) -> Result<bool> {
    let (drained, probed) = events.drain_revoked(probe)?;
    for grant_id in &drained {
        order.forget(grant_id);
    }
    Ok(probed)
}
