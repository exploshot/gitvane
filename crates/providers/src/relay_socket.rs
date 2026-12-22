use std::net::IpAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use git_engine::network_timeouts::{MAX_SERVER_TIMEOUT_MILLISECONDS, NetworkTimeouts};
use reqwest::{
    StatusCode,
    header::{
        AUTHORIZATION, CONNECTION, HeaderMap, HeaderValue, SEC_WEBSOCKET_ACCEPT,
        SEC_WEBSOCKET_EXTENSIONS, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_PROTOCOL, SEC_WEBSOCKET_VERSION,
        UPGRADE,
    },
};
use shared_errors::{Error, RelayWatchError, Result};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{
    Error as SocketError, Message, Utf8Bytes,
    error::ProtocolError,
    handshake::{client::generate_key, derive_accept_key},
    protocol::{Role, WebSocketConfig, frame::coding::CloseCode},
};

use crate::gitvane_account::RelayOrigin;
use crate::oauth::secret::OAuthSecret;

pub(crate) const MAX_UPGRADE_ERROR_BODY_BYTES: usize = 256;
const MESSAGES_EXCEEDED_CLOSE_CODE: u16 = 4029;
const SYNC_PATH: &str = "v1/sync";
const BEARER_PREFIX: &str = "Bearer ";
const LOOPBACK_HOST: &str = "localhost";
const WEBSOCKET: &str = "websocket";
const UPGRADE_CONNECTION: &str = "upgrade";
const WEBSOCKET_VERSION: &str = "13";

type Stream = WebSocketStream<reqwest::Upgraded>;

pub(crate) struct RelaySocket {
    stream: Stream,
    idle_limit: Duration,
    deadline: Option<Instant>,
    ping_sent: bool,
}

enum Received {
    Text(Utf8Bytes),
    Closed,
    Control,
}

impl RelaySocket {
    pub(crate) async fn connect(
        origin: &RelayOrigin,
        token: &OAuthSecret,
        limits: &NetworkTimeouts,
        max_message_bytes: usize,
        hello: Option<&str>,
    ) -> Result<Self> {
        let connect_limit = checked_limit(limits.connect_milliseconds)?;
        let idle_limit = checked_limit(limits.server_milliseconds)?;
        let url = origin
            .url()
            .join(SYNC_PATH)
            .map_err(|_| failure(RelayWatchError::InvalidConfiguration))?;
        if url.scheme() != "https" && !(url.scheme() == "http" && loopback(&url)) {
            return Err(failure(RelayWatchError::InvalidConfiguration));
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .http1_only()
            .connect_timeout(connect_limit)
            .timeout(connect_limit)
            .build()
            .map_err(|_| failure(RelayWatchError::InvalidConfiguration))?;
        let mut authorization =
            HeaderValue::from_str(&format!("{BEARER_PREFIX}{}", token.expose()))
                .map_err(|_| failure(RelayWatchError::InvalidConfiguration))?;
        authorization.set_sensitive(true);
        let config = WebSocketConfig::default()
            .max_message_size(Some(max_message_bytes))
            .max_frame_size(Some(max_message_bytes));
        let stream = timeout(connect_limit, async {
            let key = generate_key();
            let response = client
                .get(url)
                .header(AUTHORIZATION, authorization)
                .header(CONNECTION, UPGRADE_CONNECTION)
                .header(UPGRADE, WEBSOCKET)
                .header(SEC_WEBSOCKET_VERSION, WEBSOCKET_VERSION)
                .header(SEC_WEBSOCKET_KEY, &key)
                .send()
                .await
                .map_err(http_failure)?;
            if response.status() != StatusCode::SWITCHING_PROTOCOLS {
                return Err(upgrade_failure(response).await?);
            }
            validate_upgrade(response.headers(), &key)?;
            let upgraded = response.upgrade().await.map_err(http_failure)?;
            let mut stream =
                WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(config)).await;
            if let Some(hello) = hello {
                stream.send(Message::Text(hello.into())).await.map_err(socket_failure)?;
            }
            Ok(stream)
        })
        .await
        .map_err(|_| failure(RelayWatchError::ConnectTimeout))??;
        Ok(Self { stream, idle_limit, deadline: None, ping_sent: false })
    }

    pub(crate) fn idle_limit(&self) -> Duration {
        self.idle_limit
    }

    pub(crate) async fn send(&mut self, text: String, limit: Duration) -> Result<()> {
        timeout(limit, self.stream.send(Message::Text(text.into())))
            .await
            .map_err(|_| failure(RelayWatchError::IdleTimeout))?
            .map_err(socket_failure)
    }

    pub(crate) async fn close(&mut self) -> Result<()> {
        timeout(self.idle_limit / 2, self.stream.close(None))
            .await
            .map_err(|_| failure(RelayWatchError::IdleTimeout))?
            .map_err(socket_failure)
    }

    pub(crate) async fn receive(&mut self) -> Result<Option<Utf8Bytes>> {
        let heartbeat = self.idle_limit / 2;
        loop {
            let deadline = *self.deadline.get_or_insert_with(|| Instant::now() + heartbeat);
            match timeout_at(deadline, self.stream.next()).await {
                Ok(message) => match self.read(message).await? {
                    Received::Text(text) => return Ok(Some(text)),
                    Received::Closed => return Ok(None),
                    Received::Control => {}
                },
                Err(_) if !self.ping_sent => {
                    let deadline = Instant::now() + heartbeat;
                    self.deadline = Some(deadline);
                    self.ping_sent = true;
                    timeout_at(deadline, self.stream.send(Message::Ping(Vec::new().into())))
                        .await
                        .map_err(|_| failure(RelayWatchError::IdleTimeout))?
                        .map_err(socket_failure)?;
                }
                Err(_) => return Err(failure(RelayWatchError::IdleTimeout)),
            }
        }
    }

    pub(crate) async fn next_message(&mut self) -> Result<Option<Utf8Bytes>> {
        loop {
            let message = self.stream.next().await;
            match self.read(message).await? {
                Received::Text(text) => return Ok(Some(text)),
                Received::Closed => return Ok(None),
                Received::Control => {}
            }
        }
    }

    async fn read(
        &mut self,
        message: Option<std::result::Result<Message, SocketError>>,
    ) -> Result<Received> {
        let deadline = Instant::now() + self.idle_limit / 2;
        self.deadline = Some(deadline);
        self.ping_sent = false;
        match message {
            None => Ok(Received::Closed),
            Some(Ok(Message::Close(frame))) => {
                if let Some(frame) = frame {
                    match frame.code {
                        CloseCode::Normal | CloseCode::Away | CloseCode::Restart => {}
                        CloseCode::Size => {
                            return Err(failure(RelayWatchError::MessageTooLarge));
                        }
                        code if u16::from(code) == MESSAGES_EXCEEDED_CLOSE_CODE => {
                            return Err(failure(RelayWatchError::MessagesExceeded));
                        }
                        _ => return Err(failure(RelayWatchError::Rejected)),
                    }
                }
                self.flush(deadline).await?;
                Ok(Received::Closed)
            }
            Some(Err(SocketError::Protocol(ProtocolError::ResetWithoutClosingHandshake))) => {
                Ok(Received::Closed)
            }
            Some(Err(error)) => Err(socket_failure(error)),
            Some(Ok(Message::Text(text))) => Ok(Received::Text(text)),
            Some(Ok(Message::Ping(_))) => {
                self.flush(deadline).await?;
                Ok(Received::Control)
            }
            Some(Ok(Message::Pong(_))) => Ok(Received::Control),
            Some(Ok(_)) => Err(failure(RelayWatchError::MalformedMessage)),
        }
    }

    async fn flush(&mut self, deadline: Instant) -> Result<()> {
        timeout_at(deadline, self.stream.flush())
            .await
            .map_err(|_| failure(RelayWatchError::IdleTimeout))?
            .map_err(socket_failure)
    }
}

fn checked_limit(milliseconds: i32) -> Result<Duration> {
    if !(1..=MAX_SERVER_TIMEOUT_MILLISECONDS).contains(&milliseconds) {
        return Err(failure(RelayWatchError::InvalidConfiguration));
    }
    Ok(Duration::from_millis(milliseconds as u64))
}

fn loopback(url: &reqwest::Url) -> bool {
    match url.host_str() {
        Some(LOOPBACK_HOST) => true,
        Some(host) => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback()),
        None => false,
    }
}

fn socket_failure(error: SocketError) -> Error {
    let reason = match error {
        SocketError::Capacity(_) => RelayWatchError::MessageTooLarge,
        SocketError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => {
            RelayWatchError::Transport
        }
        SocketError::Utf8(_) | SocketError::Protocol(_) => RelayWatchError::MalformedMessage,
        _ => RelayWatchError::Transport,
    };
    failure(reason)
}

pub(crate) fn failure(reason: RelayWatchError) -> Error {
    Error::RelayWatch { reason }
}

fn http_failure(error: reqwest::Error) -> Error {
    failure(if error.is_timeout() {
        RelayWatchError::ConnectTimeout
    } else {
        RelayWatchError::Transport
    })
}

fn validate_upgrade(headers: &HeaderMap, key: &str) -> Result<()> {
    let accept = derive_accept_key(key.as_bytes());
    let valid = headers
        .get(UPGRADE)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(WEBSOCKET.as_bytes()))
        && headers.get(CONNECTION).is_some_and(|value| {
            value.to_str().is_ok_and(|value| {
                value.split(',').any(|part| part.trim().eq_ignore_ascii_case(UPGRADE_CONNECTION))
            })
        })
        && headers
            .get(SEC_WEBSOCKET_ACCEPT)
            .is_some_and(|value| value.as_bytes() == accept.as_bytes())
        && headers.get_all(SEC_WEBSOCKET_ACCEPT).iter().count() == 1
        && !headers.contains_key(SEC_WEBSOCKET_PROTOCOL)
        && !headers.contains_key(SEC_WEBSOCKET_EXTENSIONS);
    if !valid {
        return Err(failure(RelayWatchError::MalformedMessage));
    }
    Ok(())
}

async fn upgrade_failure(mut response: reqwest::Response) -> Result<Error> {
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED {
        return Ok(failure(RelayWatchError::Unauthorized));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(http_failure)? {
        if chunk.len() > MAX_UPGRADE_ERROR_BODY_BYTES - body.len() {
            return Err(failure(RelayWatchError::MessageTooLarge));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(failure(match (status, body.as_slice()) {
        (StatusCode::TOO_MANY_REQUESTS, b"sync_sessions_exceeded") => {
            RelayWatchError::SessionsExceeded
        }
        _ => RelayWatchError::Rejected,
    }))
}
