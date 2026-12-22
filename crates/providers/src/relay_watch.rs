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
use serde::Deserialize;
use shared_errors::{Error, RelayWatchError, Result};
use shared_types::gitvane_account::{RelayWatchEvent, RepositoryHint};
use shared_types::provider::ProviderKind;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{
    Error as SocketError, Message,
    error::ProtocolError,
    handshake::{client::generate_key, derive_accept_key},
    protocol::{Role, WebSocketConfig, frame::coding::CloseCode},
};

use crate::gitvane_account::RelayOrigin;
use crate::oauth::secret::OAuthSecret;

pub const MAX_WATCH_MESSAGE_BYTES: usize = 16 * 1024;
pub const MAX_WATCH_ERROR_BODY_BYTES: usize = 256;
const MESSAGES_EXCEEDED_CLOSE_CODE: u16 = 4029;
const SYNC_PATH: &str = "v1/sync";
const WATCH: &str = r#"{"op":"watch"}"#;
const BEARER_PREFIX: &str = "Bearer ";
const LOOPBACK_HOST: &str = "localhost";
const WEBSOCKET: &str = "websocket";
const UPGRADE_CONNECTION: &str = "upgrade";
const WEBSOCKET_VERSION: &str = "13";

type Socket = WebSocketStream<reqwest::Upgraded>;

#[derive(Deserialize)]
struct WireEvent {
    ev: String,
}

#[derive(Deserialize)]
struct WireHint {
    provider: String,
    repo: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireError {
    #[serde(rename = "ev")]
    _event: String,
    code: String,
}

impl WireEvent {
    fn decode(text: &str, watching: bool) -> Result<Option<RelayWatchEvent>> {
        let wire: Self =
            serde_json::from_str(text).map_err(|_| failure(RelayWatchError::MalformedMessage))?;
        match wire.ev.as_str() {
            "watching" => Ok(Some(RelayWatchEvent::Watching)),
            "hint" => {
                let hint: WireHint = serde_json::from_str(text)
                    .map_err(|_| failure(RelayWatchError::MalformedMessage))?;
                let kind = match hint.provider.as_str() {
                    "github" => ProviderKind::GitHub,
                    "gitlab" => ProviderKind::GitLab,
                    _ => return Ok(None),
                };
                let remote_id = hint.repo.to_string();
                Ok(Some(RelayWatchEvent::Hint(RepositoryHint { kind, remote_id })))
            }
            "error" => {
                let error: WireError = serde_json::from_str(text)
                    .map_err(|_| failure(RelayWatchError::MalformedMessage))?;
                match error.code.as_str() {
                    "lagged" | "watch_lagged" => Ok(Some(RelayWatchEvent::Lagged)),
                    "sync_messages_exceeded" => Err(failure(RelayWatchError::MessagesExceeded)),
                    "pool_exhausted" => Err(failure(RelayWatchError::PoolExhausted)),
                    "internal" => Err(failure(RelayWatchError::Internal)),
                    "unauthorized" => Err(failure(RelayWatchError::Unauthorized)),
                    "malformed_message" if !watching => {
                        Err(failure(RelayWatchError::WatchNotSupported))
                    }
                    _ => Err(failure(RelayWatchError::Rejected)),
                }
            }
            "" => Err(failure(RelayWatchError::MalformedMessage)),
            _ => Ok(None),
        }
    }
}

pub struct RelayWatch {
    socket: Option<Socket>,
    idle_limit: Duration,
    watching: bool,
}

impl RelayWatch {
    pub async fn connect(
        origin: &RelayOrigin,
        token: &OAuthSecret,
        limits: &NetworkTimeouts,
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
            .max_message_size(Some(MAX_WATCH_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_WATCH_MESSAGE_BYTES));
        let socket = timeout(connect_limit, async {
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
            let stream = response.upgrade().await.map_err(http_failure)?;
            let mut socket =
                WebSocketStream::from_raw_socket(stream, Role::Client, Some(config)).await;
            socket.send(Message::Text(WATCH.into())).await.map_err(socket_failure)?;
            Ok(socket)
        })
        .await
        .map_err(|_| failure(RelayWatchError::ConnectTimeout))??;
        Ok(Self { socket: Some(socket), idle_limit, watching: false })
    }

    pub async fn next_event(&mut self) -> Result<Option<RelayWatchEvent>> {
        let result = self.receive().await;
        if !matches!(&result, Ok(Some(_))) {
            self.socket = None;
        }
        result
    }

    async fn receive(&mut self) -> Result<Option<RelayWatchEvent>> {
        let Some(socket) = self.socket.as_mut() else { return Ok(None) };
        let heartbeat = self.idle_limit / 2;
        let mut deadline = Instant::now() + heartbeat;
        let mut ping_sent = false;
        loop {
            let message = match timeout_at(deadline, socket.next()).await {
                Ok(message) => message,
                Err(_) if !ping_sent => {
                    deadline += heartbeat;
                    timeout_at(deadline, socket.send(Message::Ping(Vec::new().into())))
                        .await
                        .map_err(|_| failure(RelayWatchError::IdleTimeout))?
                        .map_err(socket_failure)?;
                    ping_sent = true;
                    continue;
                }
                Err(_) => return Err(failure(RelayWatchError::IdleTimeout)),
            };
            deadline = Instant::now() + heartbeat;
            ping_sent = false;
            match message {
                None => return Ok(None),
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
                    timeout_at(deadline, socket.flush())
                        .await
                        .map_err(|_| failure(RelayWatchError::IdleTimeout))?
                        .map_err(socket_failure)?;
                    return Ok(None);
                }
                Some(Err(SocketError::Protocol(ProtocolError::ResetWithoutClosingHandshake))) => {
                    return Ok(None);
                }
                Some(Err(error)) => return Err(socket_failure(error)),
                Some(Ok(Message::Text(text))) => {
                    let decoded = WireEvent::decode(&text, self.watching);
                    if matches!(
                        &decoded,
                        Err(Error::RelayWatch { reason: RelayWatchError::WatchNotSupported })
                    ) {
                        timeout_at(deadline, socket.close(None))
                            .await
                            .map_err(|_| failure(RelayWatchError::IdleTimeout))?
                            .map_err(socket_failure)?;
                    }
                    if let Some(event) = decoded? {
                        if matches!(event, RelayWatchEvent::Watching) {
                            self.watching = true;
                        }
                        return Ok(Some(event));
                    }
                }
                Some(Ok(Message::Ping(_))) => {
                    timeout_at(deadline, socket.flush())
                        .await
                        .map_err(|_| failure(RelayWatchError::IdleTimeout))?
                        .map_err(socket_failure)?;
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(_)) => return Err(failure(RelayWatchError::MalformedMessage)),
            }
        }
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

fn failure(reason: RelayWatchError) -> Error {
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
        if chunk.len() > MAX_WATCH_ERROR_BODY_BYTES - body.len() {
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
