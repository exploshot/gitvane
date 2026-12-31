mod code;
mod code_index;
mod entry;
mod envelope;
mod keys;
mod presence;
mod record;
mod secret;
mod wire;

use serde::{Serialize, Serializer};
use shared_errors::Result;

use crate::identity::{encode_hex, from_hex};
use wire::malformed;

pub use code::{AdmissionCode, DeviceCode};
pub use code_index::{CodeIndexPart, SharedCodeBlob, SharedCodeChunk};
pub use entry::{
    DocumentIdentity, EntryHeader, SpaceEntry, UpdateForm, UpdateOrigin, VerifiedUpdate,
};
pub use keys::{Acceptance, RecordChange, Seat, SpaceChange, SpaceKeys};
pub use presence::{
    Anchor, AnchoredPoint, LivePresence, PRESENCE_FRAME_BYTES, PresenceFrame, RelayedPresence,
};
pub use record::{MAX_SPACE_DEVICES, MemberId, RecordId};
pub use secret::{RecoveryKey, SpaceIdentity};
pub use wire::refuse;

pub const MAX_ENTRY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PAYLOAD_BYTES: usize = MAX_ENTRY_BYTES - 1024;
pub(crate) const SPACE_ID_BYTES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpaceId([u8; SPACE_ID_BYTES]);

impl SpaceId {
    pub fn from_bytes(bytes: [u8; SPACE_ID_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; SPACE_ID_BYTES] {
        &self.0
    }

    pub fn from_hex(text: &str) -> Result<Self> {
        from_hex(text)
            .filter(|bytes| bytes.len() == SPACE_ID_BYTES)
            .and_then(|bytes| bytes.first_chunk::<SPACE_ID_BYTES>().copied())
            .map(Self)
            .ok_or_else(malformed)
    }

    pub fn to_hex(&self) -> String {
        encode_hex(&self.0)
    }
}

impl Serialize for SpaceId {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}
