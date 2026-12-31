use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use shared_errors::{RelaySpaceError, Result};
use zeroize::Zeroizing;

use super::record::{RECORD_HEAD_BYTES, SLOT_BYTES, slot_count};
use super::secret::{Secret, crypto_failed, random};
use super::wire::{Reader, malformed, refuse, unsupported};
use super::{MAX_ENTRY_BYTES, SPACE_ID_BYTES, SpaceId};
use crate::identity::{DeviceId, DeviceKey, KEY_BYTES, SIGNATURE_BYTES};

const MAGIC: &[u8; 4] = b"GVS1";
const FAMILY: &[u8] = b"GVS";
pub(crate) const ENTRY_DOMAIN: &[u8] = b"gitvane.space-entry.v1\0";
pub(crate) const PRESENCE_DOMAIN: &[u8] = b"gitvane.space-presence.v1\0";
pub(crate) const CODE_INDEX_DOMAIN: &[u8] = b"gitvane.space-code-index.v1\0";
pub(crate) const SPACE_OFFSET: usize = MAGIC.len() + 1;
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
const HEADER_BYTES: usize = SPACE_OFFSET + SPACE_ID_BYTES + KEY_BYTES * 2 + NONCE_BYTES;
pub(crate) const ENVELOPE_BYTES: usize = HEADER_BYTES + TAG_BYTES + SIGNATURE_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryKind {
    Update,
    Epoch,
}

impl EntryKind {
    fn tag(self) -> u8 {
        match self {
            Self::Update => 1,
            Self::Epoch => 2,
        }
    }

    fn from_tag(tag: u8) -> Result<Self> {
        match tag {
            1 => Ok(Self::Update),
            2 => Ok(Self::Epoch),
            _ => Err(unsupported()),
        }
    }
}

pub(crate) struct Draft<'a> {
    pub(crate) domain: &'static [u8],
    pub(crate) kind: EntryKind,
    pub(crate) space: SpaceId,
    pub(crate) link: [u8; KEY_BYTES],
    pub(crate) clear: &'a [u8],
    pub(crate) plaintext: &'a [u8],
}

impl Draft<'_> {
    pub(crate) fn seal(&self, signer: &DeviceKey, key: &Secret) -> Result<Vec<u8>> {
        let nonce = random::<NONCE_BYTES>()?;
        let mut out = MAGIC.to_vec();
        out.push(self.kind.tag());
        out.extend_from_slice(self.space.as_bytes());
        out.extend_from_slice(&self.link);
        out.extend_from_slice(signer.device_id().as_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(self.clear);
        let aad = prefixed(self.domain, &out);
        let sealed = XChaCha20Poly1305::new((&**key).into())
            .encrypt(&XNonce::from(nonce), Payload { msg: self.plaintext, aad: &aad })
            .map_err(|_| crypto_failed())?;
        out.extend_from_slice(&sealed);
        let signature = signer.sign(&prefixed(self.domain, &out));
        out.extend_from_slice(&signature);
        if out.len() > MAX_ENTRY_BYTES {
            return Err(refuse(RelaySpaceError::TooLarge));
        }
        Ok(out)
    }
}

fn prefixed(domain: &[u8], bytes: &[u8]) -> Vec<u8> {
    [domain, bytes].concat()
}

pub(crate) struct Envelope<'a> {
    pub(crate) kind: EntryKind,
    pub(crate) link: [u8; KEY_BYTES],
    pub(crate) author: DeviceId,
    pub(crate) clear: &'a [u8],
    domain: &'static [u8],
    nonce: [u8; NONCE_BYTES],
    associated: &'a [u8],
    sealed: &'a [u8],
}

impl<'a> Envelope<'a> {
    pub(crate) fn parse(bytes: &'a [u8], space: SpaceId, domain: &'static [u8]) -> Result<Self> {
        if bytes.len() > MAX_ENTRY_BYTES {
            return Err(refuse(RelaySpaceError::TooLarge));
        }
        let (signed, signature) =
            bytes.split_last_chunk::<SIGNATURE_BYTES>().ok_or_else(malformed)?;
        let mut reader = Reader::new(signed);
        let magic = reader.array::<4>()?;
        if !magic.starts_with(FAMILY) {
            return Err(malformed());
        }
        let tag = reader.byte()?;
        if reader.array::<SPACE_ID_BYTES>()? != *space.as_bytes() {
            return Err(refuse(RelaySpaceError::WrongSpace));
        }
        let link = reader.array()?;
        let author = DeviceId::from_bytes(reader.array()?);
        let nonce = reader.array()?;
        author
            .verify(&prefixed(domain, signed), signature)
            .map_err(|_| refuse(RelaySpaceError::Unauthentic))?;
        if magic != *MAGIC {
            return Err(unsupported());
        }
        let kind = EntryKind::from_tag(tag)?;
        let body = reader.rest();
        let clear_bytes = match kind {
            EntryKind::Update => 0,
            EntryKind::Epoch => RECORD_HEAD_BYTES + slot_count(body)? * SLOT_BYTES,
        };
        let (clear, sealed) = body.split_at_checked(clear_bytes).ok_or_else(malformed)?;
        if sealed.len() < TAG_BYTES {
            return Err(malformed());
        }
        let associated =
            signed.split_at_checked(HEADER_BYTES + clear_bytes).ok_or_else(malformed)?.0;
        Ok(Self { kind, link, author, clear, domain, nonce, associated, sealed })
    }

    pub(crate) fn open(&self, key: &Secret) -> Result<Zeroizing<Vec<u8>>> {
        let aad = prefixed(self.domain, self.associated);
        XChaCha20Poly1305::new((&**key).into())
            .decrypt(&XNonce::from(self.nonce), Payload { msg: self.sealed, aad: &aad })
            .map(Zeroizing::new)
            .map_err(|_| refuse(RelaySpaceError::Unauthentic))
    }
}
