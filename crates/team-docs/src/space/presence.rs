use sha2::{Digest, Sha256};
use shared_errors::Result;

use super::envelope::{Draft, ENVELOPE_BYTES, EntryKind, Envelope, PRESENCE_DOMAIN, SPACE_OFFSET};
use super::keys::SpaceKeys;
use super::record::{KeyUse, RecordId};
use super::secret::SpaceIdentity;
use super::wire::{Reader, malformed, unsupported};
use super::{SPACE_ID_BYTES, SpaceId};
use crate::identity::DeviceId;

const ANCHOR_DOMAIN: &[u8] = b"gitvane.presence-anchor.v1\0";
const ANCHOR_BYTES: usize = 16;
const NO_ANCHOR: [u8; ANCHOR_BYTES] = [0; ANCHOR_BYTES];
const STATE_VERSION: u8 = 1;
const STATE_BYTES: usize = 80;
const POINTS: u8 = 1;
const SELECTS: u8 = 2;
const TYPES: u8 = 4;
const KNOWN_FLAGS: u8 = POINTS | SELECTS | TYPES;

pub const PRESENCE_FRAME_BYTES: usize = ENVELOPE_BYTES + STATE_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Anchor([u8; ANCHOR_BYTES]);

impl Anchor {
    pub fn of(text: &str) -> Result<Self> {
        let digest: [u8; 32] =
            Sha256::new().chain_update(ANCHOR_DOMAIN).chain_update(text).finalize().into();
        digest.first_chunk::<ANCHOR_BYTES>().copied().map(Self).ok_or_else(malformed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnchoredPoint {
    pub anchor: Anchor,
    pub across: i32,
    pub down: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LivePresence {
    pub cursor: Option<AnchoredPoint>,
    pub selection: Option<Anchor>,
    pub typing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayedPresence {
    pub space: SpaceId,
    pub device: String,
    pub data: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresenceFrame {
    pub author: DeviceId,
    pub counter: u64,
    pub document: Anchor,
    pub state: LivePresence,
}

impl PresenceFrame {
    pub fn space(bytes: &[u8]) -> Result<SpaceId> {
        if bytes.len() != PRESENCE_FRAME_BYTES {
            return Err(malformed());
        }
        let mut reader = Reader::new(bytes);
        reader.take(SPACE_OFFSET)?;
        reader.array::<SPACE_ID_BYTES>().map(SpaceId::from_bytes)
    }

    pub fn seal(
        keys: &SpaceKeys,
        identity: &SpaceIdentity,
        counter: u64,
        document: Anchor,
        state: &LivePresence,
    ) -> Result<Vec<u8>> {
        keys.role_at(keys.head(), identity.device_id())?;
        let flag = |set: bool, flag: u8| if set { flag } else { 0 };
        let flags = flag(state.cursor.is_some(), POINTS)
            | flag(state.selection.is_some(), SELECTS)
            | flag(state.typing, TYPES);
        let (anchor, across, down) = state
            .cursor
            .map_or((NO_ANCHOR, 0, 0), |point| (point.anchor.0, point.across, point.down));
        let mut plaintext = Vec::with_capacity(STATE_BYTES);
        plaintext.push(STATE_VERSION);
        plaintext.extend_from_slice(&counter.to_be_bytes());
        plaintext.extend_from_slice(&document.0);
        plaintext.push(flags);
        plaintext.extend_from_slice(&anchor);
        plaintext.extend_from_slice(&across.to_be_bytes());
        plaintext.extend_from_slice(&down.to_be_bytes());
        plaintext
            .extend_from_slice(&state.selection.map_or(NO_ANCHOR, |Anchor(selection)| selection));
        plaintext.resize(STATE_BYTES, 0);
        Draft {
            domain: PRESENCE_DOMAIN,
            kind: EntryKind::Update,
            space: keys.space(),
            link: *keys.head().as_bytes(),
            clear: &[],
            plaintext: &plaintext,
        }
        .seal(identity.signing(), &keys.key_at(keys.head(), KeyUse::Presence)?)
    }

    pub fn open(bytes: &[u8], keys: &SpaceKeys) -> Result<Self> {
        if bytes.len() != PRESENCE_FRAME_BYTES {
            return Err(malformed());
        }
        let envelope = Envelope::parse(bytes, keys.space(), PRESENCE_DOMAIN)?;
        if envelope.kind != EntryKind::Update {
            return Err(malformed());
        }
        let record = RecordId::from_bytes(envelope.link);
        keys.role_at(record, envelope.author)?;
        let plaintext = envelope.open(&keys.key_at(record, KeyUse::Presence)?)?;
        let mut reader = Reader::new(&plaintext);
        if reader.byte()? != STATE_VERSION {
            return Err(unsupported());
        }
        let counter = reader.u64()?;
        let document = Anchor(reader.array()?);
        let flags = reader.byte()?;
        if flags & !KNOWN_FLAGS != 0 {
            return Err(unsupported());
        }
        let point = AnchoredPoint {
            anchor: Anchor(reader.array()?),
            across: reader.array().map(i32::from_be_bytes)?,
            down: reader.array().map(i32::from_be_bytes)?,
        };
        let selection = Anchor(reader.array()?);
        if reader.rest().iter().any(|byte| *byte != 0) {
            return Err(malformed());
        }
        Ok(Self {
            author: envelope.author,
            counter,
            document,
            state: LivePresence {
                cursor: (flags & POINTS != 0).then_some(point),
                selection: (flags & SELECTS != 0).then_some(selection),
                typing: flags & TYPES != 0,
            },
        })
    }
}
