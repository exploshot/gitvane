use std::collections::BTreeMap;
use std::slice;

use serde::{Deserialize, Serialize};
use shared_errors::{Result, TeamDocumentRejection};
use shared_types::LocalReviewAnchorOutcome;

use crate::authored::{Record, authored, require, require_bounded, verify_records};
use crate::document::{ContainerShape, Records, Schema, TeamDocument, TeamDocumentKind};
use crate::identity::MAX_AGENT_BYTES;
use crate::{DeviceKey, ThreadAnchor};

pub const MAX_CODE_NOTES: usize = 1024;
pub const MAX_CODE_NOTES_BYTES: usize = 1024 * 1024;
pub const MAX_CODE_NOTE_TEXT_BYTES: usize = 4096;
const MAX_CODE_NOTE_RECORD_BYTES: usize = 24 * 1024;
const MAX_CODE_NOTE_ID_BYTES: usize = 64;
const MAX_CODE_NOTE_PATH_BYTES: usize = 4096;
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
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn is_commit(oid: &str) -> bool {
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
        }
        let anchor = &self.anchor.anchor;
        let lines = (anchor.line_start, anchor.line_end);
        let ranged = lines.0 > 0 && lines.0 <= lines.1 && lines.1 <= MAX_CODE_NOTE_LINE;
        let printable = |symbol: char| !symbol.is_control() || matches!(symbol, '\n' | '\r' | '\t');
        require(
            is_repository_path(&anchor.file_path)
                && (lines == (0, 0) || ranged)
                && is_commit(&anchor.base_oid)
                && is_commit(&anchor.head_oid)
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

    fn verify_content(records: &Records) -> Result<()> {
        require_capacity(records.keys(CodeNote::CONTAINER))?;
        verify_records::<CodeNote>(records)
    }

    fn verify_stored_content(records: &Records) -> Result<()> {
        verify_records::<CodeNote>(records)
    }
}

fn require_capacity(keys: &[String]) -> Result<()> {
    require(
        keys.len() <= MAX_CODE_NOTES
            && keys.iter().all(|key| key.len() <= MAX_CODE_NOTE_RECORD_BYTES)
            && keys.iter().map(String::len).sum::<usize>() <= MAX_CODE_NOTES_BYTES,
        TeamDocumentRejection::TooLarge,
    )
}

pub type CodeNotesDocument = TeamDocument<CodeNotes>;

impl CodeNotesDocument {
    pub fn state_note(&self, key: &DeviceKey, note: &CodeNote) -> Result<()> {
        let author = key.device_id().to_hex();
        let change = self.changes(&author, slice::from_ref(note), true)?;
        if change.is_empty() {
            return Ok(());
        }
        self.write(key, &[change])?;
        if note.removed {
            return Ok(());
        }
        require_capacity(&self.keys(CodeNote::CONTAINER))
    }

    pub fn notes(&self) -> Result<Vec<AuthoredCodeNote>> {
        let latest: BTreeMap<(String, String), CodeNote> = self
            .records::<CodeNote>()?
            .into_iter()
            .map(|stated| ((stated.author, stated.record.subject()), stated.record))
            .collect();
        Ok(latest
            .into_iter()
            .map(|((device_id, _), note)| AuthoredCodeNote { device_id, note })
            .collect())
    }
}
