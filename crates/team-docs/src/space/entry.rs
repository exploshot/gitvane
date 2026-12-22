use loro::{EncodedBlobMode, LoroDoc};
use sha2::{Digest, Sha256};
use shared_errors::{Error, RelaySpaceError, Result, TeamDocumentRejection};

use super::envelope::{Draft, EntryKind, Envelope};
use super::keys::SpaceKeys;
use super::record::RecordId;
use super::secret::SpaceIdentity;
use super::wire::{Reader, malformed, push_long, push_short, refuse};
use super::{MAX_PAYLOAD_BYTES, SpaceId};
use crate::identity::DeviceId;
use crate::{NAME_SEPARATOR, ReplicaDocument, TeamDocumentKind, open_document};

const DOCUMENT_NAME_BYTES: usize = 64;
const MAX_SCOPE_BYTES: usize = 256;
const SHA1_HEX_BYTES: usize = 40;
const SHA256_HEX_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateForm {
    Difference,
    FullExport,
}

impl UpdateForm {
    fn tag(self) -> u8 {
        match self {
            Self::Difference => 0,
            Self::FullExport => 1,
        }
    }

    fn from_tag(tag: u8) -> Result<Self> {
        match tag {
            0 => Ok(Self::Difference),
            1 => Ok(Self::FullExport),
            _ => Err(malformed()),
        }
    }
}

fn kind_tag(kind: TeamDocumentKind) -> Result<u8> {
    match kind {
        TeamDocumentKind::Threads => Ok(1),
        TeamDocumentKind::ReviewState => Ok(2),
        TeamDocumentKind::Multiplan => Ok(3),
        TeamDocumentKind::PullRequestThreads => Ok(4),
        TeamDocumentKind::ReadMarks => Err(refuse(RelaySpaceError::PersonalDocument)),
    }
}

fn kind_of(tag: u8) -> Result<TeamDocumentKind> {
    TeamDocumentKind::ALL
        .into_iter()
        .find(|kind| kind_tag(*kind).is_ok_and(|known| known == tag))
        .ok_or_else(malformed)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentIdentity {
    root: String,
    kind: TeamDocumentKind,
    scope: String,
}

impl DocumentIdentity {
    pub fn new(root: &str, kind: TeamDocumentKind, scope: &str) -> Result<Self> {
        kind_tag(kind)?;
        let oid = matches!(root.len(), SHA1_HEX_BYTES | SHA256_HEX_BYTES)
            && root.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if scope.len() > MAX_SCOPE_BYTES {
            return Err(refuse(RelaySpaceError::TooLarge));
        }
        if !oid || scope.is_empty() || scope.chars().any(char::is_control) {
            return Err(malformed());
        }
        Ok(Self { root: root.to_owned(), kind, scope: scope.to_owned() })
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn kind(&self) -> TeamDocumentKind {
        self.kind
    }

    pub fn name(&self) -> String {
        let digest = Sha256::new()
            .chain_update(&self.root)
            .chain_update([0])
            .chain_update(&self.scope)
            .finalize();
        let mut name = format!("{}{NAME_SEPARATOR}{digest:x}", self.kind.document_prefix());
        name.truncate(DOCUMENT_NAME_BYTES);
        name
    }
}

pub struct VerifiedUpdate {
    origin: SpaceId,
    document: DocumentIdentity,
    signer: DeviceId,
    form: UpdateForm,
    payload: Vec<u8>,
}

impl VerifiedUpdate {
    pub fn origin(&self) -> SpaceId {
        self.origin
    }

    pub fn document(&self) -> &DocumentIdentity {
        &self.document
    }

    pub fn signer(&self) -> DeviceId {
        self.signer
    }

    pub fn form(&self) -> UpdateForm {
        self.form
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn replay<'a>(
        &self,
        peer: u64,
        stored: impl IntoIterator<Item = &'a [u8]>,
    ) -> Result<Box<dyn ReplicaDocument>> {
        let document = open_document(&self.document.name(), peer)?;
        for update in stored {
            document.merge_stored(update)?;
        }
        document.merge(&self.payload).map_err(|error| match error {
            Error::TeamDocument { reason: TeamDocumentRejection::ReusedOperationId } => {
                refuse(RelaySpaceError::ReusedOperation { author: *self.signer.as_bytes() })
            }
            other => other,
        })?;
        Ok(document)
    }
}

fn require_update_export(payload: &[u8]) -> Result<()> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(refuse(RelaySpaceError::TooLarge));
    }
    let meta = LoroDoc::decode_import_blob_meta(payload, true).map_err(|_| malformed())?;
    if !matches!(meta.mode, EncodedBlobMode::Updates) {
        return Err(refuse(RelaySpaceError::SnapshotRefused));
    }
    Ok(())
}

pub struct SpaceEntry;

impl SpaceEntry {
    pub fn seal(
        keys: &SpaceKeys,
        identity: &SpaceIdentity,
        document: &DocumentIdentity,
        form: UpdateForm,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        require_update_export(payload)?;
        let role = keys.role_at(keys.head(), identity.device_id())?;
        if form == UpdateForm::FullExport && !role.is_admin() {
            return Err(refuse(RelaySpaceError::NotAdmin));
        }
        let mut plaintext = Vec::new();
        push_short(&mut plaintext, &document.root)?;
        plaintext.push(kind_tag(document.kind)?);
        push_long(&mut plaintext, &document.scope)?;
        plaintext.push(form.tag());
        let length = u32::try_from(payload.len()).map_err(|_| refuse(RelaySpaceError::TooLarge))?;
        plaintext.extend_from_slice(&length.to_be_bytes());
        plaintext.extend_from_slice(payload);
        Draft {
            kind: EntryKind::Update,
            space: keys.space(),
            link: *keys.head().as_bytes(),
            clear: &[],
            plaintext: &plaintext,
        }
        .seal(identity.signing(), &keys.update_key(keys.head())?)
    }

    pub fn open(bytes: &[u8], keys: &SpaceKeys) -> Result<VerifiedUpdate> {
        let envelope = Envelope::parse(bytes, keys.space())?;
        if envelope.kind != EntryKind::Update {
            return Err(malformed());
        }
        envelope.verify_signature()?;
        let record = RecordId::from_bytes(envelope.link);
        let role = keys.role_at(record, envelope.author)?;
        let plaintext = envelope.open(&keys.update_key(record)?)?;
        let mut reader = Reader::new(&plaintext);
        let length = usize::from(reader.byte()?);
        let root = reader.text(length, SHA256_HEX_BYTES)?;
        let kind = kind_of(reader.byte()?)?;
        let length = usize::from(reader.u16()?);
        let scope = reader.text(length, MAX_SCOPE_BYTES)?;
        let document = DocumentIdentity::new(root, kind, scope)?;
        let form = UpdateForm::from_tag(reader.byte()?)?;
        if form == UpdateForm::FullExport && !role.is_admin() {
            return Err(refuse(RelaySpaceError::NotAdmin));
        }
        let length =
            usize::try_from(reader.u32()?).map_err(|_| refuse(RelaySpaceError::TooLarge))?;
        let payload = reader.take(length)?;
        if reader.rest().iter().any(|byte| *byte != 0) {
            return Err(malformed());
        }
        require_update_export(payload)?;
        Ok(VerifiedUpdate {
            origin: keys.space(),
            document,
            signer: envelope.author,
            form,
            payload: payload.to_vec(),
        })
    }
}
