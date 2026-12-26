use crate::events::{
    CLONE_PROGRESS_FRAME_EXCEEDS_LIMIT, CLONE_PROGRESS_QUEUE_EXHAUSTED, ClientCloneProgress,
    ClientInvalidationQueue, ClientInvalidations, ClientWorkerOutput,
    WORKER_OUTPUT_FRAME_EXCEEDS_LIMIT, WORKER_OUTPUT_QUEUE_EXHAUSTED,
    client_clone_progress_channel, client_invalidation_channel, client_worker_output_channel,
};
use shared_types::remote_catalog::{
    MAX_GRANT_CATALOG_BYTES, MAX_GRANTED_REPOSITORIES, RepositoryGrants,
};
use shared_types::remote_clone::{
    CloneProgressFrame, CloneProgressOrder, MAX_CLONE_PROGRESS_BYTES,
};
use shared_types::remote_connect::RemoteLossLimit;
use shared_types::remote_events::{
    InvalidationKind, InvalidationOrder, MAX_INVALIDATION_BYTES, RepositoryInvalidation,
    ServerMessage,
};
use shared_types::remote_leases::LeaseControlOperation;
use shared_types::remote_workers::{
    MAX_WORKER_OUTPUT_FRAME_BYTES, WORKER_LAUNCH_NOT_ACKNOWLEDGED, WorkerControlOperation,
    WorkerOutputFrame, WorkerOutputOrder,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc, Mutex as StdMutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};

use futures_util::{SinkExt, StreamExt};
use serde::{Serialize, de::DeserializeOwned};
use shared_errors::{Error, ErrorClass, REMOTE_PROTOCOL_VERSION_MISMATCH_CODE, Result};
use shared_types::remote_codec::{ProtocolBinding, decode_welcome, encode_hello};
use shared_types::remote_protocol::{
    CancelMethod, CancelNotification, ClientHello, JsonRpcVersion, ProtocolText,
    REMOTE_PROTOCOL_VERSION, REQUEST_CHUNK_CONTINUATION, REQUEST_CHUNK_FINAL,
    REQUEST_CHUNK_MARKER_BYTES, RemoteGrantId, RequestId, RpcErrorResponse, RpcFailure,
    RpcFailureCode, RpcMethod, RpcOperation, RpcRequest, RpcResponse, RpcSuccess, ServerWelcome,
};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout};
use tokio_tungstenite::client_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::connection::{
    self, AuthSecret, CLIENT_URL, CancelOnDrop, Cancellation, HANDSHAKE_TIMEOUT, Heartbeat,
    HeartbeatTick, REQUEST_BUFFER_COPIES, Socket, TICK, TransportLimits, send, transport,
    waits_while_connected,
};

const CLOSE_UNANSWERED: &str = "remote peer did not finish closing the session";
const LOCAL_DAEMON_AUTH_HOST: &str = "GitVane daemon";

const WIDEST_PROVISIONAL_REQUEST_ID: u64 = u64::MAX;
const OUTCOME_UNKNOWN: &str =
    "Request outcome is unknown; inspect repository state before retrying";
const MAX_PARKED_INVALIDATIONS: usize = 64;
const PARKED_GRANTS_EXHAUSTED: &str = "unadmitted invalidation grants exhausted";
const GRANT_REFUSED: &str = "remote grant is not an admissible repository grant";
const GRANTS_UNAVAILABLE: &str = "granted repositories unavailable";
const SOCKET_READ_FAILED: &str = "remote socket read failed";
const ADMISSION_TIMED_OUT: &str = "client request admission timed out";

#[derive(Clone)]
enum TerminalSession {
    PeerClosed,
    Failed(Error),
}

impl TerminalSession {
    fn error(&self) -> Error {
        match self {
            Self::PeerClosed => Error::RemotePeerClosed,
            Self::Failed(error) => error.clone(),
        }
    }
}

pub struct RemoteClient<P, R> {
    sender: mpsc::Sender<Command<P, R>>,
    welcome: ServerWelcome,
    client_version: ProtocolText,
    binding: ProtocolBinding,
    slots: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
    reservation: u32,
    limits: TransportLimits,
    invalidations: Option<ClientInvalidations>,
    progress: Option<ClientCloneProgress>,
    workers: Option<ClientWorkerOutput>,
    progress_disconnected: Cancellation,
    catalog: RepositoryGrants,
    granted: Arc<StdMutex<BTreeSet<RemoteGrantId>>>,
    released: Arc<StdMutex<Vec<RemoteGrantId>>>,
    driver: Mutex<Option<JoinHandle<Result<()>>>>,
    loss_limit: Arc<OnceLock<RemoteLossLimit>>,
    terminal: watch::Receiver<Option<TerminalSession>>,
}

struct ClientStreams {
    invalidations: ClientInvalidationQueue,
    progress: mpsc::Sender<CloneProgressFrame>,
    workers: mpsc::Sender<WorkerOutputFrame>,
}

struct Pending<P, R> {
    request: RpcRequest<P>,
    id_sender: Option<oneshot::Sender<RequestId>>,
    reply: Option<oneshot::Sender<Result<RpcResponse<R>>>>,
    cancellation: Cancellation,
    cancel_sent: bool,
    attempted: Arc<AtomicU64>,
    deadline: Option<Instant>,
    bytes: usize,
    _slot: OwnedSemaphorePermit,
    _bytes: OwnedSemaphorePermit,
}

enum Command<P, R> {
    Request(Pending<P, R>),
    Close,
}

impl<P: RpcOperation + Clone + Serialize + Send + 'static, R: DeserializeOwned + Send + 'static>
    RemoteClient<P, R>
{
    pub async fn connect_private_stream(
        stream: UnixStream,
        secret: &AuthSecret,
        hello: ClientHello,
        mut limits: TransportLimits,
    ) -> Result<Self> {
        limits.validate()?;
        connection::check_peer(&stream)?;
        let mut request = CLIENT_URL
            .into_client_request()
            .map_err(|_| transport("invalid fixed WebSocket endpoint"))?;
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_bytes(&secret.header())
                .map_err(|_| transport("invalid authentication header"))?,
        );
        let (mut socket, _) = timeout(
            HANDSHAKE_TIMEOUT,
            client_async_with_config(
                request,
                stream,
                Some(connection::config(server_frame_limit(limits.response_bytes))),
            ),
        )
        .await
        .map_err(|_| transport("HTTP handshake timed out"))?
        .map_err(|error| match error {
            tokio_tungstenite::tungstenite::Error::Http(response)
                if response.status() == StatusCode::UNAUTHORIZED =>
            {
                Error::Authentication { host: LOCAL_DAEMON_AUTH_HOST.to_owned(), username: None }
            }
            _ => transport("HTTP authentication or upgrade failed"),
        })?;
        send(&mut socket, connection::message(encode_hello(&hello)?)?).await?;
        let welcome = decode_welcome(&connection::text(&mut socket).await?, &hello)?;
        if welcome.response_bytes > limits.response_bytes
            || welcome.request_bytes > limits.request_bytes
        {
            return Err(transport("server limits exceed client limits"));
        }
        let catalog_bytes = connection::text(&mut socket).await?;
        if catalog_bytes.len() > MAX_GRANT_CATALOG_BYTES {
            return Err(transport("grant catalog exceeds byte budget"));
        }
        let catalog: RepositoryGrants = serde_json::from_slice(&catalog_bytes)
            .map_err(|_| transport("invalid grant catalog"))?;
        catalog.validate()?;
        if catalog.session_id != welcome.session_id || catalog.incarnation != welcome.incarnation {
            return Err(transport("catalog belongs to another session"));
        }
        let binding = ProtocolBinding::from_welcome(&hello, &welcome)?;
        limits.request_bytes = welcome.request_bytes;
        limits.response_bytes = welcome.response_bytes;
        let (sender, receiver) = mpsc::channel(limits.pending);
        let driver_binding = binding.clone();
        let slots = Arc::new(Semaphore::new(limits.pending));
        let bytes = Arc::new(Semaphore::new(limits.buffered_bytes));
        let reservation = frame_reservation(&limits)?;
        let client_limits = limits.clone();
        let (events, disconnected, invalidations) = client_invalidation_channel();
        let (frames, progress_disconnected, progress) = client_clone_progress_channel();
        let (outputs, workers) = client_worker_output_channel();
        let progress_disconnected_signal = progress_disconnected.clone();
        let event_welcome = welcome.clone();
        let granted: Arc<StdMutex<BTreeSet<RemoteGrantId>>> = Arc::new(StdMutex::new(
            catalog.repositories.iter().map(|entry| entry.grant_id.clone()).collect(),
        ));
        let released: Arc<StdMutex<Vec<RemoteGrantId>>> = Arc::default();
        let streams = ClientStreams { invalidations: events, progress: frames, workers: outputs };
        let loss_limit = Arc::new(OnceLock::new());
        let driver_loss_limit = Arc::clone(&loss_limit);
        let driver_granted = Arc::clone(&granted);
        let driver_released = Arc::clone(&released);
        let (driver_terminal, terminal) = watch::channel(None);
        let driver = tokio::spawn(async move {
            let _disconnected = CancelOnDrop(disconnected);
            let _progress_disconnected = CancelOnDrop(progress_disconnected);
            drive(
                socket,
                receiver,
                driver_binding,
                limits,
                streams,
                DriverSession {
                    welcome: event_welcome,
                    granted: driver_granted,
                    released: driver_released,
                },
                SessionOutcome { loss_limit: &driver_loss_limit, terminal: &driver_terminal },
            )
            .await
        });
        Ok(Self {
            sender,
            welcome,
            client_version: hello.client_version,
            binding,
            slots,
            bytes,
            reservation,
            limits: client_limits,
            invalidations: Some(invalidations),
            progress: Some(progress),
            workers: Some(workers),
            progress_disconnected: progress_disconnected_signal,
            catalog,
            granted,
            released,
            driver: Mutex::new(Some(driver)),
            loss_limit,
            terminal,
        })
    }

    pub fn repository_grants(&self) -> &RepositoryGrants {
        &self.catalog
    }

    pub fn admit_grant(&self, grant_id: RemoteGrantId) -> Result<()> {
        let mut granted = self.granted.lock().map_err(|_| transport(GRANTS_UNAVAILABLE))?;
        if grant_id == self.catalog.host_grant_id
            || (granted.len() >= MAX_GRANTED_REPOSITORIES && !granted.contains(&grant_id))
        {
            return Err(transport(GRANT_REFUSED));
        }
        granted.insert(grant_id);
        Ok(())
    }

    pub fn release_grant(&self, grant_id: &RemoteGrantId) -> Result<()> {
        let mut granted = self.granted.lock().map_err(|_| transport(GRANTS_UNAVAILABLE))?;
        if granted.remove(grant_id) {
            self.released.lock().map_err(|_| transport(GRANTS_UNAVAILABLE))?.push(grant_id.clone());
        }
        Ok(())
    }

    pub fn host_grant(&self) -> &RemoteGrantId {
        &self.catalog.host_grant_id
    }

    pub fn take_invalidations(&mut self) -> Option<ClientInvalidations> {
        self.invalidations.take()
    }

    pub fn take_clone_progress(&mut self) -> Option<ClientCloneProgress> {
        self.progress.take()
    }

    pub fn take_worker_output(&mut self) -> Option<ClientWorkerOutput> {
        self.workers.take()
    }

    pub async fn clone_progress_disconnected(&self) {
        self.progress_disconnected.cancelled().await
    }

    pub fn loss_limit(&self) -> Option<RemoteLossLimit> {
        self.loss_limit.get().copied()
    }

    pub fn welcome(&self) -> &ServerWelcome {
        &self.welcome
    }

    pub async fn request(&self, grant_id: RemoteGrantId, params: P) -> Result<RpcResponse<R>> {
        self.request_inner(grant_id, params, None, Cancellation::default()).await
    }

    pub async fn request_cancellable(
        &self,
        grant_id: RemoteGrantId,
        params: P,
        cancellation: Cancellation,
    ) -> Result<RpcResponse<R>> {
        self.request_inner(grant_id, params, None, cancellation).await
    }

    pub async fn request_with_id(
        &self,
        grant_id: RemoteGrantId,
        params: P,
        id_sender: oneshot::Sender<RequestId>,
    ) -> Result<RpcResponse<R>> {
        self.request_inner(grant_id, params, Some(id_sender), Cancellation::default()).await
    }

    async fn request_inner(
        &self,
        grant_id: RemoteGrantId,
        params: P,
        id_sender: Option<oneshot::Sender<RequestId>>,
        cancellation: Cancellation,
    ) -> Result<RpcResponse<R>> {
        if self.ended() {
            return Err(self.closed_error().await);
        }
        let slot = match Arc::clone(&self.slots).try_acquire_owned() {
            Ok(slot) => slot,
            Err(_) if self.sender.is_closed() => return Err(self.closed_error().await),
            Err(_) => return Err(transport("client request capacity exhausted")),
        };
        let response_bytes = self.limits.reserved_response_bytes(&params);
        let floor = if params.expected_response_bytes().is_some() { 0 } else { self.reservation };
        let measuring = self.admit_bytes(floor).await?;
        let request = RpcRequest {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: self.welcome.session_id.clone(),
            incarnation: self.welcome.incarnation.clone(),
            id: RequestId::new(WIDEST_PROVISIONAL_REQUEST_ID)?,
            grant_id,
            method: params.method(),
            params,
        };
        let frame_len = self.binding.transfer_request_len(&request)?;
        let reservation = floor.max(
            u32::try_from(
                frame_len
                    .checked_mul(REQUEST_BUFFER_COPIES)
                    .and_then(|bytes| bytes.checked_add(response_bytes))
                    .ok_or_else(|| transport("client byte reservation overflows"))?,
            )
            .map_err(|_| transport("client byte reservation exceeds permits"))?,
        );
        if reservation as usize > self.limits.buffered_bytes {
            return Err(transport("client request byte capacity exhausted"));
        }
        drop(measuring);
        let budget = self.admit_bytes(reservation).await?;
        let frame = self.binding.encode_transfer_request(&request)?;
        if frame.len() != frame_len {
            return Err(transport("request encoding changed during admission"));
        }
        drop(frame);
        let (reply, result) = oneshot::channel();
        let _cancel = CancelOnDrop(cancellation.clone());
        let attempted = Arc::new(AtomicU64::new(0));
        let mut fallback = request.clone();
        if self
            .sender
            .send(Command::Request(Pending {
                request,
                id_sender,
                reply: Some(reply),
                cancellation,
                cancel_sent: false,
                attempted: Arc::clone(&attempted),
                deadline: None,
                bytes: reservation as usize,
                _slot: slot,
                _bytes: budget,
            }))
            .await
            .is_err()
        {
            return Err(self.closed_error().await);
        }
        match result.await {
            Ok(result) => {
                workspace_runtime::database_compatibility::contextualize_database_response(
                    result?,
                    &self.client_version,
                    &self.welcome.daemon_version,
                )
            }
            Err(_) => {
                let sent_id = attempted.load(Ordering::Acquire);
                if sent_id != 0 {
                    fallback.id = RequestId::new(sent_id)?;
                }
                unavailable_response(&fallback, sent_id != 0, self.closed_error().await)
            }
        }
    }

    async fn admit_bytes(&self, reservation: u32) -> Result<OwnedSemaphorePermit> {
        let admission = async {
            tokio::select! {
                permit = Arc::clone(&self.bytes).acquire_many_owned(reservation) => {
                    match permit {
                        Ok(permit) => Ok(permit),
                        Err(_) => Err(self.closed_error().await),
                    }
                }
                () = self.sender.closed() => Err(self.closed_error().await),
            }
        };
        match timeout(self.limits.request_timeout, admission).await {
            Ok(result) => result,
            Err(_) if self.sender.is_closed() => Err(self.closed_error().await),
            Err(_) => Err(transport(ADMISSION_TIMED_OUT)),
        }
    }

    pub fn ended(&self) -> bool {
        self.sender.is_closed() || self.terminal.borrow().is_some()
    }

    async fn closed_error(&self) -> Error {
        let mut terminal = self.terminal.clone();
        loop {
            if let Some(ending) = terminal.borrow_and_update().as_ref() {
                return ending.error();
            }
            if terminal.changed().await.is_err() {
                return Error::RemotePeerClosed;
            }
        }
    }

    pub async fn shutdown(&self) -> Result<()> {
        shutdown_driver(&self.driver, &self.sender, Command::Close).await
    }

    pub async fn close(&self) -> Result<()> {
        if self.sender.send(Command::Close).await.is_err() {
            return Err(self.closed_error().await);
        }
        Ok(())
    }
}

struct DriverSession {
    welcome: ServerWelcome,
    granted: Arc<StdMutex<BTreeSet<RemoteGrantId>>>,
    released: Arc<StdMutex<Vec<RemoteGrantId>>>,
}

struct SessionOutcome<'a> {
    loss_limit: &'a OnceLock<RemoteLossLimit>,
    terminal: &'a watch::Sender<Option<TerminalSession>>,
}

async fn finish_close(socket: &mut Socket) -> Result<()> {
    timeout(HANDSHAKE_TIMEOUT, async { while let Some(Ok(_)) = socket.next().await {} })
        .await
        .map_err(|_| transport(CLOSE_UNANSWERED))
}

async fn drive<P: RpcOperation + Clone + Serialize, R: DeserializeOwned + 'static>(
    mut socket: Socket,
    mut commands: mpsc::Receiver<Command<P, R>>,
    binding: ProtocolBinding,
    limits: TransportLimits,
    streams: ClientStreams,
    session: DriverSession,
    outcome: SessionOutcome<'_>,
) -> Result<()> {
    let DriverSession { welcome, granted, released } = session;
    let SessionOutcome { loss_limit, terminal } = outcome;
    let mut event_order = InvalidationOrder::default();
    let mut parked: Vec<RepositoryInvalidation> = Vec::new();
    let mut progress_order = CloneProgressOrder::default();
    let mut worker_order =
        WorkerOutputOrder::new(welcome.session_id.clone(), welcome.incarnation.clone());
    let mut pending: BTreeMap<RequestId, Pending<P, R>> = BTreeMap::new();
    let mut bytes = 0;
    let mut sequence: u64 = 0;
    let mut heartbeat = Heartbeat::new();
    let mut tick = tokio::time::interval(TICK);
    let result = async {
        loop {
            tokio::select! {
                frame = socket.next() => {
                    match frame {
                        Some(Ok(Message::Text(text))) => {
                            if text.len() > server_frame_limit(limits.response_bytes) { return Err(limited(loss_limit, RemoteLossLimit::FrameSize, "server frame exceeds limit")); }
                            let message: ServerMessage<R> = serde_json::from_str(&text).map_err(|_| unreadable_envelope(&text, &pending))?;
                            let response = match message {
                                ServerMessage::Invalidation(event) => {
                                    if text.len() > MAX_INVALIDATION_BYTES { return Err(limited(loss_limit, RemoteLossLimit::InvalidationSize, "invalidation frame exceeds limit")); }
                                    parked.push(event);
                                    release_admitted(&mut parked, (&granted, &released), &mut event_order, &welcome, &streams)?;
                                    continue;
                                }
                                ServerMessage::Progress(frame) => {
                                    if text.len() > MAX_CLONE_PROGRESS_BYTES { return Err(limited(loss_limit, RemoteLossLimit::FrameSize, CLONE_PROGRESS_FRAME_EXCEEDS_LIMIT)); }
                                    progress_order.accept(&frame, &welcome.session_id, &welcome.incarnation)?;
                                    streams.progress.try_send(frame).map_err(|_| limited(loss_limit, RemoteLossLimit::QueueOverflow, CLONE_PROGRESS_QUEUE_EXHAUSTED))?;
                                    continue;
                                }
                                ServerMessage::WorkerOutput(frame) => {
                                    if text.len() > MAX_WORKER_OUTPUT_FRAME_BYTES { return Err(limited(loss_limit, RemoteLossLimit::FrameSize, WORKER_OUTPUT_FRAME_EXCEEDS_LIMIT)); }
                                    worker_order.accept(&frame)?;
                                    streams.workers.try_send(frame).map_err(|_| limited(loss_limit, RemoteLossLimit::QueueOverflow, WORKER_OUTPUT_QUEUE_EXHAUSTED))?;
                                    continue;
                                }
                                ServerMessage::Response(response) => response,
                            };
                            if text.len() > limits.response_bytes { return Err(limited(loss_limit, RemoteLossLimit::FrameSize, "response frame exceeds limit")); }
                            let id = match &response { RpcResponse::Success(value) => value.id, RpcResponse::Failure(value) => value.id };
                            let mut entry = pending.remove(&id).ok_or_else(|| transport("response has no pending request"))?;
                            let response = binding.decode_response::<R, _>(text.as_bytes(), &entry.request)?;
                            register_launch(&mut worker_order, &entry.request, &response)?;
                            bytes -= entry.bytes;
                            if let Some(reply) = entry.reply.take() { let _closed_receiver = reply.send(Ok(response)); }
                        }
                        Some(Ok(Message::Ping(_))) => { timeout(HANDSHAKE_TIMEOUT, socket.flush()).await.map_err(|_| peer_closed(loss_limit))?.map_err(|error| connection::socket_failure(error, "pong write failed"))?; }
                        Some(Ok(Message::Pong(payload))) => heartbeat.pong(&payload)?,
                        Some(Ok(Message::Close(_))) | None => return Err(peer_closed(loss_limit)),
                        Some(Err(error)) => {
                            let failure = connection::socket_failure(error, SOCKET_READ_FAILED);
                            if matches!(&failure, Error::RemotePeerClosed) {
                                return Err(peer_closed(loss_limit));
                            }
                            return Err(failure);
                        }
                        _ => return Err(transport("unsupported or failed WebSocket frame")),
                    }
                }
                command = commands.recv() => {
                    match command {
                        Some(Command::Request(mut entry)) => {
                            if entry.reply.as_ref().is_none_or(oneshot::Sender::is_closed) { continue; }
                            if pending.len() >= limits.pending || entry.bytes > limits.buffered_bytes - bytes {
                                if let Some(reply) = entry.reply.take() { let _closed_receiver = reply.send(Err(transport("client request capacity exhausted"))); }
                                continue;
                            }
                            sequence = sequence.checked_add(1).ok_or_else(|| transport("request identifiers exhausted"))?;
                            entry.request.id = RequestId::new(sequence)?;
                            let frame = binding.encode_transfer_request(&entry.request)?;
                            let reserved_response = limits.reserved_response_bytes(&entry.request.params);
                            if frame.len() * REQUEST_BUFFER_COPIES + reserved_response > entry.bytes {
                                return Err(transport("request identifier growth exceeds reservation"));
                            }
                            if entry.bytes > limits.buffered_bytes - bytes { return Err(transport("client request byte capacity exhausted")); }
                            entry.deadline = (!waits_while_connected(entry.request.method))
                                .then(|| Instant::now() + limits.request_timeout);
                            bytes += entry.bytes;
                            entry.attempted.store(entry.request.id.value(), Ordering::Release);
                            if let Some(sender) = entry.id_sender.take() {
                                let _delivery = sender.send(entry.request.id);
                            }
                            pending.insert(entry.request.id, entry);
                            if frame.len() <= limits.request_bytes {
                                send(&mut socket, connection::message(frame)?).await?;
                            } else {
                                let chunk_bytes = limits.request_bytes - REQUEST_CHUNK_MARKER_BYTES;
                                let chunk_count = frame.chunks(chunk_bytes).count();
                                for (index, chunk) in frame.chunks(chunk_bytes).enumerate() {
                                    let mut payload = Vec::with_capacity(chunk.len() + REQUEST_CHUNK_MARKER_BYTES);
                                    payload.push(if index + 1 == chunk_count { REQUEST_CHUNK_FINAL } else { REQUEST_CHUNK_CONTINUATION });
                                    payload.extend_from_slice(chunk);
                                    send(&mut socket, Message::Binary(payload.into())).await?;
                                }
                            }
                        }
                        Some(Command::Close) | None => {
                            send(&mut socket, Message::Close(None)).await?;
                            return finish_close(&mut socket).await;
                        },
                    }
                }
                _ = tick.tick() => {
                    release_admitted(&mut parked, (&granted, &released), &mut event_order, &welcome, &streams)?;
                    for entry in pending.values_mut() {
                        let now = Instant::now();
                        if entry.deadline.is_some_and(|deadline| now >= deadline) {
                            entry.cancellation.request();
                            if let Some(reply) = entry.reply.take() { let _closed_receiver = reply.send(unavailable_response(&entry.request, true, transport("remote read timed out"))); }
                        }
                        if entry.cancellation.requested() && !entry.cancel_sent {
                            let cancel = CancelNotification {
                                jsonrpc: JsonRpcVersion::V2, protocol_version: REMOTE_PROTOCOL_VERSION,
                                session_id: entry.request.session_id.clone(), incarnation: entry.request.incarnation.clone(),
                                method: CancelMethod::RequestCancel, request_id: entry.request.id,
                            };
                            let frame = serde_json::to_vec(&cancel).map_err(|_| transport("cancellation encoding failed"))?;
                            send(&mut socket, connection::message(frame)?).await?;
                            entry.cancel_sent = true;
                        }
                        if entry.cancel_sent
                            && entry.deadline.is_some_and(|deadline| now >= deadline + HANDSHAKE_TIMEOUT)
                        {
                            return Err(peer_closed(loss_limit));
                        }
                    }
                    if let HeartbeatTick::PongTimedOut = heartbeat.tick(&mut socket).await? {
                        let _already_classified = loss_limit.set(RemoteLossLimit::PongTimeout);
                        return Err(Error::RemotePeerClosed);
                    }
                }
            }
        }
    }.await;
    if matches!(&result, Err(Error::RemotePeerClosed)) {
        let _already_classified = loss_limit.set(RemoteLossLimit::PeerClosed);
    }
    let ending = match &result {
        Ok(()) | Err(Error::RemotePeerClosed) => TerminalSession::PeerClosed,
        Err(error) => TerminalSession::Failed(error.clone()),
    };
    let error = ending.error();
    let _receivers = terminal.send(Some(ending));
    for (_, mut entry) in pending {
        if let Some(reply) = entry.reply.take() {
            let _closed_receiver = reply.send(unavailable_response(
                &entry.request,
                entry.attempted.load(Ordering::Acquire) != 0,
                error.clone(),
            ));
        }
    }
    result
}

fn release_admitted(
    parked: &mut Vec<RepositoryInvalidation>,
    grants: (&StdMutex<BTreeSet<RemoteGrantId>>, &StdMutex<Vec<RemoteGrantId>>),
    order: &mut InvalidationOrder,
    welcome: &ServerWelcome,
    streams: &ClientStreams,
) -> Result<()> {
    let (granted, released) = grants;
    let admitted = {
        let admitted = granted.lock().map_err(|_| transport(GRANTS_UNAVAILABLE))?;
        let drained =
            std::mem::take(&mut *released.lock().map_err(|_| transport(GRANTS_UNAVAILABLE))?);
        for grant_id in drained.iter().filter(|grant_id| !admitted.contains(*grant_id)) {
            order.forget(grant_id);
        }
        admitted.clone()
    };
    let mut held = Vec::new();
    let mut blocked = BTreeSet::new();
    for event in std::mem::take(parked) {
        if admitted.contains(&event.grant_id) && !blocked.contains(&event.grant_id) {
            order.accept(&event, &welcome.session_id, &welcome.incarnation)?;
            streams.invalidations.publish(event)?;
        } else {
            blocked.insert(event.grant_id.clone());
            held.push(event);
        }
    }
    if held.len() > MAX_PARKED_INVALIDATIONS {
        let mut latest = BTreeMap::new();
        for mut event in held {
            if event.kind != InvalidationKind::WatchStopped {
                event.kind = InvalidationKind::ResyncRequired;
            }
            latest.insert(event.grant_id.clone(), event);
        }
        held = latest.into_values().collect();
        if held.len() > MAX_PARKED_INVALIDATIONS {
            return Err(transport(PARKED_GRANTS_EXHAUSTED));
        }
    }
    *parked = held;
    Ok(())
}

#[derive(serde::Deserialize)]
struct ResponseIdProbe {
    id: RequestId,
}

fn unreadable_envelope<P, R>(text: &str, pending: &BTreeMap<RequestId, Pending<P, R>>) -> Error {
    let method = serde_json::from_str::<ResponseIdProbe>(text)
        .ok()
        .and_then(|probe| pending.get(&probe.id))
        .and_then(|entry| serde_json::to_value(entry.request.method).ok())
        .and_then(|value| value.as_str().map(str::to_owned));
    match method {
        Some(method) => Error::RemoteCall {
            code: REMOTE_PROTOCOL_VERSION_MISMATCH_CODE,
            class: ErrorClass::Conflict,
            message: format!(
                "remote daemon response shape mismatch for {method}; reopen the repository to redeploy it"
            ),
        },
        None => transport("invalid server envelope"),
    }
}

fn limited(
    loss_limit: &OnceLock<RemoteLossLimit>,
    limit: RemoteLossLimit,
    reason: &'static str,
) -> Error {
    let _already_classified = loss_limit.set(limit);
    match limit {
        RemoteLossLimit::PongTimeout | RemoteLossLimit::PeerClosed => Error::RemotePeerClosed,
        RemoteLossLimit::InvalidationSize
        | RemoteLossLimit::FrameSize
        | RemoteLossLimit::QueueOverflow => transport(reason),
    }
}

fn peer_closed(loss_limit: &OnceLock<RemoteLossLimit>) -> Error {
    let _already_classified = loss_limit.set(RemoteLossLimit::PeerClosed);
    Error::RemotePeerClosed
}

fn frame_reservation(limits: &TransportLimits) -> Result<u32> {
    let reservation = limits
        .request_bytes
        .checked_mul(REQUEST_BUFFER_COPIES)
        .and_then(|frames| frames.checked_add(limits.response_bytes))
        .ok_or_else(|| transport("client byte reservation overflows"))?;
    u32::try_from(reservation).map_err(|_| transport("client byte reservation exceeds permits"))
}

fn server_frame_limit(response_bytes: usize) -> usize {
    response_bytes.max(MAX_INVALIDATION_BYTES).max(MAX_WORKER_OUTPUT_FRAME_BYTES)
}

fn launch<P: RpcOperation>(request: &RpcRequest<P>) -> Option<&WorkerControlOperation> {
    request
        .params
        .worker_control()
        .filter(|operation| matches!(operation, WorkerControlOperation::Launch { .. }))
}

fn lease_break<P: RpcOperation>(request: &RpcRequest<P>) -> bool {
    matches!(request.params.lease_control(), Some(LeaseControlOperation::Break { .. }))
}

fn register_launch<P: RpcOperation, R: 'static>(
    order: &mut WorkerOutputOrder,
    request: &RpcRequest<P>,
    response: &RpcResponse<R>,
) -> Result<()> {
    let (Some(operation), RpcResponse::Success(success)) = (launch(request), response) else {
        return Ok(());
    };
    let result = request
        .params
        .worker_control_result(&success.result)
        .ok_or_else(|| Error::Validation { reason: WORKER_LAUNCH_NOT_ACKNOWLEDGED.to_owned() })?;
    let launched = RpcRequest {
        jsonrpc: request.jsonrpc,
        protocol_version: request.protocol_version,
        session_id: request.session_id.clone(),
        incarnation: request.incarnation.clone(),
        id: request.id,
        grant_id: request.grant_id.clone(),
        method: request.method,
        params: operation.clone(),
    };
    let acknowledgement = RpcSuccess {
        jsonrpc: success.jsonrpc,
        protocol_version: success.protocol_version,
        session_id: success.session_id.clone(),
        incarnation: success.incarnation.clone(),
        id: success.id,
        grant_id: success.grant_id.clone(),
        result: result.clone(),
    };
    order.register(&launched, &acknowledgement)?;
    Ok(())
}

fn unavailable_response<P: RpcOperation, R>(
    request: &RpcRequest<P>,
    attempted: bool,
    error: Error,
) -> Result<RpcResponse<R>> {
    let indeterminate = matches!(
        request.method,
        RpcMethod::RepositoryMutation
            | RpcMethod::RepositoryJobCancel
            | RpcMethod::HostClone
            | RpcMethod::RepositoryTransport
            | RpcMethod::RepositoryConflictDispatch
    ) || (request.method == RpcMethod::HostLiveControl
        && request.params.interrupted_outcome_unknown())
        || launch(request).is_some()
        || lease_break(request);
    if !attempted || !indeterminate {
        return Err(error);
    }
    Ok(RpcResponse::Failure(RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: request.protocol_version,
        session_id: request.session_id.clone(),
        incarnation: request.incarnation.clone(),
        id: request.id,
        grant_id: request.grant_id.clone(),
        error: RpcFailure {
            data: None,
            git_exit: None,
            typed: None,
            code: RpcFailureCode::OutcomeUnknown,
            message: ProtocolText::try_from(OUTCOME_UNKNOWN.to_owned())?,
        },
    }))
}

pub async fn shutdown_driver<C>(
    driver: &Mutex<Option<JoinHandle<Result<()>>>>,
    sender: &mpsc::Sender<C>,
    close: C,
) -> Result<()> {
    let mut retained = driver.lock().await;
    let handle = retained.as_mut().ok_or_else(|| transport("client driver already observed"))?;
    if !handle.is_finished() {
        match sender.send(close).await {
            Ok(()) => {}
            Err(mpsc::error::SendError(_closed_command)) => {}
        }
    }
    let outcome = handle.await;
    *retained = None;
    outcome.map_err(|_| transport("client driver join failed"))?
}
