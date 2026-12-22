mod code;
mod entry;
mod envelope;
mod keys;
mod record;
mod secret;
mod wire;

pub use code::{AdmissionCode, DeviceCode};
pub use entry::{
    DocumentIdentity, EntryHeader, SpaceEntry, UpdateForm, UpdateOrigin, VerifiedUpdate,
};
pub use keys::{Acceptance, RecordChange, Seat, SpaceChange, SpaceKeys};
pub use record::{MAX_SPACE_DEVICES, MemberId, RecordId};
pub use secret::{RecoveryKey, SpaceIdentity};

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
}
