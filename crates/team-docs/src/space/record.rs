use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::X25519HkdfSha256;
use hpke::{Deserializable, Kem, OpModeR, OpModeS, Serializable};
use sha2::{Digest, Sha256};
use shared_errors::{RelaySpaceError, Result};
use shared_types::SpaceRole;
use zeroize::Zeroizing;

use super::SpaceId;
use super::secret::{Secret, SpaceIdentity, crypto_failed, expand, rng};
use super::wire::{Reader, malformed, refuse};
use crate::identity::{DeviceId, KEY_BYTES};

pub const MAX_SPACE_DEVICES: usize = 128;
pub(crate) const MEMBER_ID_BYTES: usize = 16;
pub(crate) const RECORD_HEAD_BYTES: usize = 8 + 1 + KEY_BYTES + 2;
const WRAPPED_BYTES: usize = KEY_BYTES + 16;
pub(crate) const SLOT_BYTES: usize =
    KEY_BYTES + MEMBER_ID_BYTES + KEY_BYTES + 1 + KEY_BYTES + WRAPPED_BYTES;
const SUITE: u8 = 1;
const WRAP_DOMAIN: &[u8] = b"gitvane.space-epoch.v1\0";
const KEY_DOMAIN: &[u8] = b"gitvane.space-key.v1\0";

pub type MemberId = [u8; MEMBER_ID_BYTES];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RecordId([u8; KEY_BYTES]);

impl RecordId {
    pub fn of(record: &[u8]) -> Self {
        Self(Sha256::digest(record).into())
    }

    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }
}

#[derive(Clone, Copy)]
pub(crate) enum KeyUse {
    Update,
    Record,
    Commit,
}

impl KeyUse {
    fn label(self) -> &'static [u8] {
        match self {
            Self::Update => b"update\0",
            Self::Record => b"record\0",
            Self::Commit => b"commit\0",
        }
    }
}

pub(crate) fn derived(key: &Secret, usage: KeyUse, space: SpaceId, epoch: u64) -> Result<Secret> {
    expand(key.as_slice(), &[KEY_DOMAIN, usage.label(), space.as_bytes(), &epoch.to_be_bytes()])
}

pub(crate) struct Place {
    pub(crate) space: SpaceId,
    pub(crate) epoch: u64,
    pub(crate) previous: [u8; KEY_BYTES],
}

impl Place {
    fn wrap_info(&self, recipient: DeviceId) -> Vec<u8> {
        [
            WRAP_DOMAIN,
            self.space.as_bytes(),
            &self.epoch.to_be_bytes(),
            &self.previous,
            recipient.as_bytes(),
        ]
        .concat()
    }
}

fn role_tag(role: SpaceRole) -> u8 {
    match role {
        SpaceRole::Writer => 0,
        SpaceRole::Admin => 1,
        SpaceRole::Recovery => 2,
    }
}

fn role_of(tag: u8) -> Result<SpaceRole> {
    match tag {
        0 => Ok(SpaceRole::Writer),
        1 => Ok(SpaceRole::Admin),
        2 => Ok(SpaceRole::Recovery),
        _ => Err(malformed()),
    }
}

pub(crate) struct Slot {
    pub(crate) device: DeviceId,
    pub(crate) member: MemberId,
    pub(crate) kem: [u8; KEY_BYTES],
    pub(crate) role: SpaceRole,
    encapped: [u8; KEY_BYTES],
    wrapped: [u8; WRAPPED_BYTES],
}

impl Slot {
    pub(crate) fn wrap(
        place: &Place,
        key: &Secret,
        device: DeviceId,
        member: MemberId,
        kem: [u8; KEY_BYTES],
        role: SpaceRole,
    ) -> Result<Self> {
        let recipient =
            <X25519HkdfSha256 as Kem>::PublicKey::from_bytes(&kem).map_err(|_| malformed())?;
        let (encapped, wrapped) =
            hpke::single_shot_seal_with_rng::<ChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
                &OpModeS::Base,
                &recipient,
                &place.wrap_info(device),
                key.as_slice(),
                &[],
                &mut rng()?,
            )
            .map_err(|_| crypto_failed())?;
        Ok(Self {
            device,
            member,
            kem,
            role,
            encapped: *encapped.to_bytes().first_chunk().ok_or_else(crypto_failed)?,
            wrapped: *wrapped.first_chunk().ok_or_else(crypto_failed)?,
        })
    }

    pub(crate) fn unwrap_key(&self, place: &Place, identity: &SpaceIdentity) -> Result<Secret> {
        let unauthentic = || refuse(RelaySpaceError::Unauthentic);
        let encapped = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(&self.encapped)
            .map_err(|_| unauthentic())?;
        let opened = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
            &OpModeR::Base,
            identity.kem_private(),
            &encapped,
            &place.wrap_info(self.device),
            &self.wrapped,
            &[],
        )
        .map(Zeroizing::new)
        .map_err(|_| unauthentic())?;
        opened.first_chunk().map(|key| Zeroizing::new(*key)).ok_or_else(unauthentic)
    }

    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.device.as_bytes());
        out.extend_from_slice(&self.member);
        out.extend_from_slice(&self.kem);
        out.push(role_tag(self.role));
        out.extend_from_slice(&self.encapped);
        out.extend_from_slice(&self.wrapped);
    }

    fn decode(reader: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            device: DeviceId::from_bytes(reader.array()?),
            member: reader.array()?,
            kem: reader.array()?,
            role: role_of(reader.byte()?)?,
            encapped: reader.array()?,
            wrapped: reader.array()?,
        })
    }
}

pub(crate) struct RecordClear {
    pub(crate) epoch: u64,
    pub(crate) commitment: [u8; KEY_BYTES],
    pub(crate) slots: Vec<Slot>,
}

pub(crate) fn slot_count(clear: &[u8]) -> Result<usize> {
    let mut reader = Reader::new(clear);
    reader.take(RECORD_HEAD_BYTES - 2)?;
    let count = usize::from(reader.u16()?);
    if count == 0 || count > MAX_SPACE_DEVICES {
        return Err(refuse(RelaySpaceError::DeviceLimit));
    }
    Ok(count)
}

impl RecordClear {
    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        let count =
            u16::try_from(self.slots.len()).map_err(|_| refuse(RelaySpaceError::DeviceLimit))?;
        let mut out = self.epoch.to_be_bytes().to_vec();
        out.push(SUITE);
        out.extend_from_slice(&self.commitment);
        out.extend_from_slice(&count.to_be_bytes());
        for slot in &self.slots {
            slot.encode(&mut out);
        }
        Ok(out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self> {
        let count = slot_count(bytes)?;
        let mut reader = Reader::new(bytes);
        let epoch = reader.u64()?;
        if reader.byte()? != SUITE {
            return Err(refuse(RelaySpaceError::UnsupportedVersion));
        }
        let commitment = reader.array()?;
        reader.u16()?;
        let mut slots: Vec<Slot> = Vec::with_capacity(count);
        for _ in 0..count {
            let slot = Slot::decode(&mut reader)?;
            if slots.iter().any(|known| known.device == slot.device) {
                return Err(refuse(RelaySpaceError::DuplicateDevice));
            }
            slots.push(slot);
        }
        reader.finish()?;
        Ok(Self { epoch, commitment, slots })
    }
}
