use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use shared_errors::{Result, TeamDocumentRejection};
use shared_types::LocalReviewAnchorOutcome;
use shared_types::text_safety::{is_bidi_control, is_invisible_format};

use crate::authored::{
    Change, Record, Stated, authored, parse, require, require_bounded, verify_records,
};
use crate::document::{ContainerShape, Records, Schema, TeamDocument, TeamDocumentKind};
use crate::identity::MAX_AGENT_BYTES;
use crate::rejected;
use crate::{DeviceKey, ThreadAnchor};

pub const MAX_CODE_NOTES: usize = 1024;
pub const MAX_CODE_NOTES_BYTES: usize = 1024 * 1024;
const MAX_MERGED_CODE_NOTE_VERSIONS: usize = 4096;
const MAX_MERGED_CODE_NOTE_REMOVALS: usize = 4096;
const MAX_MERGED_CODE_NOTES_BYTES: usize = 3 * 1024 * 1024;
const MAX_DOCUMENT_CODE_NOTES_BYTES: usize = 6 * 1024 * 1024;
const MAX_LOCAL_CODE_NOTE_VERSIONS: usize = MAX_MERGED_CODE_NOTE_VERSIONS / 2;
const MAX_LOCAL_CODE_NOTES_STORED_BYTES: usize = MAX_MERGED_CODE_NOTES_BYTES / 2;
pub const MAX_CODE_NOTE_TEXT_BYTES: usize = 4096;
const MAX_CODE_NOTE_RECORD_BYTES: usize = 24 * 1024;
const MAX_CODE_NOTE_ID_BYTES: usize = 64;
const MAX_CODE_NOTE_PATH_BYTES: usize = 4096;
const MAX_CODE_NOTE_PATH_PART_BYTES: usize = 255;
const MAX_CODE_NOTE_LINE: u32 = 10_000_000;
const SHA1_HEX_BYTES: usize = 40;
const SHA256_HEX_BYTES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeNote {
    pub id: String,
    pub anchor: ThreadAnchor,
    pub text: String,
    pub agent: Option<String>,
    pub created_at: i64,
    pub edited_at: i64,
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthoredCodeNote {
    pub device_id: String,
    #[serde(flatten)]
    pub note: CodeNote,
}

fn is_repository_path(path: &str) -> bool {
    path.len() <= MAX_CODE_NOTE_PATH_BYTES
        && !path.contains('\\')
        && !path.chars().any(|symbol| is_refused_character(symbol) || is_invisible_format(symbol))
        && path.split('/').all(|part| {
            part.len() <= MAX_CODE_NOTE_PATH_PART_BYTES && !matches!(part, "" | "." | "..")
        })
}

fn is_refused_character(symbol: char) -> bool {
    symbol.is_control() || is_bidi_control(symbol) || matches!(symbol, '\u{2028}' | '\u{2029}')
}

fn is_object(oid: &str) -> bool {
    matches!(oid.len(), 0 | SHA1_HEX_BYTES | SHA256_HEX_BYTES)
        && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Record for CodeNote {
    const CONTAINER: &'static str = "notes";

    fn verify(&self) -> Result<()> {
        require_bounded(&self.id, MAX_CODE_NOTE_ID_BYTES)?;
        require(self.text.len() <= MAX_CODE_NOTE_TEXT_BYTES, TeamDocumentRejection::TooLarge)?;
        if let Some(agent) = &self.agent {
            require_bounded(agent, MAX_AGENT_BYTES)?;
            require(
                !agent.chars().any(is_refused_character),
                TeamDocumentRejection::MalformedRecord,
            )?;
        }
        let anchor = &self.anchor.anchor;
        let lines = (anchor.line_start, anchor.line_end);
        let ranged = lines.0 > 0 && lines.0 <= lines.1 && lines.1 <= MAX_CODE_NOTE_LINE;
        let printable =
            |symbol: char| matches!(symbol, '\n' | '\t') || !is_refused_character(symbol);
        require(
            is_repository_path(&anchor.file_path)
                && (lines == (0, 0) || ranged)
                && is_object(&anchor.base_oid)
                && is_object(&anchor.head_oid)
                && anchor.context_hash.is_empty()
                && anchor.target_hash.is_empty()
                && self.anchor.outcome == LocalReviewAnchorOutcome::Kept
                && self.removed == self.text.is_empty()
                && self.text.chars().all(printable)
                && self.created_at >= 0
                && self.edited_at >= self.created_at,
            TeamDocumentRejection::MalformedRecord,
        )
    }

    fn subject(&self) -> String {
        self.id.clone()
    }
}

pub struct CodeNotes;

impl Schema for CodeNotes {
    const KIND: TeamDocumentKind = TeamDocumentKind::CodeNotes;
    const CONTAINERS: &'static [ContainerShape] = &[authored(CodeNote::CONTAINER)];
    const KEEPS_WRITTEN: bool = true;

    fn verify_content(records: &Records) -> Result<()> {
        require_mergeable(records.keys(CodeNote::CONTAINER))?;
        Self::verify_stored_content(records)
    }

    fn verify_stored_content(records: &Records) -> Result<()> {
        verify_records::<CodeNote>(records)?;
        require_superseded(records.keys(CodeNote::CONTAINER), records.written())
    }
}

#[derive(Default)]
struct Stored {
    versions: usize,
    removals: usize,
    bytes: usize,
}

fn stored(keys: &[String]) -> Result<BTreeMap<String, Stored>> {
    let mut authors: BTreeMap<String, Stored> = BTreeMap::new();
    for key in keys {
        require(key.len() <= MAX_CODE_NOTE_RECORD_BYTES, TeamDocumentRejection::TooLarge)?;
        let stated = parse::<CodeNote>(key)?;
        let held = authors.entry(stated.author).or_default();
        held.bytes += key.len();
        if stated.record.removed {
            held.removals += 1;
        } else {
            held.versions += 1;
        }
    }
    Ok(authors)
}

fn require_mergeable(keys: &[String]) -> Result<()> {
    let authors = stored(keys)?;
    require(
        authors.values().all(|held| {
            held.versions <= MAX_MERGED_CODE_NOTE_VERSIONS
                && held.removals <= MAX_MERGED_CODE_NOTE_REMOVALS
                && held.bytes <= MAX_MERGED_CODE_NOTES_BYTES
        }) && authors.values().map(|held| held.bytes).sum::<usize>()
            <= MAX_DOCUMENT_CODE_NOTES_BYTES,
        TeamDocumentRejection::TooLarge,
    )
}

type Identity = (String, String);
type Rank = (bool, u64, Option<u64>);

fn identity(stated: &Stated<CodeNote>) -> Identity {
    (stated.author.clone(), stated.record.id.clone())
}

fn require_superseded(keys: &[String], written: &[String]) -> Result<()> {
    let mut newest: BTreeMap<Identity, (bool, u64)> = BTreeMap::new();
    for key in keys {
        let stated = parse::<CodeNote>(key)?;
        let rank = (stated.record.removed, stated.revision);
        let held = newest.entry(identity(&stated)).or_insert(rank);
        *held = rank.max(*held);
    }
    for key in written.iter().filter(|key| keys.binary_search(key).is_err()) {
        let deleted = parse::<CodeNote>(key)?;
        let successor = newest.get(&identity(&deleted)).is_some_and(|(removed, revision)| {
            *removed || (!deleted.record.removed && *revision > deleted.revision)
        });
        require(successor, TeamDocumentRejection::ForeignDeletion)?;
    }
    Ok(())
}

pub type CodeNotesDocument = TeamDocument<CodeNotes>;

struct Held {
    key: String,
    stated: Stated<CodeNote>,
}

impl CodeNotesDocument {
    fn held(&self) -> Result<Vec<Held>> {
        self.keys(CodeNote::CONTAINER)
            .into_iter()
            .map(|key| parse(&key).map(|stated| Held { key, stated }))
            .collect()
    }

    fn latest(&self) -> Result<Vec<Held>> {
        let mut latest: BTreeMap<Identity, (Rank, Held)> = BTreeMap::new();
        for held in self.held()? {
            let editor = self.last_editor(CodeNote::CONTAINER, &held.key);
            let rank = (held.stated.record.removed, held.stated.revision, editor);
            let id = identity(&held.stated);
            if latest.get(&id).is_none_or(|(known, _)| *known < rank) {
                latest.insert(id, (rank, held));
            }
        }
        Ok(latest.into_values().map(|(_, held)| held).collect())
    }

    pub fn state_note(&self, key: &DeviceKey, note: &CodeNote) -> Result<()> {
        note.verify()?;
        let author = key.device_id().to_hex();
        let text =
            serde_json::to_string(note).map_err(|_| rejected(TeamDocumentRejection::Encode))?;
        let mut superseded = Vec::new();
        for held in self.held()? {
            if held.stated.author != author || held.stated.record.id != note.id {
                continue;
            }
            if held.stated.record == *note {
                return Ok(());
            }
            require(
                note.removed || !held.stated.record.removed,
                TeamDocumentRejection::UnknownNote,
            )?;
            superseded.push(held.key);
        }
        let adds = superseded.is_empty();
        self.write(key, &[Change::replacing(CodeNote::CONTAINER, superseded, text)])?;
        if note.removed {
            return require_mergeable(&self.keys(CodeNote::CONTAINER));
        }
        self.require_local_room(&author, adds)
    }

    fn require_local_room(&self, author: &str, adds: bool) -> Result<()> {
        let authors = stored(&self.keys(CodeNote::CONTAINER))?;
        let live: Vec<usize> = self
            .latest()?
            .into_iter()
            .filter(|held| held.stated.author == author && !held.stated.record.removed)
            .map(|held| held.key.len())
            .collect();
        require(
            authors.get(author).is_none_or(|own| {
                own.versions <= MAX_LOCAL_CODE_NOTE_VERSIONS
                    && own.bytes <= MAX_LOCAL_CODE_NOTES_STORED_BYTES
            }) && authors.values().map(|held| held.bytes).sum::<usize>()
                <= MAX_DOCUMENT_CODE_NOTES_BYTES
                && (!adds || live.len() <= MAX_CODE_NOTES)
                && live.iter().sum::<usize>() <= MAX_CODE_NOTES_BYTES,
            TeamDocumentRejection::TooLarge,
        )
    }

    pub fn notes(&self) -> Result<Vec<AuthoredCodeNote>> {
        Ok(self
            .latest()?
            .into_iter()
            .map(|held| AuthoredCodeNote {
                device_id: held.stated.author,
                note: held.stated.record,
            })
            .collect())
    }
}
