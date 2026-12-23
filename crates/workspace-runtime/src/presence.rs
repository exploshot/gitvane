use git_engine::MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use team_docs::{DeviceId, MAX_PRESENCE_PAYLOAD_BYTES, PresenceExchange, PresenceStore};

use crate::space_presence::SpacePresence;

const MILLIS_PER_SECOND: u64 = 1000;
pub const PRESENCE_MAX_UPDATES_PER_SECOND: u64 = 20;
pub const PRESENCE_MIN_SEND_INTERVAL: Duration =
    Duration::from_millis(MILLIS_PER_SECOND / PRESENCE_MAX_UPDATES_PER_SECOND);
pub const PRESENCE_PEER_TIMEOUT_MS: i64 = 10_000;
pub const MAX_PRESENCE_TEXT_BYTES: usize = 256;
const PROGRAMME_DOCUMENT_PREFIX: &str = "multiplan-";
pub(crate) const PRESENCE_LOCK_POISONED: &str = "presence state lock poisoned";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "id", deny_unknown_fields)]
pub enum PresenceContext {
    Programme(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresenceState {
    pub display_name: String,
    pub context: PresenceContext,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PresenceMember {
    pub device: DeviceId,
    pub state: PresenceState,
}

impl PresenceState {
    fn validate(&self) -> Result<()> {
        let PresenceContext::Programme(context) = &self.context;
        if self.display_name.len() <= MAX_PRESENCE_TEXT_BYTES
            && context.len() <= MAX_PRESENCE_TEXT_BYTES
        {
            Ok(())
        } else {
            Err(malformed())
        }
    }
}

struct DocumentPresence {
    store: PresenceStore,
    last_published: Option<Instant>,
}

pub struct PresenceHub {
    own: DeviceId,
    documents: Mutex<BTreeMap<String, DocumentPresence>>,
}

fn malformed() -> Error {
    Error::TeamDocument { reason: TeamDocumentRejection::MalformedPeerRequest }
}

fn new_store() -> PresenceStore {
    PresenceStore::new(PRESENCE_PEER_TIMEOUT_MS)
}

fn decode_state(text: &str) -> Result<PresenceState> {
    let state: PresenceState = serde_json::from_str(text).map_err(|_| malformed())?;
    state.validate()?;
    Ok(state)
}

impl PresenceHub {
    pub fn new(own: DeviceId) -> Self {
        Self { own, documents: Mutex::new(BTreeMap::new()) }
    }

    fn documents(&self) -> Result<std::sync::MutexGuard<'_, BTreeMap<String, DocumentPresence>>> {
        self.documents
            .lock()
            .map_err(|_| Error::Validation { reason: PRESENCE_LOCK_POISONED.to_owned() })
    }

    pub fn own(&self) -> DeviceId {
        self.own
    }

    pub fn set_local(&self, document: &str, state: PresenceState) -> Result<()> {
        state.validate()?;
        let encoded = serde_json::to_string(&state).map_err(|_| malformed())?;
        let mut documents = self.documents()?;
        let entry = documents
            .entry(document.to_owned())
            .or_insert_with(|| DocumentPresence { store: new_store(), last_published: None });
        let now = Instant::now();
        if entry
            .last_published
            .is_none_or(|sent| now.duration_since(sent) >= PRESENCE_MIN_SEND_INTERVAL)
        {
            entry.store.set(&self.own.to_hex(), &encoded);
            entry.last_published = Some(now);
        }
        Ok(())
    }

    pub fn leave(&self, document: &str) -> Result<()> {
        self.documents()?.remove(document);
        Ok(())
    }

    fn encode_own(&self, entry: &DocumentPresence) -> Result<Vec<u8>> {
        entry.store.remove_outdated();
        let payload = entry.store.encode(&self.own.to_hex());
        if payload.len() > MAX_PRESENCE_PAYLOAD_BYTES {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge });
        }
        Ok(payload)
    }

    pub fn outgoing(&self, document: &str) -> Result<Option<Vec<u8>>> {
        let documents = self.documents()?;
        documents.get(document).map(|entry| self.encode_own(entry)).transpose()
    }

    pub fn reply(&self, document: &str) -> Result<Vec<u8>> {
        let documents = self.documents()?;
        documents
            .get(document)
            .map_or_else(|| Ok(new_store().encode_all()), |entry| self.encode_own(entry))
    }

    pub fn receive(
        &self,
        trusted: &[String],
        document: &str,
        from: &DeviceId,
        payload: &[u8],
    ) -> Result<()> {
        let sender = from.to_hex();
        if !trusted.contains(&sender) {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer });
        }
        if payload.len() > MAX_PRESENCE_PAYLOAD_BYTES {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge });
        }
        let scratch = new_store();
        scratch.apply(payload).map_err(|_| malformed())?;
        if scratch.encode_all() != scratch.encode(&sender) {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer });
        }
        let mut documents = self.documents()?;
        let Some(entry) = documents.get_mut(document) else {
            return Ok(());
        };
        entry.store.remove_outdated();
        for (key, value) in scratch.states()? {
            if key != sender {
                return Err(Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer });
            }
            decode_state(&value)?;
            entry.store.set(&sender, &value);
        }
        Ok(())
    }

    pub fn members(&self, document: &str) -> Result<Vec<PresenceMember>> {
        let documents = self.documents()?;
        let Some(entry) = documents.get(document) else {
            return Ok(Vec::new());
        };
        entry.store.remove_outdated();
        let own = self.own.to_hex();
        let mut members = Vec::new();
        for (key, value) in entry.store.states()? {
            if key == own {
                continue;
            }
            members.push(PresenceMember {
                device: DeviceId::from_hex(&key)?,
                state: decode_state(&value)?,
            });
        }
        members.sort_by_key(|member| member.device.to_hex());
        Ok(members)
    }
}

type TrustedDevices = Box<dyn Fn() -> Result<Vec<String>> + Send + Sync>;

pub struct PresenceHost {
    hub: PresenceHub,
    trusted: TrustedDevices,
    room: Option<Arc<SpacePresence>>,
}

impl PresenceHost {
    pub fn new(
        own: DeviceId,
        trusted: impl Fn() -> Result<Vec<String>> + Send + Sync + 'static,
    ) -> Self {
        Self { hub: PresenceHub::new(own), trusted: Box::new(trusted), room: None }
    }

    pub fn with_room(self, room: Option<Arc<SpacePresence>>) -> Self {
        Self { room, ..self }
    }

    pub fn hub(&self) -> &PresenceHub {
        &self.hub
    }
}

impl PresenceExchange for PresenceHost {
    fn trusted_devices(&self) -> Result<Vec<String>> {
        (self.trusted)()
    }

    fn outgoing(&self, document: &str) -> Result<Option<Vec<u8>>> {
        self.hub.outgoing(document)
    }

    fn reply(&self, document: &str) -> Result<Vec<u8>> {
        self.hub.reply(document)
    }

    fn receive(&self, document: &str, from: &DeviceId, payload: &[u8]) -> Result<()> {
        self.hub.receive(&(self.trusted)()?, document, from, payload)
    }

    fn admits(&self, device: &DeviceId) -> Result<bool> {
        let devices = self.room.as_ref().map(|room| room.devices()).transpose()?;
        Ok(devices.is_some_and(|devices| devices.contains(device)))
    }

    fn hear(&self, from: &DeviceId, frame: &[u8]) -> Result<()> {
        self.room.as_ref().map_or(Ok(()), |room| room.hear(from, frame))
    }

    fn gone(&self, device: &DeviceId) -> Result<()> {
        self.room.as_ref().map_or(Ok(()), |room| room.forget(device))
    }
}

pub fn programme_document(programme: &str) -> String {
    let digest = Sha256::digest(programme.as_bytes());
    let mut name = format!("{PROGRAMME_DOCUMENT_PREFIX}{digest:x}");
    name.truncate(MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH);
    name
}
