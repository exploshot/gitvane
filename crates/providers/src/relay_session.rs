use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use git_engine::network_timeouts::NetworkTimeouts;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, RelayRefusal, RelaySpaceError, RelayWatchError, Result};
use shared_types::gitvane_account::{RelayWatchEvent, RepositoryHint};
use shared_types::{QuotaClaim, provider::ProviderKind};
use team_docs::{MAX_ENTRY_BYTES, RelayedPresence, SpaceId, encode_hex};
use tokio::sync::{Mutex, mpsc};
use tokio::time::{Instant, sleep_until, timeout};

use crate::gitvane_account::RelayOrigin;
use crate::oauth::secret::OAuthSecret;
use crate::relay_socket::{RelaySocket, failure};
use crate::relay_spaces::{canonical_id, malformed, space_field, space_uuid};

pub const MAX_SESSION_MESSAGE_BYTES: usize = MAX_ENTRY_BYTES.div_ceil(3) * 4 + 4096;
pub const MAX_REPLACE_SEQS: usize = 1_000;
pub const LOG_PAGE_LIMIT: usize = 500;
pub const MAX_QUEUED_EVENTS: usize = 256;
pub const SPACE_MESSAGE_PACE: MessagePace =
    MessagePace { messages: 300, window: Duration::from_secs(60) };
const RELIED_ENTRIES_FEATURE: &str = "replace_relies_on";
const PRESENCE_FEATURE: &str = "presence";
const CODE_INDEX_FEATURE: &str = "code_index";
const MAX_INDEX_BATCH: usize = 500;
const MAX_PRESENCE_BYTES: usize = 512;
const MAX_PRESENCE_TEXT_BYTES: usize = MAX_PRESENCE_BYTES.div_ceil(3) * 4;
const UNUSABLE_PRESENCE: &str = "a presence frame of the relay was dropped";
const REPLY_LIMIT_MULTIPLE: u32 = 4;
const BLOB_HASH_BYTES: usize = 32;
const HEX_DIGITS_PER_BYTE: usize = 2;
const HEX_RADIX: u32 = 16;

#[derive(Debug, Clone, Copy)]
pub struct MessagePace {
    pub messages: usize,
    pub window: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BlobHash(String);

impl BlobHash {
    pub fn parse(text: &str) -> Result<Self> {
        let valid = text.len() == BLOB_HASH_BYTES * HEX_DIGITS_PER_BYTE
            && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if !valid {
            return Err(malformed());
        }
        Ok(Self(text.to_owned()))
    }

    pub fn from_bytes(bytes: &[u8; BLOB_HASH_BYTES]) -> Self {
        Self(encode_hex(bytes))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn to_bytes(&self) -> Result<[u8; BLOB_HASH_BYTES]> {
        let mut bytes = [0; BLOB_HASH_BYTES];
        for (index, byte) in bytes.iter_mut().enumerate() {
            let start = index * HEX_DIGITS_PER_BYTE;
            *byte = u8::from_str_radix(&self.0[start..start + HEX_DIGITS_PER_BYTE], HEX_RADIX)
                .map_err(|_| malformed())?;
        }
        Ok(bytes)
    }
}

impl From<BlobHash> for String {
    fn from(hash: BlobHash) -> Self {
        hash.0
    }
}

impl TryFrom<String> for BlobHash {
    type Error = Error;

    fn try_from(text: String) -> Result<Self> {
        Self::parse(&text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LogEntry {
    pub seq: i64,
    pub blob: BlobHash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub id: BlobHash,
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
        relies_on: &'a [i64],
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        reserve: bool,
    },
    IndexPut {
        space: String,
        entries: &'a [IndexEntry],
    },
    IndexGet {
        space: String,
        ids: &'a [BlobHash],
    },
    Watch,
    Presence {
        space: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        data: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
enum Wire {
    Watching {
        #[serde(default)]
        features: Vec<String>,
    },
    PutOk {
        hash: BlobHash,
    },
    Blob {
        hash: BlobHash,
        data: String,
    },
    Appended {
        seq: i64,
    },
    Entries {
        #[serde(deserialize_with = "space_field")]
        space: SpaceId,
        entries: Vec<LogEntry>,
    },
    Log {
        #[serde(deserialize_with = "space_field")]
        space: SpaceId,
    },
    IndexOk,
    Index {
        entries: Vec<IndexEntry>,
    },
    Hint {
        provider: String,
        repo: i64,
    },
    Spaces,
    Presence {
        space: String,
        device: String,
        data: Option<String>,
    },
    Error {
        code: String,
    },
    #[serde(other)]
    Other,
}

enum Incoming {
    Answer(Wire),
    Event(RelaySessionEvent),
    Refused(String),
    Presence(RelayedPresence),
    Ignored,
}

#[derive(Clone)]
pub(crate) struct MessagePacer {
    pace: MessagePace,
    sent: Arc<Mutex<VecDeque<Instant>>>,
}

impl MessagePacer {
    pub(crate) fn new(pace: MessagePace) -> Self {
        Self { pace, sent: Arc::default() }
    }

    async fn admit(&self) {
        let mut sent = self.sent.lock().await;
        if sent.len() >= self.pace.messages
            && let Some(oldest) = sent.front()
        {
            sleep_until(*oldest + self.pace.window).await;
            sent.pop_front();
        }
        sent.push_back(Instant::now());
    }
}

pub struct RelaySession {
    socket: Option<RelaySocket>,
    events: VecDeque<RelaySessionEvent>,
    pacer: MessagePacer,
    checks_relied_entries: bool,
    offers_presence: bool,
    offers_code_index: bool,
    presence: Option<mpsc::Sender<RelayedPresence>>,
}

impl RelaySession {
    pub(crate) async fn connect(
        origin: &RelayOrigin,
        token: &OAuthSecret,
        limits: &NetworkTimeouts,
        pacer: MessagePacer,
    ) -> Result<Self> {
        if pacer.pace.messages == 0 {
            return Err(failure(RelayWatchError::InvalidConfiguration));
        }
        let socket = RelaySocket::connect(origin, token, limits, MAX_SESSION_MESSAGE_BYTES).await?;
        let mut session = Self {
            socket: Some(socket),
            events: VecDeque::new(),
            pacer,
            checks_relied_entries: false,
            offers_presence: false,
            offers_code_index: false,
            presence: None,
        };
        let features = session
            .request(&Request::Watch, watch_refusal, |answer| match answer {
                Wire::Watching { features } => Some(features),
                _ => None,
            })
            .await?;
        let offered = |wanted: &str| features.iter().any(|feature| feature == wanted);
        session.checks_relied_entries = offered(RELIED_ENTRIES_FEATURE);
        session.offers_presence = offered(PRESENCE_FEATURE);
        session.offers_code_index = offered(CODE_INDEX_FEATURE);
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
            reserve: claim == QuotaClaim::OwnerReserve,
        };
        self.request(&request, space_refusal, |answer| match answer {
            Wire::PutOk { hash } => Some(hash),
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
            reserve: claim == QuotaClaim::OwnerReserve,
        };
        self.request(&request, space_refusal, appended).await
    }

    pub async fn get(&mut self, space: SpaceId, hash: &BlobHash) -> Result<Vec<u8>> {
        let request = Request::Get { space: space_uuid(space), hash: hash.as_str() };
        let bytes = self
            .request(&request, space_refusal, |answer| match answer {
                Wire::Blob { hash: answered, data } if answered == *hash => {
                    STANDARD.decode(data).ok().filter(|bytes| bytes.len() <= MAX_ENTRY_BYTES)
                }
                _ => None,
            })
            .await?;
        if blake3::hash(&bytes).to_hex().as_str() != hash.as_str() {
            self.socket = None;
            return Err(Error::RelaySpace { reason: RelaySpaceError::WrongContent });
        }
        Ok(bytes)
    }

    pub async fn entries_after(&mut self, space: SpaceId, after: i64) -> Result<Vec<LogEntry>> {
        if after < 0 {
            return Err(malformed());
        }
        let request = Request::Subscribe { space: space_uuid(space), after };
        self.request(&request, space_refusal, |answer| match answer {
            Wire::Entries { space: answered, entries } if answered == space => {
                ascending_after(&entries, after).then_some(entries)
            }
            _ => None,
        })
        .await
    }

    pub fn offers_code_index(&self) -> bool {
        self.offers_code_index
    }

    pub async fn index_put(&mut self, space: SpaceId, entries: &[IndexEntry]) -> Result<()> {
        if entries.len() > MAX_INDEX_BATCH {
            return Err(Error::RelaySpace { reason: RelaySpaceError::TooLarge });
        }
        let request = Request::IndexPut { space: space_uuid(space), entries };
        self.request(&request, space_refusal, |answer| {
            matches!(answer, Wire::IndexOk).then_some(())
        })
        .await
    }

    pub async fn index_get(&mut self, space: SpaceId, ids: &[BlobHash]) -> Result<Vec<IndexEntry>> {
        let mut found = Vec::new();
        for batch in ids.chunks(MAX_INDEX_BATCH) {
            let request = Request::IndexGet { space: space_uuid(space), ids: batch };
            let entries = self
                .request(&request, space_refusal, |answer| match answer {
                    Wire::Index { entries } => answers_only(&entries, batch).then_some(entries),
                    _ => None,
                })
                .await?;
            found.extend(entries);
        }
        Ok(found)
    }

    pub fn hand_presence_to(&mut self, sink: mpsc::Sender<RelayedPresence>) -> bool {
        self.presence = Some(sink);
        self.offers_presence
    }

    pub async fn send_presence(&mut self, space: SpaceId, data: Option<&[u8]>) -> Result<()> {
        if !self.offers_presence {
            return Ok(());
        }
        if data.is_some_and(|data| data.len() > MAX_PRESENCE_BYTES) {
            return Err(Error::RelaySpace { reason: RelaySpaceError::TooLarge });
        }
        let data = data.map(|data| STANDARD.encode(data));
        let request = Request::Presence { space: space_uuid(space), data };
        let text = serde_json::to_string(&request).map_err(|_| malformed())?;
        let socket = self.socket.as_mut().ok_or_else(|| failure(RelayWatchError::Transport))?;
        let limit = socket.idle_limit();
        let sent = socket.send(text, limit).await;
        if sent.is_err() {
            self.socket = None;
        }
        sent
    }

    pub fn checks_relied_entries(&self) -> bool {
        self.checks_relied_entries
    }

    pub async fn replace(
        &mut self,
        space: SpaceId,
        data: &[u8],
        seqs: &[i64],
        relies_on: &[i64],
        claim: QuotaClaim,
    ) -> Result<i64> {
        if !self.checks_relied_entries {
            return Err(Error::RelaySpace { reason: RelaySpaceError::OutdatedRelay });
        }
        if seqs.len() > MAX_REPLACE_SEQS || relies_on.len() > MAX_REPLACE_SEQS {
            return Err(Error::RelaySpace { reason: RelaySpaceError::TooLarge });
        }
        let distinct = seqs.iter().chain(relies_on).collect::<BTreeSet<_>>().len();
        if seqs.is_empty() || distinct != seqs.len() + relies_on.len() {
            return Err(malformed());
        }
        let request = Request::Replace {
            space: space_uuid(space),
            data: encode_blob(data)?,
            seqs,
            relies_on,
            reserve: claim == QuotaClaim::OwnerReserve,
        };
        self.request(&request, space_refusal, appended).await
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

    pub fn take_hints(&mut self) -> Vec<RepositoryHint> {
        let mut hints = Vec::new();
        self.events.retain(|event| match event {
            RelaySessionEvent::Watch(RelayWatchEvent::Hint(hint)) => {
                hints.push(hint.clone());
                false
            }
            _ => true,
        });
        hints
    }

    async fn receive_event(&mut self) -> Result<Option<RelaySessionEvent>> {
        let Some(socket) = self.socket.as_mut() else { return Ok(None) };
        while let Some(text) = socket.receive().await? {
            match decode(&text)? {
                Incoming::Event(event) => return Ok(Some(event)),
                Incoming::Refused(code) => return Err(failure(refusal(&code, true))),
                Incoming::Answer(_) => return Err(malformed()),
                Incoming::Presence(frame) => hand_over(self.presence.as_ref(), frame),
                Incoming::Ignored => {}
            }
        }
        Ok(None)
    }

    async fn request<T>(
        &mut self,
        request: &Request<'_>,
        refused: fn(&str) -> Error,
        accept: impl FnOnce(Wire) -> Option<T>,
    ) -> Result<T> {
        if self.socket.is_none() {
            return Err(failure(RelayWatchError::Transport));
        }
        let text = serde_json::to_string(request).map_err(|_| malformed())?;
        self.pacer.admit().await;
        let mut socket = self.socket.take().ok_or_else(|| failure(RelayWatchError::Transport))?;
        let limit = socket.idle_limit().saturating_mul(REPLY_LIMIT_MULTIPLE);
        let inboxes = (&mut self.events, self.presence.as_ref());
        let exchanged = exchange(&mut socket, inboxes, text, limit, refused);
        let answer = timeout(limit, exchanged)
            .await
            .map_err(|_| failure(RelayWatchError::IdleTimeout))??;
        let value = accept(answer).ok_or_else(malformed)?;
        self.socket = Some(socket);
        Ok(value)
    }
}

async fn exchange(
    socket: &mut RelaySocket,
    (events, presence): (&mut VecDeque<RelaySessionEvent>, Option<&mpsc::Sender<RelayedPresence>>),
    text: String,
    limit: Duration,
    refused: fn(&str) -> Error,
) -> Result<Wire> {
    socket.send(text, limit).await?;
    while let Some(text) = socket.next_message().await? {
        match decode(&text)? {
            Incoming::Answer(answer) => return Ok(answer),
            Incoming::Event(event) => queue(events, event),
            Incoming::Refused(code) => return Err(refused(&code)),
            Incoming::Presence(frame) => hand_over(presence, frame),
            Incoming::Ignored => {}
        }
    }
    Err(failure(RelayWatchError::Transport))
}

fn hand_over(sink: Option<&mpsc::Sender<RelayedPresence>>, frame: RelayedPresence) {
    if sink.is_some_and(|sink| sink.try_send(frame).is_err()) {
        tracing::debug!("{UNUSABLE_PRESENCE}");
    }
}

fn relayed_presence(space: &str, device: &str, data: Option<String>) -> Option<RelayedPresence> {
    let space = SpaceId::from_bytes(canonical_id(space).ok()?.into_bytes());
    let device = canonical_id(device).ok()?.to_string();
    let data = match data {
        Some(text) if text.len() <= MAX_PRESENCE_TEXT_BYTES => {
            Some(STANDARD.decode(text).ok().filter(|data| data.len() <= MAX_PRESENCE_BYTES)?)
        }
        Some(_) => return None,
        None => None,
    };
    Some(RelayedPresence { space, device, data })
}

fn repository_hint(provider: &str, repo: i64) -> Option<RepositoryHint> {
    let kind = match provider {
        "github" => ProviderKind::GitHub,
        "gitlab" => ProviderKind::GitLab,
        "forgejo" => ProviderKind::Forgejo,
        _ => return None,
    };
    Some(RepositoryHint { kind, remote_id: repo.to_string() })
}

fn refusal(code: &str, watching: bool) -> RelayWatchError {
    match code {
        "sync_messages_exceeded" => RelayWatchError::MessagesExceeded,
        "pool_exhausted" => RelayWatchError::PoolExhausted,
        "internal" => RelayWatchError::Internal,
        "unauthorized" => RelayWatchError::Unauthorized,
        "malformed_message" if !watching => RelayWatchError::WatchNotSupported,
        _ => RelayWatchError::Rejected,
    }
}

fn space_refusal(code: &str) -> Error {
    match RelaySpaceError::from_relay_code(code) {
        Ok(reason) => Error::RelaySpace { reason },
        Err(unknown) => unknown,
    }
}

fn watch_refusal(code: &str) -> Error {
    failure(refusal(code, false))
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

fn appended(answer: Wire) -> Option<i64> {
    match answer {
        Wire::Appended { seq } if seq > 0 => Some(seq),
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

fn answers_only(entries: &[IndexEntry], asked: &[BlobHash]) -> bool {
    let mut open: BTreeSet<&str> = asked.iter().map(BlobHash::as_str).collect();
    entries.iter().all(|entry| open.remove(entry.id.as_str()))
}

fn encode_blob(data: &[u8]) -> Result<String> {
    if data.len() > MAX_ENTRY_BYTES {
        return Err(Error::RelaySpace { reason: RelaySpaceError::TooLarge });
    }
    Ok(STANDARD.encode(data))
}

fn decode(text: &str) -> Result<Incoming> {
    Ok(match serde_json::from_str::<Wire>(text).map_err(|_| malformed())? {
        Wire::Log { space } => Incoming::Event(RelaySessionEvent::Log { space }),
        Wire::Hint { provider, repo } => repository_hint(&provider, repo)
            .map_or(Incoming::Ignored, |hint| {
                Incoming::Event(RelaySessionEvent::Watch(RelayWatchEvent::Hint(hint)))
            }),
        Wire::Spaces => Incoming::Event(RelaySessionEvent::Watch(RelayWatchEvent::Spaces)),
        Wire::Error { code }
            if matches!(
                RelaySpaceError::from_relay_code(&code),
                Ok(RelaySpaceError::Relay(RelayRefusal::Lagged | RelayRefusal::WatchLagged))
            ) =>
        {
            Incoming::Event(RelaySessionEvent::Watch(RelayWatchEvent::Lagged))
        }
        Wire::Error { code } => Incoming::Refused(code),
        Wire::Presence { space, device, data } => match relayed_presence(&space, &device, data) {
            Some(frame) => Incoming::Presence(frame),
            None => {
                tracing::debug!("{UNUSABLE_PRESENCE}");
                Incoming::Ignored
            }
        },
        Wire::Other => Incoming::Ignored,
        answer => Incoming::Answer(answer),
    })
}
