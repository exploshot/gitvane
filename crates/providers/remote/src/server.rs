use shared_types::remote_protocol::{RpcMethod, RpcOperation};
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
use shared_errors::{Error, ErrorClass, RemoteCloneRefusal, Result};
use shared_types::remote_catalog::{CatalogMethod, RepositoryGrants};
use shared_types::remote_clone::MAX_CLONE_PROGRESS_BYTES;
use shared_types::remote_codec::{
    ProtocolBinding, RequestReplayGuard, decode_hello, encode_welcome,
};
use shared_types::remote_events::{
    InvalidationKind, InvalidationMethod, InvalidationOrder, RepositoryInvalidation,
};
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
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::connection::{
    self, AuthSecret, Cancellation, ENDPOINT, HANDSHAKE_TIMEOUT, Heartbeat, Socket, TICK,
    TransportLimits, send, transport,
};

const READ_CANCELLATION_GRACE: Duration = Duration::from_millis(250);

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
    // Called after the response frame was written (or failed); output for a
    // launch must not be activated before this; see NGG-243.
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

fn resync_event(
    welcome: &ServerWelcome,
    grant_id: &RemoteGrantId,
    previous: Option<&RepositoryInvalidation>,
) -> Result<RepositoryInvalidation> {
    let (epoch, generation, sequence, timestamp) = match previous {
        Some(previous) => (
            previous.epoch,
            previous.generation,
            previous
                .sequence
                .value()
                .checked_add(1)
                .ok_or_else(|| transport("invalidation sequence exhausted"))?,
            previous
                .timestamp
                .value()
                .checked_add(1)
                .ok_or_else(|| transport("invalidation timestamp exhausted"))?,
        ),
        None => (RequestId::new(1)?, RequestId::new(1)?, 1, 1),
    };
    let event = RepositoryInvalidation {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: InvalidationMethod::RepositoryInvalidated,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        grant_id: grant_id.clone(),
        epoch,
        sequence: RequestId::new(sequence)?,
        generation,
        kind: InvalidationKind::ResyncRequired,
        head_oid: None,
        updated_refs: Vec::new(),
        dirty_worktrees: Vec::new(),
        timestamp: RequestId::new(timestamp)?,
    };
    event.validate()?;
    Ok(event)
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
        .map_err(|_| transport("HTTP authentication or upgrade failed"))?;
        let hello = decode_hello(&connection::text(&mut socket).await?)?;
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
        catalog: RepositoryGrants,
        streams: Streams,
    ) -> Result<()> {
        type Validated = (RepositoryInvalidation, Arc<dyn Fn() -> Result<()> + Send + Sync>);
        let Streams { events, progress, workers } = streams;
        let event_failure = match &events {
            Some(events) => events.discontinuity.clone(),
            None => Cancellation::default(),
        };
        let mut event_receiver = events;
        let mut progress_receiver = progress;
        let mut worker_receiver = workers;
        let mut validating: Option<BoxFuture<'static, Result<Validated>>> = None;
        let mut event_order = InvalidationOrder::default();
        let mut last_events = BTreeMap::new();
        let mut replay = RequestReplayGuard::new(binding.clone());
        let (completed, mut completions) = mpsc::channel::<Completion>(self.limits.pending);
        let mut active = ActiveRequests::default();
        let mut heartbeat = Heartbeat::new();
        let mut tick = tokio::time::interval(TICK);
        let result = async {
            loop {
                tokio::select! {
                    _ = event_failure.cancelled() => {
                        let Some(events) = event_receiver.as_mut() else { return Err(transport("invalidation stream closed")); };
                        let mut pending_resyncs = BTreeMap::new();
                        for event in events.rearm()? {
                            if event.kind == InvalidationKind::ResyncRequired {
                                pending_resyncs.insert(event.grant_id.clone(), event.clone());
                            }
                            let update = last_events.get(&event.grant_id).is_none_or(|previous: &RepositoryInvalidation| {
                                event.epoch > previous.epoch
                                    || (event.epoch == previous.epoch && event.sequence.value() > previous.sequence.value())
                            });
                            if update {
                                last_events.insert(event.grant_id.clone(), event);
                            }
                        }
                        validating = None;
                        for repository in &catalog.repositories {
                            let event = match pending_resyncs.remove(&repository.grant_id) {
                                Some(event) => event,
                                None => resync_event(&welcome, &repository.grant_id, last_events.get(&repository.grant_id))?,
                            };
                            event_order.accept(&event, &welcome.session_id, &welcome.incarnation)?;
                            let bytes = serde_json::to_vec(&event).map_err(|_| transport("invalidation encoding failed"))?;
                            send(&mut socket, connection::message(bytes)?).await?;
                            last_events.insert(repository.grant_id.clone(), event);
                        }
                    }
                    event = async { match &mut event_receiver { Some(events) => events.receiver.recv().await, None => std::future::pending().await } }, if validating.is_none() => {
                        let PendingInvalidation { event, validate, checkpoint } = event.ok_or_else(|| transport("invalidation stream closed"))?;
                        validating = Some(Box::pin(async move {
                            timeout(HANDSHAKE_TIMEOUT, validate).await.map_err(|_| transport("invalidation grant validation timed out"))??;
                            Ok((event, checkpoint))
                        }));
                    }
                    event = async { match &mut validating { Some(future) => future.await, None => std::future::pending().await } } => {
                        let (event, checkpoint) = event?;
                        validating = None;
                        checkpoint()?;
                        event_order.accept(&event, &welcome.session_id, &welcome.incarnation)?;
                        last_events.insert(event.grant_id.clone(), event.clone());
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
                        match frame {
                            Some(Ok(Message::Text(text))) => {
                                if text.len() > self.limits.request_bytes { return Err(transport("request frame exceeds limit")); }
                                let message: ClientMessage<H::Operation> = serde_json::from_str(&text).map_err(|_| transport("invalid client message"))?;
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
                                        let grant = self.handler.resolve_grant(&request)?;
                                        replay.accept(&request, &grant)?;
                                        let reservation = text.len() * 2 + self.limits.response_bytes;
                                        let capacity = (|| {
                                            let slot = Arc::clone(&self.slots).try_acquire_owned().map_err(|_| transport("remote read capacity exhausted"))?;
                                            let bytes = Arc::clone(&self.bytes).try_acquire_many_owned(reservation as u32).map_err(|_| transport("remote read byte capacity exhausted"))?;
                                            Ok::<_, shared_errors::Error>((slot, bytes))
                                        })();
                                        let (slot, bytes) = match capacity {
                                            Ok(permits) => permits,
                                            Err(_) => {
                                                let response: RpcResponse<H::Output> = RpcResponse::Failure(RpcErrorResponse {
                                                    jsonrpc: JsonRpcVersion::V2, protocol_version: request.protocol_version,
                                                    session_id: request.session_id.clone(), incarnation: request.incarnation.clone(),
                                                    id: request.id, grant_id: request.grant_id.clone(),
                                                    error: failure(request.method, Error::RemoteRequestCapacityBusy, self.limits.response_bytes)?,
                                                });
                                                send(&mut socket, connection::message(binding.encode_response(&response, &request)?)?).await?;
                                                continue;
                                            }
                                        };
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
                                        let task = tokio::spawn(async move {
                                            let id = request.id;
                                            let execution = std::panic::AssertUnwindSafe(handler.execute(request.clone(), cancellation)).catch_unwind();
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
                                                Err(error) => RpcResponse::Failure(RpcErrorResponse {
                                                    jsonrpc: JsonRpcVersion::V2, protocol_version: request.protocol_version,
                                                    session_id: request.session_id.clone(), incarnation: request.incarnation.clone(),
                                                    id, grant_id: request.grant_id.clone(),
                                                    error: failure(request.method, error, response_bytes)?,
                                                }),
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
                            Some(Ok(Message::Ping(_))) => { timeout(HANDSHAKE_TIMEOUT, socket.flush()).await.map_err(|_| transport("pong write timed out"))?.map_err(|_| transport("pong write failed"))?; }
                            Some(Ok(Message::Pong(payload))) => heartbeat.pong(&payload)?,
                            Some(Ok(Message::Close(_))) | None => return Ok(()),
                            _ => return Err(transport("unsupported or failed WebSocket frame")),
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
                        heartbeat.tick(&mut socket).await?;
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

fn failure(method: RpcMethod, error: Error, response_bytes: usize) -> Result<RpcFailure> {
    if method == RpcMethod::RepositoryTransport && matches!(&error, Error::MissingCredential { .. })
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
        let (stdout, stdout_truncated) = truncated_git_output(stdout, stream_cap);
        let (stderr, stderr_truncated) = truncated_git_output(stderr, stream_cap);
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
    // An unencodable refusal degrades to the generic code instead of ending the
    // session at encode time; see NGG-243.
    if let Error::WorktreeOccupiedByAgent { worktree_path, owner, task_id } = &error {
        let refusal = RemoteOccupiedRefusal {
            worktree: worktree_path.clone(),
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
    if matches!(method, RpcMethod::RepositoryMutation | RpcMethod::RepositoryTransport)
        && matches!(error.class(), ErrorClass::Transport | ErrorClass::Internal)
    {
        return Ok(RpcFailure {
            code: RpcFailureCode::OutcomeUnknown,
            message: ProtocolText::from_diagnostic(&error.to_string())?,
            data: None,
            typed: None,
            git_exit: None,
        });
    }
    let typed = RpcTypedFailure::from_error(&error)?;
    let message = ProtocolText::from_diagnostic(&error.to_string())?;
    Ok(RpcFailure {
        code: RpcFailureCode::ExecutionFailed,
        message,
        data: None,
        typed: Some(Box::new(typed)),
        git_exit: None,
    })
}
