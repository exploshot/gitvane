use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use shared_errors::{Error, Result};
use shared_types::remote_protocol::{
    MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, MIN_FRAME_BYTES, RpcMethod, RpcOperation,
};
use subtle::ConstantTimeEq;
use tokio::net::UnixStream;
use tokio::sync::Notify;
use tokio::time::{Instant, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::error::{Error as WebSocketError, ProtocolError};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

pub(crate) const ENDPOINT: &str = "/gitvane";
pub(crate) const CLIENT_URL: &str = "ws://localhost/gitvane";
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const TICK: Duration = Duration::from_millis(50);
pub(crate) const REQUEST_BUFFER_COPIES: usize = 2;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const PONG_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PENDING: usize = 32;
const MAX_BUFFERED_BYTES: usize = 128 * 1024 * 1024;
const SECRET_BYTES: usize = 32;
const BEARER_PREFIX: &[u8] = b"Bearer ";
const HEX: &[u8] = b"0123456789abcdef";

pub(crate) fn waits_while_connected(method: RpcMethod) -> bool {
    matches!(method, RpcMethod::RepositoryMutation | RpcMethod::RepositoryTransport)
}

pub(crate) type Socket = WebSocketStream<UnixStream>;

#[derive(Clone)]
pub struct AuthSecret([u8; SECRET_BYTES]);

impl AuthSecret {
    pub fn generate() -> Result<Self> {
        let mut bytes = [0; SECRET_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| transport("secure randomness unavailable"))?;
        Ok(Self(bytes))
    }

    pub fn from_bytes(bytes: [u8; SECRET_BYTES]) -> Self {
        Self(bytes)
    }

    pub(crate) fn identifier(&self) -> String {
        let mut identifier = String::with_capacity(SECRET_BYTES * 2);
        for byte in self.0 {
            identifier.push(HEX[(byte >> 4) as usize] as char);
            identifier.push(HEX[(byte & 15) as usize] as char);
        }
        identifier
    }

    pub(crate) fn header(&self) -> Vec<u8> {
        let mut header = BEARER_PREFIX.to_vec();
        for byte in self.0 {
            header.push(HEX[(byte >> 4) as usize]);
            header.push(HEX[(byte & 15) as usize]);
        }
        header
    }

    pub(crate) fn matches(&self, value: &[u8]) -> bool {
        self.header().ct_eq(value).into()
    }
}

#[derive(Debug, Clone)]
pub struct TransportLimits {
    pub pending: usize,
    pub buffered_bytes: usize,
    pub request_bytes: usize,
    pub response_bytes: usize,
    pub request_timeout: Duration,
}

impl Default for TransportLimits {
    fn default() -> Self {
        Self {
            pending: MAX_PENDING,
            buffered_bytes: MAX_BUFFERED_BYTES,
            request_bytes: MAX_REQUEST_BYTES,
            response_bytes: MAX_RESPONSE_BYTES,
            request_timeout: REQUEST_TIMEOUT,
        }
    }
}

impl TransportLimits {
    pub(crate) fn reserved_response_bytes(&self, operation: &impl RpcOperation) -> usize {
        operation
            .expected_response_bytes()
            .map_or(self.response_bytes, |expected| expected.min(self.response_bytes))
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.pending == 0
            || self.pending > MAX_PENDING
            || !(MIN_FRAME_BYTES..=MAX_REQUEST_BYTES).contains(&self.request_bytes)
            || !(MIN_FRAME_BYTES..=MAX_RESPONSE_BYTES).contains(&self.response_bytes)
            || self.buffered_bytes < self.response_bytes + self.request_bytes * 2
            || self.buffered_bytes > MAX_BUFFERED_BYTES
            || self.request_timeout.is_zero()
            || self.request_timeout > REQUEST_TIMEOUT
        {
            return Err(transport("invalid transport limits"));
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<CancelState>);

#[derive(Default)]
struct CancelState {
    requested: AtomicBool,
    notify: Notify,
}

impl Cancellation {
    pub fn requested(&self) -> bool {
        self.0.requested.load(Ordering::Acquire)
    }

    pub fn request(&self) {
        self.0.requested.store(true, Ordering::Release);
        self.0.notify.notify_waiters();
    }

    pub fn reset(&self) {
        self.0.requested.store(false, Ordering::Release);
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.0.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.requested() {
                return;
            }
            notified.await;
        }
    }
}

pub(crate) struct CancelOnDrop(pub(crate) Cancellation);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

pub(crate) enum HeartbeatTick {
    Alive,
    PongTimedOut,
}

pub(crate) struct Heartbeat {
    next: Instant,
    awaiting: Option<(Vec<u8>, Instant)>,
    sequence: u64,
}

impl Heartbeat {
    pub(crate) fn new() -> Self {
        Self { next: Instant::now() + HEARTBEAT_INTERVAL, awaiting: None, sequence: 0 }
    }

    pub(crate) async fn tick(&mut self, socket: &mut Socket) -> Result<HeartbeatTick> {
        let now = Instant::now();
        if self.awaiting.as_ref().is_some_and(|(_, sent)| now.duration_since(*sent) >= PONG_TIMEOUT)
        {
            return Ok(HeartbeatTick::PongTimedOut);
        }
        if now >= self.next && self.awaiting.is_none() {
            self.sequence = self
                .sequence
                .checked_add(1)
                .ok_or_else(|| transport("heartbeat sequence exhausted"))?;
            let payload = self.sequence.to_be_bytes().to_vec();
            send(socket, Message::Ping(payload.clone().into())).await?;
            self.awaiting = Some((payload, now));
            self.next = now + HEARTBEAT_INTERVAL;
        }
        Ok(HeartbeatTick::Alive)
    }

    pub(crate) fn pong(&mut self, payload: &[u8]) -> Result<()> {
        match &self.awaiting {
            Some((expected, _)) if expected == payload => {
                self.awaiting = None;
                Ok(())
            }
            _ => Err(transport("unexpected heartbeat response")),
        }
    }
}

pub(crate) fn check_peer(stream: &UnixStream) -> Result<()> {
    let peer = stream.peer_cred().map_err(|_| transport("peer credentials unavailable"))?;
    if peer.uid() != rustix::process::geteuid().as_raw() {
        return Err(transport("private socket peer is not the current user"));
    }
    Ok(())
}

pub(crate) fn config(maximum: usize) -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(maximum))
        .max_frame_size(Some(maximum))
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_RESPONSE_BYTES + MIN_FRAME_BYTES)
}

pub(crate) async fn send(socket: &mut Socket, message: Message) -> Result<()> {
    timeout(HANDSHAKE_TIMEOUT, socket.send(message))
        .await
        .map_err(|_| Error::RemotePeerClosed)?
        .map_err(|error| socket_failure(error, "socket write failed"))
}

pub(crate) async fn text(socket: &mut Socket) -> Result<Vec<u8>> {
    match timeout(HANDSHAKE_TIMEOUT, socket.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => Ok(text.as_bytes().to_vec()),
        Ok(Some(Ok(Message::Close(_))) | None) => Err(Error::RemotePeerClosed),
        Ok(Some(Err(error))) => {
            Err(socket_failure(error, "expected a bounded handshake text frame"))
        }
        _ => Err(transport("expected a bounded handshake text frame")),
    }
}

pub(crate) fn socket_failure(error: WebSocketError, reason: &'static str) -> Error {
    match error {
        WebSocketError::ConnectionClosed
        | WebSocketError::Protocol(
            ProtocolError::HandshakeIncomplete | ProtocolError::ResetWithoutClosingHandshake,
        ) => Error::RemotePeerClosed,
        WebSocketError::Io(source)
            if matches!(
                source.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
            ) =>
        {
            Error::RemotePeerClosed
        }
        _ => transport(reason),
    }
}

pub(crate) fn transport(reason: &'static str) -> Error {
    Error::RemoteTransport { reason }
}

pub(crate) fn message(bytes: Vec<u8>) -> Result<Message> {
    let text = String::from_utf8(bytes).map_err(|_| transport("serialized frame is not UTF-8"))?;
    Ok(Message::Text(text.into()))
}
