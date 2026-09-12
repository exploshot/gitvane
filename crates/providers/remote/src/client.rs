use crate::events::{
    client_clone_progress_channel, client_invalidation_channel, ClientCloneProgress,
    ClientInvalidations, CLONE_PROGRESS_FRAME_EXCEEDS_LIMIT, CLONE_PROGRESS_QUEUE_EXHAUSTED,
};
use shared_types::remote_catalog::{RepositoryGrants, MAX_GRANT_CATALOG_BYTES};
use shared_types::remote_clone::{
    CloneProgressFrame, CloneProgressOrder, MAX_CLONE_PROGRESS_BYTES,
};
use shared_types::remote_events::{
    InvalidationOrder, RepositoryInvalidation, ServerMessage, MAX_INVALIDATION_BYTES,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use futures_util::{SinkExt, StreamExt};
use serde::{de::DeserializeOwned, Serialize};
use shared_errors::Result;
use shared_types::remote_codec::{decode_welcome, encode_hello, ProtocolBinding};
use shared_types::remote_protocol::{
    CancelMethod, CancelNotification, ClientHello, JsonRpcVersion, ProtocolText, RemoteGrantId,
    RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode, RpcMethod, RpcOperation, RpcRequest,
    RpcResponse, ServerWelcome, REMOTE_PROTOCOL_VERSION,
};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot, Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::{timeout, Instant};
use tokio_tungstenite::client_async_with_config;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

use crate::connection::{
    self, send, transport, AuthSecret, Cancellation, Heartbeat, Socket, TransportLimits,
    CLIENT_URL, HANDSHAKE_TIMEOUT, TICK,
};

const MAX_ID_DIGITS: usize = 20;
const PROVISIONAL_REQUEST_ID: u64 = 1;
// Refused until the worker output runtime registers launches; see NGG-243.
const UNEXPECTED_WORKER_OUTPUT: &str = "unexpected worker output frame";

pub struct RemoteClient<P, R> {
    sender: mpsc::Sender<Command<P, R>>,
    welcome: ServerWelcome,
    binding: ProtocolBinding,
    slots: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
    response_bytes: usize,
    invalidations: Option<ClientInvalidations>,
    progress: Option<ClientCloneProgress>,
    progress_disconnected: Cancellation,
    catalog: RepositoryGrants,
    driver: Mutex<Option<JoinHandle<Result<()>>>>,
}

struct ClientStreams {
    invalidations: mpsc::Sender<RepositoryInvalidation>,
    progress: mpsc::Sender<CloneProgressFrame>,
}

struct Pending<P, R> {
    request: RpcRequest<P>,
    reply: Option<oneshot::Sender<Result<RpcResponse<R>>>>,
    cancellation: Cancellation,
    cancel_sent: bool,
    attempted: Arc<AtomicU64>,
    deadline: Instant,
    bytes: usize,
    _slot: OwnedSemaphorePermit,
    _bytes: OwnedSemaphorePermit,
}

enum Command<P, R> {
    Request(Pending<P, R>),
    Close,
}

struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

impl<
        P: RpcOperation + Clone + Serialize + Send + 'static,
        R: DeserializeOwned + Send + 'static,
    > RemoteClient<P, R>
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
                Some(connection::config(limits.response_bytes.max(MAX_INVALIDATION_BYTES))),
            ),
        )
        .await
        .map_err(|_| transport("HTTP handshake timed out"))?
        .map_err(|_| transport("HTTP authentication or upgrade failed"))?;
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
        let response_bytes = welcome.response_bytes;
        let (events, disconnected, invalidations) = client_invalidation_channel();
        let (frames, progress_disconnected, progress) = client_clone_progress_channel();
        let progress_disconnected_signal = progress_disconnected.clone();
        let event_welcome = welcome.clone();
        let granted = catalog.repositories.iter().map(|entry| entry.grant_id.clone()).collect();
        let streams = ClientStreams { invalidations: events, progress: frames };
        let driver = tokio::spawn(async move {
            let _disconnected = CancelOnDrop(disconnected);
            let _progress_disconnected = CancelOnDrop(progress_disconnected);
            drive(socket, receiver, driver_binding, limits, streams, &event_welcome, granted).await
        });
        Ok(Self {
            sender,
            welcome,
            binding,
            slots,
            bytes,
            response_bytes,
            invalidations: Some(invalidations),
            progress: Some(progress),
            progress_disconnected: progress_disconnected_signal,
            catalog,
            driver: Mutex::new(Some(driver)),
        })
    }

    pub fn repository_grants(&self) -> &RepositoryGrants {
        &self.catalog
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

    // see NGG-291: unbiasing the driver select (462c015) makes shutdown
    // race the driver's own queue-exhaustion detection without this wait.
    pub async fn clone_progress_disconnected(&self) {
        self.progress_disconnected.cancelled().await
    }

    pub fn welcome(&self) -> &ServerWelcome {
        &self.welcome
    }

    pub async fn request(&self, grant_id: RemoteGrantId, params: P) -> Result<RpcResponse<R>> {
        let request = RpcRequest {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: self.welcome.session_id.clone(),
            incarnation: self.welcome.incarnation.clone(),
            id: RequestId::new(PROVISIONAL_REQUEST_ID)?,
            grant_id,
            method: params.method(),
            params,
        };
        let bytes = self.binding.encode_request(&request)?;
        let slot = Arc::clone(&self.slots)
            .try_acquire_owned()
            .map_err(|_| transport("client request capacity exhausted"))?;
        let reservation = (bytes.len() + MAX_ID_DIGITS) * 2 + self.response_bytes;
        let budget = Arc::clone(&self.bytes)
            .try_acquire_many_owned(reservation as u32)
            .map_err(|_| transport("client request byte capacity exhausted"))?;
        let (reply, result) = oneshot::channel();
        let cancellation = Cancellation::default();
        let _cancel = CancelOnDrop(cancellation.clone());
        let attempted = Arc::new(AtomicU64::new(0));
        let mut fallback = request.clone();
        self.sender
            .send(Command::Request(Pending {
                request,
                reply: Some(reply),
                cancellation,
                cancel_sent: false,
                attempted: Arc::clone(&attempted),
                deadline: Instant::now(),
                bytes: reservation,
                _slot: slot,
                _bytes: budget,
            }))
            .await
            .map_err(|_| transport("remote connection closed"))?;
        match result.await {
            Ok(result) => result,
            Err(_) => {
                let sent_id = attempted.load(Ordering::Acquire);
                if sent_id != 0 {
                    fallback.id = RequestId::new(sent_id)?;
                }
                unavailable_response(&fallback, sent_id != 0, "remote connection closed")
            }
        }
    }

    pub async fn shutdown(&self) -> Result<()> {
        shutdown_driver(&self.driver, &self.sender).await
    }

    pub async fn close(&self) -> Result<()> {
        self.sender.send(Command::Close).await.map_err(|_| transport("remote connection closed"))
    }
}

async fn drive<P: RpcOperation + Clone + Serialize, R: DeserializeOwned>(
    mut socket: Socket,
    mut commands: mpsc::Receiver<Command<P, R>>,
    binding: ProtocolBinding,
    limits: TransportLimits,
    streams: ClientStreams,
    welcome: &ServerWelcome,
    granted: BTreeSet<RemoteGrantId>,
) -> Result<()> {
    let mut event_order = InvalidationOrder::default();
    let mut progress_order = CloneProgressOrder::default();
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
                            if text.len() > limits.response_bytes.max(MAX_INVALIDATION_BYTES) { return Err(transport("server frame exceeds limit")); }
                            let message: ServerMessage<R> = serde_json::from_str(&text).map_err(|_| transport("invalid server envelope"))?;
                            let response = match message {
                                ServerMessage::Invalidation(event) => {
                                    if text.len() > MAX_INVALIDATION_BYTES { return Err(transport("invalidation frame exceeds limit")); }
                                    if !granted.contains(&event.grant_id) { return Err(transport("invalidation references an ungranted repository")); }
                                    event_order.accept(&event, &welcome.session_id, &welcome.incarnation)?;
                                    streams.invalidations.try_send(event).map_err(|_| transport("client invalidations require resynchronization"))?;
                                    continue;
                                }
                                ServerMessage::Progress(frame) => {
                                    if text.len() > MAX_CLONE_PROGRESS_BYTES { return Err(transport(CLONE_PROGRESS_FRAME_EXCEEDS_LIMIT)); }
                                    progress_order.accept(&frame, &welcome.session_id, &welcome.incarnation)?;
                                    streams.progress.try_send(frame).map_err(|_| transport(CLONE_PROGRESS_QUEUE_EXHAUSTED))?;
                                    continue;
                                }
                                ServerMessage::WorkerOutput(_) => return Err(transport(UNEXPECTED_WORKER_OUTPUT)),
                                ServerMessage::Response(response) => response,
                            };
                            if text.len() > limits.response_bytes { return Err(transport("response frame exceeds limit")); }
                            let id = match &response { RpcResponse::Success(value) => value.id, RpcResponse::Failure(value) => value.id };
                            let mut entry = pending.remove(&id).ok_or_else(|| transport("response has no pending request"))?;
                            let response = binding.decode_response::<R, _>(text.as_bytes(), &entry.request)?;
                            bytes -= entry.bytes;
                            if let Some(reply) = entry.reply.take() { let _closed_receiver = reply.send(Ok(response)); }
                        }
                        Some(Ok(Message::Ping(_))) => { timeout(HANDSHAKE_TIMEOUT, socket.flush()).await.map_err(|_| transport("pong write timed out"))?.map_err(|_| transport("pong write failed"))?; }
                        Some(Ok(Message::Pong(payload))) => heartbeat.pong(&payload)?,
                        Some(Ok(Message::Close(_))) | None => return Err(transport("remote connection closed")),
                        _ => return Err(transport("unsupported or failed WebSocket frame")),
                    }
                }
                command = commands.recv() => {
                    match command {
                        Some(Command::Request(mut entry)) => {
                            if entry.cancellation.requested() { continue; }
                            if pending.len() >= limits.pending || entry.bytes > limits.buffered_bytes - bytes {
                                if let Some(reply) = entry.reply.take() { let _closed_receiver = reply.send(Err(transport("client request capacity exhausted"))); }
                                continue;
                            }
                            sequence = sequence.checked_add(1).ok_or_else(|| transport("request identifiers exhausted"))?;
                            entry.request.id = RequestId::new(sequence)?;
                            let frame = binding.encode_request(&entry.request)?;
                            if frame.len() * 2 + limits.response_bytes > entry.bytes {
                                return Err(transport("request identifier growth exceeds reservation"));
                            }
                            if entry.bytes > limits.buffered_bytes - bytes { return Err(transport("client request byte capacity exhausted")); }
                            entry.deadline = Instant::now() + limits.request_timeout;
                            bytes += entry.bytes;
                            let message = connection::message(frame)?;
                            entry.attempted.store(entry.request.id.value(), Ordering::Release);
                            pending.insert(entry.request.id, entry);
                            send(&mut socket, message).await?;
                        }
                        Some(Command::Close) | None => {
                            send(&mut socket, Message::Close(None)).await?;
                            return Ok(());
                        },
                    }
                }
                _ = tick.tick() => {
                    for entry in pending.values_mut() {
                        let now = Instant::now();
                        if now >= entry.deadline {
                            entry.cancellation.request();
                            if let Some(reply) = entry.reply.take() { let _closed_receiver = reply.send(unavailable_response(&entry.request, true, "remote read timed out")); }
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
                        if entry.cancel_sent && now >= entry.deadline + HANDSHAKE_TIMEOUT {
                            return Err(transport("remote read did not acknowledge cancellation"));
                        }
                    }
                    heartbeat.tick(&mut socket).await?;
                }
            }
        }
    }.await;
    for (_, mut entry) in pending {
        if let Some(reply) = entry.reply.take() {
            let _closed_receiver = reply.send(unavailable_response(
                &entry.request,
                entry.attempted.load(Ordering::Acquire) != 0,
                "remote connection closed",
            ));
        }
    }
    result
}

fn unavailable_response<P, R>(
    request: &RpcRequest<P>,
    attempted: bool,
    reason: &'static str,
) -> Result<RpcResponse<R>> {
    if !attempted || !matches!(request.method, RpcMethod::RepositoryMutation | RpcMethod::HostClone)
    {
        return Err(transport(reason));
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
            code: RpcFailureCode::OutcomeUnknown,
            message: ProtocolText::try_from(
                "Request outcome is unknown; inspect repository state before retrying".to_owned(),
            )?,
        },
    }))
}

async fn shutdown_driver<P, R>(
    driver: &Mutex<Option<JoinHandle<Result<()>>>>,
    sender: &mpsc::Sender<Command<P, R>>,
) -> Result<()> {
    let mut retained = driver.lock().await;
    let handle = retained.as_mut().ok_or_else(|| transport("client driver already observed"))?;
    if !handle.is_finished() {
        match sender.send(Command::Close).await {
            Ok(()) => {}
            Err(mpsc::error::SendError(_closed_command)) => {}
        }
    }
    let outcome = handle.await;
    *retained = None;
    outcome.map_err(|_| transport("client driver join failed"))?
}

#[cfg(test)]
#[path = "../tests/private/client_shutdown.rs"]
mod shutdown_tests;
