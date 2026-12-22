use std::collections::VecDeque;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use git_engine::network_timeouts::NetworkTimeouts;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, RelayRefusal, RelaySpaceError, RelayWatchError, Result};
use shared_types::gitvane_account::RelayWatchEvent;
use team_docs::{MAX_ENTRY_BYTES, SpaceId};
use tokio::time::{Instant, sleep_until, timeout};
use uuid::Uuid;

use crate::gitvane_account::RelayOrigin;
use crate::oauth::secret::OAuthSecret;
use crate::relay_socket::{RelaySocket, failure};
use crate::relay_spaces::{canonical_id, space_uuid};
use crate::relay_watch::repository_hint;

pub const MAX_SESSION_MESSAGE_BYTES: usize = MAX_ENTRY_BYTES.div_ceil(3) * 4 + 4096;
pub const MAX_REPLACE_SEQS: usize = 1_000;
pub const LOG_PAGE_LIMIT: usize = 500;
pub const MAX_QUEUED_EVENTS: usize = 256;
pub const SPACE_MESSAGE_PACE: MessagePace =
    MessagePace { messages: 300, window: Duration::from_secs(60) };
const REPLY_LIMIT_MULTIPLE: u32 = 4;
const BLOB_HASH_LENGTH: usize = 64;

#[derive(Debug, Clone, Copy)]
pub struct MessagePace {
    pub messages: usize,
    pub window: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobHash(String);

impl BlobHash {
    pub fn parse(text: &str) -> Result<Self> {
        let valid = text.len() == BLOB_HASH_LENGTH
            && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if !valid {
            return Err(space_failure(RelaySpaceError::Malformed));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaClaim {
    Normal,
    OwnerReserve,
}

impl QuotaClaim {
    fn reserve(self) -> bool {
        self == Self::OwnerReserve
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub seq: i64,
    pub blob: BlobHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelaySessionEvent {
    Watch(RelayWatchEvent),
    Log { space: SpaceId },
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request<'a> {
    Put {
        space: String,
        data: String,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        reserve: bool,
    },
    Get {
        space: String,
        hash: &'a str,
    },
    Append {
        space: String,
        blob: &'a str,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        reserve: bool,
    },
    Subscribe {
        space: String,
        after: i64,
    },
    Replace {
        space: String,
        data: String,
        seqs: &'a [i64],
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        reserve: bool,
    },
    Watch,
}

#[derive(Deserialize)]
struct WireKind {
    ev: String,
}

#[derive(Deserialize)]
struct WirePut {
    hash: String,
}

#[derive(Deserialize)]
struct WireBlob {
    hash: String,
    data: String,
}

#[derive(Deserialize)]
struct WireAppended {
    seq: i64,
}

#[derive(Deserialize)]
struct WireEntry {
    seq: i64,
    blob: String,
}

#[derive(Deserialize)]
struct WireEntries {
    space: String,
    entries: Vec<WireEntry>,
}

#[derive(Deserialize)]
struct WireLog {
    space: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireError {
    #[serde(rename = "ev")]
    _event: String,
    code: String,
}

enum Answer {
    Watching,
    Put(BlobHash),
    Blob { hash: BlobHash, data: Vec<u8> },
    Appended(i64),
    Entries { space: SpaceId, entries: Vec<LogEntry> },
}

enum Incoming {
    Answer(Answer),
    Event(RelaySessionEvent),
    Ignored,
}

pub struct RelaySession {
    socket: Option<RelaySocket>,
    events: VecDeque<RelaySessionEvent>,
    sent: VecDeque<Instant>,
    pace: MessagePace,
}

impl RelaySession {
    pub async fn connect(
        origin: &RelayOrigin,
        token: &OAuthSecret,
        limits: &NetworkTimeouts,
        pace: MessagePace,
    ) -> Result<Self> {
        if pace.messages == 0 {
            return Err(failure(RelayWatchError::InvalidConfiguration));
        }
        let socket = RelaySocket::connect(origin, token, limits, MAX_SESSION_MESSAGE_BYTES).await?;
        let mut session =
            Self { socket: Some(socket), events: VecDeque::new(), sent: VecDeque::new(), pace };
        session
            .request(&Request::Watch, |answer| matches!(answer, Answer::Watching).then_some(()))
            .await?;
        queue(&mut session.events, RelaySessionEvent::Watch(RelayWatchEvent::Watching));
        Ok(session)
    }

    pub async fn put(
        &mut self,
        space: SpaceId,
        data: &[u8],
        claim: QuotaClaim,
    ) -> Result<BlobHash> {
        let request = Request::Put {
            space: space_uuid(space),
            data: encode_blob(data)?,
            reserve: claim.reserve(),
        };
        self.request(&request, |answer| match answer {
            Answer::Put(hash) => Some(hash),
            _ => None,
        })
        .await
    }

    pub async fn append(
        &mut self,
        space: SpaceId,
        blob: &BlobHash,
        claim: QuotaClaim,
    ) -> Result<i64> {
        let request = Request::Append {
            space: space_uuid(space),
            blob: blob.as_str(),
            reserve: claim.reserve(),
        };
        self.request(&request, appended).await
    }

    pub async fn get(&mut self, space: SpaceId, hash: &BlobHash) -> Result<Vec<u8>> {
        let request = Request::Get { space: space_uuid(space), hash: hash.as_str() };
        self.request(&request, |answer| match answer {
            Answer::Blob { hash: answered, data } if answered == *hash => Some(data),
            _ => None,
        })
        .await
    }

    pub async fn entries_after(&mut self, space: SpaceId, after: i64) -> Result<Vec<LogEntry>> {
        if after < 0 {
            return Err(space_failure(RelaySpaceError::Malformed));
        }
        let request = Request::Subscribe { space: space_uuid(space), after };
        self.request(&request, |answer| match answer {
            Answer::Entries { space: answered, entries } if answered == space => {
                ascending_after(&entries, after).then_some(entries)
            }
            _ => None,
        })
        .await
    }

    pub async fn replace(
        &mut self,
        space: SpaceId,
        data: &[u8],
        seqs: &[i64],
        claim: QuotaClaim,
    ) -> Result<i64> {
        if seqs.len() > MAX_REPLACE_SEQS {
            return Err(space_failure(RelaySpaceError::TooLarge));
        }
        let request = Request::Replace {
            space: space_uuid(space),
            data: encode_blob(data)?,
            seqs,
            reserve: claim.reserve(),
        };
        self.request(&request, appended).await
    }

    pub async fn next_event(&mut self) -> Result<Option<RelaySessionEvent>> {
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(event));
        }
        let result = self.receive_event().await;
        if !matches!(&result, Ok(Some(_))) {
            self.socket = None;
        }
        result
    }

    async fn receive_event(&mut self) -> Result<Option<RelaySessionEvent>> {
        let Some(socket) = self.socket.as_mut() else { return Ok(None) };
        while let Some(text) = socket.receive().await? {
            match decode(&text)? {
                Incoming::Event(event) => return Ok(Some(event)),
                Incoming::Answer(_) => return Err(space_failure(RelaySpaceError::Malformed)),
                Incoming::Ignored => {}
            }
        }
        Ok(None)
    }

    async fn request<T>(
        &mut self,
        request: &Request<'_>,
        accept: impl FnOnce(Answer) -> Option<T>,
    ) -> Result<T> {
        let text = serde_json::to_string(request)
            .map_err(|_| space_failure(RelaySpaceError::Malformed))?;
        self.pace().await;
        let mut socket = self.socket.take().ok_or_else(|| failure(RelayWatchError::Transport))?;
        let limit = socket.idle_limit().saturating_mul(REPLY_LIMIT_MULTIPLE);
        let answer = timeout(limit, exchange(&mut socket, &mut self.events, text, limit))
            .await
            .map_err(|_| failure(RelayWatchError::IdleTimeout))??;
        let value = accept(answer).ok_or_else(|| space_failure(RelaySpaceError::Malformed))?;
        self.socket = Some(socket);
        Ok(value)
    }

    async fn pace(&mut self) {
        if self.sent.len() >= self.pace.messages
            && let Some(oldest) = self.sent.front()
        {
            sleep_until(*oldest + self.pace.window).await;
            self.sent.pop_front();
        }
        self.sent.push_back(Instant::now());
    }
}

async fn exchange(
    socket: &mut RelaySocket,
    events: &mut VecDeque<RelaySessionEvent>,
    text: String,
    limit: Duration,
) -> Result<Answer> {
    socket.send(text, limit).await?;
    while let Some(text) = socket.receive().await? {
        match decode(&text)? {
            Incoming::Answer(answer) => return Ok(answer),
            Incoming::Event(event) => queue(events, event),
            Incoming::Ignored => {}
        }
    }
    Err(failure(RelayWatchError::Transport))
}

fn queue(events: &mut VecDeque<RelaySessionEvent>, event: RelaySessionEvent) {
    if events.contains(&event) {
        return;
    }
    if events.len() < MAX_QUEUED_EVENTS {
        events.push_back(event);
        return;
    }
    let watching = RelaySessionEvent::Watch(RelayWatchEvent::Watching);
    events.retain(|queued| *queued == watching);
    events.push_back(RelaySessionEvent::Watch(RelayWatchEvent::Lagged));
}

fn appended(answer: Answer) -> Option<i64> {
    match answer {
        Answer::Appended(seq) => Some(seq),
        _ => None,
    }
}

fn ascending_after(entries: &[LogEntry], after: i64) -> bool {
    entries.len() <= LOG_PAGE_LIMIT
        && entries
            .iter()
            .try_fold(after, |last, entry| (entry.seq > last).then_some(entry.seq))
            .is_some()
}

fn space_failure(reason: RelaySpaceError) -> Error {
    Error::RelaySpace { reason }
}

fn encode_blob(data: &[u8]) -> Result<String> {
    if data.len() > MAX_ENTRY_BYTES {
        return Err(space_failure(RelaySpaceError::TooLarge));
    }
    Ok(STANDARD.encode(data))
}

fn wire<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|_| space_failure(RelaySpaceError::Malformed))
}

fn wire_space(text: &str) -> Result<SpaceId> {
    canonical_id(text).map(|id: Uuid| SpaceId::from_bytes(id.into_bytes()))
}

fn checked_seq(seq: i64) -> Result<i64> {
    if seq <= 0 {
        return Err(space_failure(RelaySpaceError::Malformed));
    }
    Ok(seq)
}

fn decode(text: &str) -> Result<Incoming> {
    let answer = match wire::<WireKind>(text)?.ev.as_str() {
        "watching" => Answer::Watching,
        "put_ok" => Answer::Put(BlobHash::parse(&wire::<WirePut>(text)?.hash)?),
        "blob" => {
            let blob: WireBlob = wire(text)?;
            let data = STANDARD
                .decode(blob.data)
                .map_err(|_| space_failure(RelaySpaceError::Malformed))?;
            if data.len() > MAX_ENTRY_BYTES {
                return Err(space_failure(RelaySpaceError::TooLarge));
            }
            Answer::Blob { hash: BlobHash::parse(&blob.hash)?, data }
        }
        "appended" => Answer::Appended(checked_seq(wire::<WireAppended>(text)?.seq)?),
        "entries" => {
            let page: WireEntries = wire(text)?;
            let entries = page
                .entries
                .into_iter()
                .map(|entry| {
                    Ok(LogEntry {
                        seq: checked_seq(entry.seq)?,
                        blob: BlobHash::parse(&entry.blob)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Answer::Entries { space: wire_space(&page.space)?, entries }
        }
        "log" => {
            let space = wire_space(&wire::<WireLog>(text)?.space)?;
            return Ok(Incoming::Event(RelaySessionEvent::Log { space }));
        }
        "hint" => {
            return Ok(repository_hint(text)?.map_or(Incoming::Ignored, |hint| {
                Incoming::Event(RelaySessionEvent::Watch(RelayWatchEvent::Hint(hint)))
            }));
        }
        "error" => {
            let reason = RelaySpaceError::from_relay_code(&wire::<WireError>(text)?.code)?;
            return match reason {
                RelaySpaceError::Relay(RelayRefusal::Lagged | RelayRefusal::WatchLagged) => {
                    Ok(Incoming::Event(RelaySessionEvent::Watch(RelayWatchEvent::Lagged)))
                }
                _ => Err(space_failure(reason)),
            };
        }
        "" => return Err(space_failure(RelaySpaceError::Malformed)),
        _ => return Ok(Incoming::Ignored),
    };
    Ok(Incoming::Answer(answer))
}
