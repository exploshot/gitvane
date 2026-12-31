use serde::{Deserialize, Serialize};
use shared_errors::{RelaySpaceError, Result};

use super::MAX_PAYLOAD_BYTES;
use super::envelope::{CODE_INDEX_DOMAIN, Draft, EntryKind, Envelope};
use super::keys::SpaceKeys;
use super::record::{KeyUse, RecordId};
use super::secret::{SpaceIdentity, expand};
use super::wire::{malformed, refuse, unsupported};

const PART_ID_DOMAIN: &[u8] = b"gitvane.code-index-part.v1\0";
const PART_FORMAT: u32 = 1;
const PART_ID_BYTES: usize = 32;
const MIN_PART_BYTES: usize = 4096;
const PADDING: u8 = b' ';
const MAX_PART_BLOBS: usize = 4096;
const MAX_TERM_BYTES: usize = 256;
const SHA1_HEX_BYTES: usize = 40;
const SHA256_HEX_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedCodeChunk {
    pub first_line: u32,
    pub last_line: u32,
    pub terms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedCodeBlob {
    pub oid: String,
    pub chunks: Vec<SharedCodeChunk>,
    pub postings: Vec<(String, Vec<(u32, u32)>)>,
}

impl SharedCodeBlob {
    fn require_valid(&self) -> Result<()> {
        require_oid(&self.oid)?;
        let lines = self
            .chunks
            .iter()
            .all(|chunk| chunk.first_line > 0 && chunk.first_line <= chunk.last_line);
        let postings = self.postings.iter().all(|(term, entries)| {
            !term.is_empty()
                && term.len() <= MAX_TERM_BYTES
                && !term.chars().any(char::is_control)
                && entries.iter().all(|(chunk, _)| {
                    usize::try_from(*chunk).is_ok_and(|chunk| chunk < self.chunks.len())
                })
        });
        if !lines || !postings {
            return Err(malformed());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    format: u32,
    blobs: Vec<SharedCodeBlob>,
}

fn require_oid(oid: &str) -> Result<()> {
    let valid = matches!(oid.len(), SHA1_HEX_BYTES | SHA256_HEX_BYTES)
        && oid.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if !valid {
        return Err(malformed());
    }
    Ok(())
}

fn require_blobs(blobs: &[SharedCodeBlob]) -> Result<()> {
    if blobs.len() > MAX_PART_BLOBS {
        return Err(refuse(RelaySpaceError::TooLarge));
    }
    blobs.iter().try_for_each(SharedCodeBlob::require_valid)
}

pub struct CodeIndexPart;

impl CodeIndexPart {
    pub fn id(keys: &SpaceKeys, oid: &str) -> Result<[u8; PART_ID_BYTES]> {
        require_oid(oid)?;
        let key = keys.key_at(keys.head(), KeyUse::CodeIndex)?;
        let id =
            expand(key.as_slice(), &[PART_ID_DOMAIN, &PART_FORMAT.to_be_bytes(), oid.as_bytes()])?;
        Ok(*id)
    }

    pub fn seal(
        keys: &SpaceKeys,
        identity: &SpaceIdentity,
        blobs: Vec<SharedCodeBlob>,
    ) -> Result<Vec<u8>> {
        require_blobs(&blobs)?;
        keys.role_at(keys.head(), identity.device_id())?;
        let mut plaintext =
            serde_json::to_vec(&Part { format: PART_FORMAT, blobs }).map_err(|_| malformed())?;
        if plaintext.len() > MAX_PAYLOAD_BYTES {
            return Err(refuse(RelaySpaceError::TooLarge));
        }
        let padded = plaintext.len().next_power_of_two().clamp(MIN_PART_BYTES, MAX_PAYLOAD_BYTES);
        plaintext.resize(padded, PADDING);
        Draft {
            domain: CODE_INDEX_DOMAIN,
            kind: EntryKind::Update,
            space: keys.space(),
            link: *keys.head().as_bytes(),
            clear: &[],
            plaintext: &plaintext,
        }
        .seal(identity.signing(), &keys.key_at(keys.head(), KeyUse::CodeIndex)?)
    }

    pub fn open(bytes: &[u8], keys: &SpaceKeys) -> Result<Vec<SharedCodeBlob>> {
        let envelope = Envelope::parse(bytes, keys.space(), CODE_INDEX_DOMAIN)?;
        if envelope.kind != EntryKind::Update {
            return Err(malformed());
        }
        let record = RecordId::from_bytes(envelope.link);
        keys.role_at(record, envelope.author)?;
        let plaintext = envelope.open(&keys.key_at(record, KeyUse::CodeIndex)?)?;
        let part: Part = serde_json::from_slice(&plaintext).map_err(|_| malformed())?;
        if part.format != PART_FORMAT {
            return Err(unsupported());
        }
        require_blobs(&part.blobs)?;
        Ok(part.blobs)
    }
}
