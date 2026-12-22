use git_engine::network_timeouts::NetworkTimeouts;
use serde::Deserialize;
use shared_errors::{Error, RelayWatchError, Result};
use shared_types::gitvane_account::{RelayWatchEvent, RepositoryHint};
use shared_types::provider::ProviderKind;

use crate::gitvane_account::RelayOrigin;
use crate::oauth::secret::OAuthSecret;
use crate::relay_socket::{MAX_UPGRADE_ERROR_BODY_BYTES, RelaySocket, failure};

pub const MAX_WATCH_MESSAGE_BYTES: usize = 16 * 1024;
pub const MAX_WATCH_ERROR_BODY_BYTES: usize = MAX_UPGRADE_ERROR_BODY_BYTES;
const WATCH: &str = r#"{"op":"watch"}"#;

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
            "hint" => Ok(repository_hint(text)?.map(RelayWatchEvent::Hint)),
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

pub(crate) fn repository_hint(text: &str) -> Result<Option<RepositoryHint>> {
    let hint: WireHint =
        serde_json::from_str(text).map_err(|_| failure(RelayWatchError::MalformedMessage))?;
    let kind = match hint.provider.as_str() {
        "github" => ProviderKind::GitHub,
        "gitlab" => ProviderKind::GitLab,
        _ => return Ok(None),
    };
    Ok(Some(RepositoryHint { kind, remote_id: hint.repo.to_string() }))
}

pub struct RelayWatch {
    socket: Option<RelaySocket>,
    watching: bool,
}

impl RelayWatch {
    pub async fn connect(
        origin: &RelayOrigin,
        token: &OAuthSecret,
        limits: &NetworkTimeouts,
    ) -> Result<Self> {
        let mut socket =
            RelaySocket::connect(origin, token, limits, MAX_WATCH_MESSAGE_BYTES).await?;
        socket.send(WATCH.to_owned(), socket.idle_limit()).await?;
        Ok(Self { socket: Some(socket), watching: false })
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
        while let Some(text) = socket.receive().await? {
            let decoded = WireEvent::decode(&text, self.watching);
            if matches!(
                &decoded,
                Err(Error::RelayWatch { reason: RelayWatchError::WatchNotSupported })
            ) {
                socket.close().await?;
            }
            if let Some(event) = decoded? {
                if matches!(event, RelayWatchEvent::Watching) {
                    self.watching = true;
                }
                return Ok(Some(event));
            }
        }
        Ok(None)
    }
}
