use loro::{EncodedBlobMode, LoroDoc};
use sha2::{Digest, Sha256};
use shared_errors::{Error, RelaySpaceError, Result, TeamDocumentRejection};
use shared_types::OperationSpan;

use super::envelope::{Draft, ENTRY_DOMAIN, EntryKind, Envelope};
use super::keys::SpaceKeys;
use super::record::{KeyUse, RecordId};
use super::secret::SpaceIdentity;
use super::wire::{Reader, malformed, push_text, refuse, unsupported};
use super::{MAX_PAYLOAD_BYTES, SpaceId};
use crate::identity::DeviceId;
use crate::{NAME_SEPARATOR, TeamDocumentKind};

const DOCUMENT_NAME_BYTES: usize = 64;
const MAX_SCOPE_BYTES: usize = 256;
const PROGRAMME_SEPARATOR: char = ':';
const GENERATION_SEPARATOR: char = '#';
const REVIEW_GENERATION: &str = "generation";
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
            _ => Err(unsupported()),
        }
    }
}

fn kind_tag(kind: TeamDocumentKind) -> Result<u8> {
    match kind {
        TeamDocumentKind::Threads => Ok(1),
        TeamDocumentKind::ReviewState => Ok(2),
        TeamDocumentKind::Multiplan => Ok(3),
        TeamDocumentKind::PullRequestThreads => Ok(4),
        TeamDocumentKind::WeeklyTotals => Ok(5),
        TeamDocumentKind::ReadMarks | TeamDocumentKind::CodeNotes => {
            Err(refuse(RelaySpaceError::PersonalDocument))
        }
    }
}

fn kind_of(tag: u8) -> Result<TeamDocumentKind> {
    TeamDocumentKind::ALL
        .into_iter()
        .find(|kind| kind_tag(*kind).is_ok_and(|known| known == tag))
        .ok_or_else(unsupported)
}

fn generation_scope(place: &str, generation: u32, id: &str) -> String {
    format!("{place}{GENERATION_SEPARATOR}{generation}{PROGRAMME_SEPARATOR}{id}")
}

fn split_generation(scope: &str) -> Option<(&str, u32, &str)> {
    let (place, id) = scope.split_once(PROGRAMME_SEPARATOR)?;
    let Some((named, text)) = place.split_once(GENERATION_SEPARATOR) else {
        return Some((place, 0, id));
    };
    let later = |generation: &u32| *generation > 0 && generation.to_string() == text;
    Some((named, text.parse::<u32>().ok().filter(later)?, id))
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

    pub fn programme(space: SpaceId, root: &str, id: &str) -> Result<Self> {
        let scope = format!("{}{PROGRAMME_SEPARATOR}{id}", space.to_hex());
        Self::new(root, TeamDocumentKind::Multiplan, &scope)
    }

    pub fn weekly_totals(space: SpaceId, root: &str) -> Result<Self> {
        Self::new(root, TeamDocumentKind::WeeklyTotals, &space.to_hex())
    }

    pub fn next_generation(&self, space: SpaceId) -> Option<Self> {
        let (id, generation) = self.programme_in(space)?;
        let next = generation.checked_add(1)?;
        Self::new(&self.root, self.kind, &generation_scope(&space.to_hex(), next, id)).ok()
    }

    pub fn programme_in(&self, space: SpaceId) -> Option<(&str, u32)> {
        let (named, generation, id) = split_generation(&self.scope)?;
        let here = self.kind == TeamDocumentKind::Multiplan && named == space.to_hex();
        (here && !id.is_empty()).then_some((id, generation))
    }

    pub fn review_generation(
        root: &str,
        base: &str,
        generation: u32,
        space: Option<SpaceId>,
    ) -> Result<Self> {
        let kind = TeamDocumentKind::for_document(base)
            .filter(|kind| kind.rotates_as_review() && generation > 0)
            .ok_or_else(malformed)?;
        let place = space.map_or_else(|| REVIEW_GENERATION.to_owned(), |space| space.to_hex());
        Self::new(root, kind, &generation_scope(&place, generation, base))
    }

    pub fn review_generation_of(&self) -> Option<(&str, &str)> {
        let (place, generation, base) = split_generation(&self.scope)?;
        let same_kind = TeamDocumentKind::for_document(base) == Some(self.kind);
        let later = generation > 0 && same_kind && self.kind.rotates_as_review();
        later.then_some((place, base))
    }

    pub fn belongs_to(&self, space: SpaceId) -> bool {
        match self.review_generation_of() {
            Some((place, _)) => place == space.to_hex(),
            None => match self.kind {
                TeamDocumentKind::Multiplan => self.programme_in(space).is_some(),
                TeamDocumentKind::WeeklyTotals => self.scope == space.to_hex(),
                _ => true,
            },
        }
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn kind(&self) -> TeamDocumentKind {
        self.kind
    }

    pub fn scope(&self) -> &str {
        &self.scope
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOrigin {
    Space { space: SpaceId, identity: DocumentIdentity },
    Repository(String),
}

pub struct VerifiedUpdate {
    origin: UpdateOrigin,
    document: String,
    signer: DeviceId,
    form: UpdateForm,
    payload: Vec<u8>,
}

impl VerifiedUpdate {
    pub(crate) fn from_repository(
        scope: &str,
        document: String,
        signer: DeviceId,
        payload: Vec<u8>,
    ) -> Self {
        let origin = UpdateOrigin::Repository(scope.to_owned());
        Self { origin, document, signer, form: UpdateForm::FullExport, payload }
    }

    pub fn origin(&self) -> &UpdateOrigin {
        &self.origin
    }

    pub fn document(&self) -> &str {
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

    pub fn spans(&self) -> Result<Vec<OperationSpan>> {
        let meta =
            LoroDoc::decode_import_blob_meta(&self.payload, true).map_err(|_| malformed())?;
        let mut spans: Vec<OperationSpan> = meta
            .partial_end_vv
            .iter()
            .map(|(peer, end)| OperationSpan {
                peer: *peer,
                start: meta.partial_start_vv.get(peer).map_or(0, |start| *start),
                end: *end,
            })
            .collect();
        spans.sort_by_key(|span| span.peer);
        Ok(spans)
    }

    pub fn attribute(&self, error: Error) -> Error {
        match (&self.origin, error) {
            (
                UpdateOrigin::Space { .. },
                Error::TeamDocument { reason: TeamDocumentRejection::ReusedOperationId },
            ) => refuse(RelaySpaceError::ReusedOperation { author: *self.signer.as_bytes() }),
            (_, other) => other,
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryHeader {
    Update { author: DeviceId },
    Record { author: DeviceId },
}

pub struct SpaceEntry;

impl SpaceEntry {
    pub fn header(bytes: &[u8], space: SpaceId) -> Result<EntryHeader> {
        let envelope = Envelope::parse(bytes, space, ENTRY_DOMAIN)?;
        Ok(match envelope.kind {
            EntryKind::Update => EntryHeader::Update { author: envelope.author },
            EntryKind::Epoch => EntryHeader::Record { author: envelope.author },
        })
    }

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
        push_text(&mut plaintext, &document.root)?;
        plaintext.push(kind_tag(document.kind)?);
        push_text(&mut plaintext, &document.scope)?;
        plaintext.push(form.tag());
        let length = u32::try_from(payload.len()).map_err(|_| refuse(RelaySpaceError::TooLarge))?;
        plaintext.extend_from_slice(&length.to_be_bytes());
        plaintext.extend_from_slice(payload);
        Draft {
            domain: ENTRY_DOMAIN,
            kind: EntryKind::Update,
            space: keys.space(),
            link: *keys.head().as_bytes(),
            clear: &[],
            plaintext: &plaintext,
        }
        .seal(identity.signing(), &keys.key_at(keys.head(), KeyUse::Update)?)
    }

    pub fn open(bytes: &[u8], keys: &SpaceKeys) -> Result<VerifiedUpdate> {
        let envelope = Envelope::parse(bytes, keys.space(), ENTRY_DOMAIN)?;
        if envelope.kind != EntryKind::Update {
            return Err(malformed());
        }
        let record = RecordId::from_bytes(envelope.link);
        let role = keys.role_at(record, envelope.author)?;
        let plaintext = envelope.open(&keys.key_at(record, KeyUse::Update)?)?;
        let mut reader = Reader::new(&plaintext);
        let root = reader.text(SHA256_HEX_BYTES)?;
        let kind = kind_of(reader.byte()?)?;
        let scope = reader.text(MAX_SCOPE_BYTES)?;
        let identity = DocumentIdentity::new(root, kind, scope)?;
        if !identity.belongs_to(keys.space()) {
            return Err(refuse(RelaySpaceError::WrongSpace));
        }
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
            document: identity.name(),
            origin: UpdateOrigin::Space { space: keys.space(), identity },
            signer: envelope.author,
            form,
            payload: payload.to_vec(),
        })
    }
}
