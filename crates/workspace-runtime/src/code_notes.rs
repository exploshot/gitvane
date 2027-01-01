use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use serde::Serialize;
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::agent_tooling::RetrievalTrust;
use shared_types::text_safety::revealed;
use shared_types::{DiffSide, MAX_TEAM_DOCUMENT_BYTES, ReviewAnchor};
use store::{SqlStore, fresh_team_document_peer, list_team_changes, merge_team_snapshot};
use team_docs::{
    CodeNote, CodeNotesDocument, DeviceId, DeviceKey, DocumentIdentity, MAX_AGENT_BYTES,
    SpaceIdentity, TeamDocumentKind, ThreadAnchor, rejected,
};

use crate::jujutsu::with_own_head;

pub use team_docs::{AuthoredCodeNote, KeyVault};

use crate::local_review_quality::timestamp;
use crate::random_hex::random_hex;
use crate::space_link::CODE_NOTES_SCOPE;
use crate::space_replica::space_devices;
use crate::team_document_access::{claim_document, require_claimable_document};
use crate::team_identity::{local_device_key, trust_scope_at, trusted_device_set};

const HEAD: &str = "HEAD";
const WORKING_TREE: &str = "working tree";
const PATH_SEPARATOR: char = '/';
const NOTE_ID_BYTES: usize = 16;
const MAX_STORED_BYTES: usize = 2 * MAX_TEAM_DOCUMENT_BYTES;
const CARRIAGE_LINE_END: &str = "\r\n";
const LINE_END: &str = "\n";
const AGENT_LINE: &str = "Written by an agent:";
pub(crate) const PERSON_EDIT: &str = ", edited by a person";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeNoteListing {
    pub document: String,
    pub trust: RetrievalTrust,
    pub notes: Vec<CodeNoteEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeNoteEntry {
    #[serde(flatten)]
    pub held: AuthoredCodeNote,
    pub older_version: bool,
    pub unknown_device: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeNoteOverview {
    pub entries: Vec<CodeNoteEntry>,
    pub own_device: Option<String>,
    pub shared: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CodeNoteIdentity(Arc<OnceLock<String>>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeNoteDraft {
    pub path: String,
    pub lines: Option<(u32, u32)>,
    pub text: String,
    pub agent: Option<String>,
    pub checked: Option<String>,
}

pub fn line_range(line: Option<u32>, end_line: Option<u32>) -> Option<(u32, u32)> {
    match (line, end_line) {
        (Some(start), Some(end)) => Some((start, end)),
        (Some(start), None) => Some((start, start)),
        (None, _) => None,
    }
}

pub struct CodeNotes<'a> {
    store: &'a SqlStore,
    path: &'a str,
}

fn is_within(file: &str, path: &str) -> bool {
    file.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with(PATH_SEPARATOR))
}

pub fn shown_text(text: &str) -> String {
    revealed(text, usize::MAX, |symbol| matches!(symbol, '\n' | '\t')).0
}

fn shown(mut held: AuthoredCodeNote) -> AuthoredCodeNote {
    held.note.text = shown_text(&held.note.text);
    held
}

fn normalized(text: &str) -> String {
    text.replace(CARRIAGE_LINE_END, LINE_END)
}

fn agent_line(agent: &str) -> String {
    format!("{AGENT_LINE} {agent}{LINE_END}")
}

fn stored_text(agent: Option<&str>, body: &str) -> String {
    match agent {
        Some(agent) => format!("{}{}", agent_line(agent), normalized(body)),
        None => normalized(body),
    }
}

fn unmarked(mut held: AuthoredCodeNote) -> AuthoredCodeNote {
    if let Some(agent) = &held.note.agent
        && let Some(body) = held.note.text.strip_prefix(&agent_line(agent))
    {
        held.note.text = body.to_owned();
    }
    held
}

pub(crate) fn cut(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn edited_by_person(agent: &str) -> String {
    match agent.ends_with(PERSON_EDIT) {
        true => agent.to_owned(),
        false => format!("{}{PERSON_EDIT}", cut(agent, MAX_AGENT_BYTES - PERSON_EDIT.len())),
    }
}

impl<'a> CodeNotes<'a> {
    pub fn new(store: &'a SqlStore, path: &'a str) -> Self {
        Self { store, path }
    }

    pub fn list(&self, vault: &dyn KeyVault, within: Option<&str>) -> Result<CodeNoteListing> {
        let document = self.document_name()?;
        let notes = self
            .entries(vault, &document, within)?
            .into_iter()
            .map(|entry| CodeNoteEntry { held: shown(entry.held), ..entry })
            .collect();
        Ok(CodeNoteListing { document, trust: RetrievalTrust::Untrusted, notes })
    }

    fn entries(
        &self,
        vault: &dyn KeyVault,
        document: &str,
        within: Option<&str>,
    ) -> Result<Vec<CodeNoteEntry>> {
        let visible = self.visible(document, within)?;
        let known = match visible.is_empty() {
            true => HashSet::new(),
            false => self.known_devices(vault)?,
        };
        let mut current: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut notes = Vec::new();
        for mut held in visible {
            let unknown_device = !known.contains(&DeviceId::from_hex(&held.device_id)?);
            let anchor = &mut held.note.anchor.anchor;
            let present = match current.entry(anchor.file_path.clone()) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(slot) => slot.insert(self.comparable_oid(&anchor.file_path)?),
            };
            let older_version = present.as_ref() != Some(&anchor.head_oid);
            if older_version {
                (anchor.line_start, anchor.line_end) = (0, 0);
            }
            notes.push(CodeNoteEntry { held, older_version, unknown_device });
        }
        Ok(notes)
    }

    pub fn overview(
        &self,
        vault: &dyn KeyVault,
        identity: &CodeNoteIdentity,
    ) -> Result<CodeNoteOverview> {
        let unrooted = !self.has_document()?
            || engine_git::is_shallow_repository(self.path)?
            || with_own_head(Path::new(self.path), || engine_git::resolve_head_commit(self.path))?
                .is_none();
        if unrooted {
            return Ok(CodeNoteOverview::default());
        }
        let document = match identity.0.get() {
            Some(known) => known.clone(),
            None => {
                let named = self.document_name()?;
                identity.0.get_or_init(|| named).clone()
            }
        };
        let entries = self.entries(vault, &document, None)?;
        let key = match entries.is_empty() {
            true => None,
            false => DeviceKey::load_existing(vault)?,
        };
        Ok(CodeNoteOverview {
            own_device: key.map(|key| key.device_id().to_hex()),
            shared: self.is_shared(&document)?,
            entries,
        })
    }

    pub fn current_blob(&self, file: &str, shown: Option<&str>) -> Result<Option<String>> {
        let current = self.comparable_oid(file)?;
        Ok(current.filter(|current| shown.is_none_or(|shown| shown == current)))
    }

    fn has_document(&self) -> Result<bool> {
        let repository = trust_scope_at(self.store, self.path)?;
        let documents = store::list_team_documents_of(self.store, &repository)?;
        Ok(documents
            .iter()
            .any(|name| TeamDocumentKind::for_document(name) == Some(TeamDocumentKind::CodeNotes)))
    }

    fn is_shared(&self, document: &str) -> Result<bool> {
        let repository = trust_scope_at(self.store, self.path)?;
        let Some(link) = store::get_space_link(self.store, &repository)? else {
            return Ok(false);
        };
        let shared = store::list_space_documents(self.store, &link.space)?;
        Ok(shared.iter().any(|shared| shared.name == document))
    }

    pub fn add(&self, vault: &dyn KeyVault, draft: CodeNoteDraft) -> Result<AuthoredCodeNote> {
        let head =
            with_own_head(Path::new(self.path), || engine_git::resolve_revision(self.path, HEAD))?;
        let id =
            random_hex::<NOTE_ID_BYTES>().map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        let now = timestamp()?;
        let (line_start, line_end) = match draft.lines {
            Some((start, end)) if start > 0 => (start, end),
            Some(_) => return Err(rejected(TeamDocumentRejection::ThreadLineZero)),
            None => (0, 0),
        };
        let blob = engine_git::working_blob_oid(self.path, &draft.path)?.ok_or_else(|| {
            Error::RevisionFileNotFound {
                revision: WORKING_TREE.to_owned(),
                path: draft.path.clone(),
            }
        })?;
        if draft.checked.as_ref().is_some_and(|checked| *checked != blob) {
            return Err(Error::WorkingFileStale { path: draft.path });
        }
        let anchor = ReviewAnchor {
            file_path: draft.path,
            side: DiffSide::New,
            line_start,
            line_end,
            base_oid: head,
            head_oid: blob,
            context_hash: String::new(),
            target_hash: String::new(),
        };
        let note = CodeNote {
            id,
            anchor: ThreadAnchor::kept(anchor),
            text: stored_text(draft.agent.as_deref(), &draft.text),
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
            let edited_at = now.max(held.created_at);
            let agent = held.agent.as_deref().map(edited_by_person);
            let text = stored_text(agent.as_deref(), &text);
            Ok(CodeNote { text, agent, edited_at, ..held })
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

    pub(crate) fn change_of_agent(
        &self,
        vault: &dyn KeyVault,
        id: &str,
        agent: &str,
        text: Option<String>,
    ) -> Result<AuthoredCodeNote> {
        let now = timestamp()?;
        self.state(vault, |document, author| {
            let held = own_note(document, author, id)?;
            if held.agent.as_deref() != Some(agent) {
                return Err(rejected(TeamDocumentRejection::UnknownNote));
            }
            let edited_at = now.max(held.created_at);
            let removed = text.is_none();
            let text = match text {
                Some(text) => stored_text(Some(agent), &text),
                None => String::new(),
            };
            Ok(CodeNote { text, edited_at, removed, ..held })
        })
    }

    pub(crate) fn count_of_agent(&self, agent: &str) -> Result<usize> {
        let repository = trust_scope_at(self.store, self.path)?;
        let edited = edited_by_person(agent);
        let mut count = 0;
        for name in store::list_team_documents_of(self.store, &repository)? {
            if TeamDocumentKind::for_document(&name) != Some(TeamDocumentKind::CodeNotes) {
                continue;
            }
            count += self
                .load(&name)?
                .notes()?
                .iter()
                .filter_map(|held| held.note.agent.as_deref())
                .filter(|mark| *mark == agent || *mark == edited)
                .count();
        }
        Ok(count)
    }

    pub(crate) fn require_person_key(&self, vault: &dyn KeyVault) -> Result<()> {
        let repository = trust_scope_at(self.store, self.path)?;
        let trusted = trusted_device_set(self.store, &repository)?;
        match DeviceKey::load_existing(vault)? {
            Some(key) if trusted.contains(&key.device_id()) => Ok(()),
            _ => Err(rejected(TeamDocumentRejection::NoNoteAuthor)),
        }
    }

    pub fn document(&self) -> Result<Option<String>> {
        if engine_git::is_shallow_repository(self.path)? {
            return Ok(None);
        }
        self.document_name().map(Some)
    }

    pub fn attached(
        &self,
        vault: &dyn KeyVault,
        document: &str,
        file: &str,
    ) -> Result<Vec<AuthoredCodeNote>> {
        let known = self.known_devices(vault)?;
        let mut notes = Vec::new();
        for held in self.visible(document, Some(file))? {
            let author = DeviceId::from_hex(&held.device_id)?;
            if held.note.anchor.anchor.file_path == file && known.contains(&author) {
                notes.push(shown(held));
            }
        }
        Ok(notes)
    }

    fn known_devices(&self, vault: &dyn KeyVault) -> Result<HashSet<DeviceId>> {
        let trust_scope = trust_scope_at(self.store, self.path)?;
        let mut known = trusted_device_set(self.store, &trust_scope)?;
        if let Some(key) = DeviceKey::load_existing(vault)? {
            known.insert(key.device_id());
            known.extend(space_devices(self.store, &SpaceIdentity::of_device(&key)?)?);
        }
        Ok(known)
    }

    fn comparable_oid(&self, file: &str) -> Result<Option<String>> {
        match engine_git::working_blob_oid(self.path, file) {
            Ok(oid) => Ok(oid),
            Err(Error::Git { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn visible(&self, document: &str, within: Option<&str>) -> Result<Vec<AuthoredCodeNote>> {
        let trust_scope = trust_scope_at(self.store, self.path)?;
        require_claimable_document(self.store, document, &trust_scope, false)?;
        let mut notes: Vec<_> = self.load(document)?.notes()?.into_iter().map(unmarked).collect();
        notes.retain(|held| {
            !held.note.removed
                && within.is_none_or(|path| is_within(&held.note.anchor.anchor.file_path, path))
        });
        notes.sort_by_key(|held| {
            let anchor = &held.note.anchor.anchor;
            (anchor.file_path.clone(), anchor.line_start, held.note.created_at)
        });
        Ok(notes)
    }

    fn document_name(&self) -> Result<String> {
        let root = engine_git::first_parent_root(self.path, HEAD)?;
        let kind = TeamDocumentKind::CodeNotes;
        Ok(DocumentIdentity::new(&root, kind, CODE_NOTES_SCOPE)?.name())
    }

    fn load(&self, name: &str) -> Result<CodeNotesDocument> {
        let changes = list_team_changes(self.store, name)?;
        if changes.iter().map(Vec::len).sum::<usize>() > MAX_STORED_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        let document = CodeNotesDocument::named(name, fresh_team_document_peer()?)?;
        for stored in changes {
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
        let name = self.document_name()?;
        require_claimable_document(self.store, &name, &trust_scope, false)?;
        let key = local_device_key(self.store, vault, &trust_scope)?;
        let device_id = key.device_id().to_hex();
        let document = self.load(&name)?;
        let note = change(&document, &device_id)?;
        document.state_note(&key, &note)?;
        claim_document(self.store, &name, &trust_scope, false)?;
        merge_team_snapshot(self.store, &name, |stored| {
            for update in stored {
                document.merge_stored(update)?;
            }
            document.snapshot()
        })?;
        Ok(unmarked(AuthoredCodeNote { device_id, note }))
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
