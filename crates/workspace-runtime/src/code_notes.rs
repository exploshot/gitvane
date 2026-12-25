use serde::Serialize;
use shared_errors::{Result, TeamDocumentRejection};
use shared_types::agent_tooling::RetrievalTrust;
use shared_types::{DiffSide, ReviewAnchor};
use store::{
    ForeignOwner, SqlStore, fresh_team_document_peer, list_team_changes, merge_team_snapshot,
};
use team_docs::{CodeNote, CodeNotesDocument, KeyVault, TeamDocumentKind, ThreadAnchor, rejected};

pub use team_docs::AuthoredCodeNote;

use crate::branch_review::scoped_document_name;
use crate::local_review_quality::timestamp;
use crate::random_hex::random_hex;
use crate::team_identity::{local_device_key, trust_scope_at};

const HEAD: &str = "HEAD";
const DOCUMENT_SCOPE: &str = "repository";
const PATH_SEPARATOR: char = '/';
const NOTE_ID_BYTES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeNoteListing {
    pub document: String,
    pub trust: RetrievalTrust,
    pub notes: Vec<AuthoredCodeNote>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeNoteDraft {
    pub path: String,
    pub lines: Option<(u32, u32)>,
    pub text: String,
    pub agent: Option<String>,
}

pub struct CodeNotes<'a> {
    store: &'a SqlStore,
    path: &'a str,
}

fn is_within(file: &str, path: &str) -> bool {
    file.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with(PATH_SEPARATOR))
}

impl<'a> CodeNotes<'a> {
    pub fn new(store: &'a SqlStore, path: &'a str) -> Self {
        Self { store, path }
    }

    pub fn list(&self, within: Option<&str>) -> Result<CodeNoteListing> {
        let trust_scope = trust_scope_at(self.store, self.path)?;
        let trusted = store::list_trusted_devices(self.store, &trust_scope)?;
        let name = self.document_name()?;
        let mut notes = self.load(&name)?.notes()?;
        notes.retain(|held| {
            !held.note.removed
                && trusted.contains(&held.device_id)
                && within.is_none_or(|path| is_within(&held.note.anchor.anchor.file_path, path))
        });
        notes.sort_by_key(|held| {
            let anchor = &held.note.anchor.anchor;
            (anchor.file_path.clone(), anchor.line_start, held.note.created_at)
        });
        Ok(CodeNoteListing { document: name, trust: RetrievalTrust::Untrusted, notes })
    }

    pub fn add(&self, vault: &dyn KeyVault, draft: CodeNoteDraft) -> Result<AuthoredCodeNote> {
        let head = git_engine::resolve_revision(self.path, HEAD)?;
        let id =
            random_hex::<NOTE_ID_BYTES>().map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        let now = timestamp()?;
        let (line_start, line_end) = match draft.lines {
            Some((start, end)) if start > 0 => (start, end),
            Some(_) => return Err(rejected(TeamDocumentRejection::ThreadLineZero)),
            None => (0, 0),
        };
        let note = CodeNote {
            id,
            anchor: ThreadAnchor::kept(ReviewAnchor {
                file_path: draft.path,
                side: DiffSide::New,
                line_start,
                line_end,
                base_oid: head.clone(),
                head_oid: head,
                context_hash: String::new(),
                target_hash: String::new(),
            }),
            text: draft.text,
            agent: draft.agent,
            created_at: now,
            edited_at: now,
            removed: false,
        };
        self.state(vault, |_, _| Ok(note))
    }

    pub fn edit(&self, vault: &dyn KeyVault, id: &str, text: String) -> Result<AuthoredCodeNote> {
        if text.is_empty() {
            return Err(rejected(TeamDocumentRejection::EmptyThreadBody));
        }
        let now = timestamp()?;
        self.state(vault, |document, author| {
            let held = own_note(document, author, id)?;
            Ok(CodeNote { text, edited_at: now.max(held.created_at), ..held })
        })
    }

    pub fn remove(&self, vault: &dyn KeyVault, id: &str) -> Result<AuthoredCodeNote> {
        let now = timestamp()?;
        self.state(vault, |document, author| {
            let held = own_note(document, author, id)?;
            let edited_at = now.max(held.created_at);
            Ok(CodeNote { text: String::new(), edited_at, removed: true, ..held })
        })
    }

    pub fn attached(&self, file: &str) -> Result<Option<Vec<AuthoredCodeNote>>> {
        if git_engine::is_shallow_repository(self.path)? {
            return Ok(None);
        }
        let mut notes = self.list(Some(file))?.notes;
        notes.retain(|held| held.note.anchor.anchor.file_path == file);
        Ok(Some(notes))
    }

    fn document_name(&self) -> Result<String> {
        let root = git_engine::first_parent_root(self.path, HEAD)?;
        let prefix = TeamDocumentKind::CodeNotes.document_prefix();
        Ok(scoped_document_name(prefix, &root, DOCUMENT_SCOPE))
    }

    fn load(&self, name: &str) -> Result<CodeNotesDocument> {
        let document = CodeNotesDocument::named(name, fresh_team_document_peer()?)?;
        for stored in list_team_changes(self.store, name)? {
            document.merge_stored(&stored)?;
        }
        Ok(document)
    }

    fn state(
        &self,
        vault: &dyn KeyVault,
        change: impl FnOnce(&CodeNotesDocument, &str) -> Result<CodeNote>,
    ) -> Result<AuthoredCodeNote> {
        let trust_scope = trust_scope_at(self.store, self.path)?;
        let key = local_device_key(self.store, vault, &trust_scope)?;
        let device_id = key.device_id().to_hex();
        let name = self.document_name()?;
        let document = self.load(&name)?;
        let note = change(&document, &device_id)?;
        document.state_note(&key, &note)?;
        store::claim_team_document(self.store, &name, &trust_scope, ForeignOwner::Contest)?;
        merge_team_snapshot(self.store, &name, |stored| {
            for update in stored {
                document.merge_stored(update)?;
            }
            document.snapshot()
        })?;
        Ok(AuthoredCodeNote { device_id, note })
    }
}

fn own_note(document: &CodeNotesDocument, author: &str, id: &str) -> Result<CodeNote> {
    document
        .notes()?
        .into_iter()
        .find(|held| held.device_id == author && held.note.id == id && !held.note.removed)
        .map(|held| held.note)
        .ok_or_else(|| rejected(TeamDocumentRejection::UnknownNote))
}
