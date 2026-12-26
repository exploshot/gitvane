use std::path::{Path, PathBuf};

use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use workspace_runtime::code_notes::{
    CodeNoteDraft, CodeNoteEntry, CodeNoteIdentity, CodeNoteOverview,
};

use crate::model::LoadGate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteLine {
    pub path: String,
    pub line: u32,
    pub blob: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteTarget {
    File,
    Line { line: u32, checked: String },
    Edit(String),
}

#[derive(Debug, Clone)]
pub struct NoteComposer {
    pub target: NoteTarget,
    pub original: String,
    pub text: String,
    pub saving: Option<u64>,
}

impl NoteComposer {
    fn new(target: NoteTarget, original: String) -> Self {
        let text = original.clone();
        Self { target, original, text, saving: None }
    }

    fn dirty(&self) -> bool {
        self.text.trim() != self.original.trim()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteConfirmation {
    Remove(String),
    Discard { close: bool },
}

#[derive(Debug, Clone)]
pub struct NotesDialog {
    pub file: String,
    pub composer: Option<NoteComposer>,
    pub confirming: Option<NoteConfirmation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeNotesAction {
    Close,
    Back,
    Compose,
    Edit(String),
    Type(String),
    Save,
    AskRemove(String),
    Keep,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeNoteChange {
    Add(CodeNoteDraft),
    Edit { id: String, text: String },
    Remove(String),
}

#[derive(Default)]
pub struct CodeNotesModel {
    gate: LoadGate,
    checkout: PathBuf,
    overview: Option<CodeNoteOverview>,
    failed: bool,
    identity: CodeNoteIdentity,
    dialog: Option<NotesDialog>,
    refusal: Option<CredentialStoreUnavailableReason>,
    saves: u64,
}

impl CodeNotesModel {
    pub fn begin(&mut self, checkout: &Path) -> u64 {
        if self.checkout != checkout {
            self.checkout = checkout.to_path_buf();
            self.overview = None;
            self.failed = false;
            self.identity = CodeNoteIdentity::default();
            self.dialog = None;
        }
        self.gate.begin()
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<CodeNoteOverview>) -> Option<Error> {
        if generation != self.gate.current() {
            return None;
        }
        match outcome {
            Ok(overview) => {
                self.overview = Some(overview);
                self.failed = false;
                None
            }
            Err(error) => (!std::mem::replace(&mut self.failed, true)).then_some(error),
        }
    }

    pub fn checkout(&self) -> &Path {
        &self.checkout
    }

    pub fn identity(&self) -> CodeNoteIdentity {
        self.identity.clone()
    }

    pub fn loaded(&self) -> bool {
        self.overview.is_some()
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn shared(&self) -> Option<bool> {
        self.overview.as_ref().map(|overview| overview.shared)
    }

    pub fn notes<'a>(&'a self, file: &'a str) -> impl Iterator<Item = &'a CodeNoteEntry> {
        self.overview
            .iter()
            .flat_map(|overview| &overview.entries)
            .filter(move |entry| entry.held.note.anchor.anchor.file_path == file)
    }

    pub fn count(&self, file: &str) -> Option<usize> {
        self.loaded().then(|| self.notes(file).count())
    }

    pub fn is_own(&self, entry: &CodeNoteEntry) -> bool {
        let own = self.overview.as_ref().and_then(|overview| overview.own_device.as_ref());
        own == Some(&entry.held.device_id)
    }

    pub fn marked(&self, file: &str, line: u32, blob: Option<&str>) -> bool {
        self.notes(file).any(|entry| {
            let anchor = &entry.held.note.anchor.anchor;
            !entry.older_version
                && anchor.line_start > 0
                && (anchor.line_start..=anchor.line_end).contains(&line)
                && blob.is_none_or(|blob| blob == anchor.head_oid)
        })
    }

    pub fn dialog(&self) -> Option<&NotesDialog> {
        self.dialog.as_ref()
    }

    pub fn open(&mut self, file: String, target: Option<NoteTarget>) {
        let composer = target.map(|target| NoteComposer::new(target, String::new()));
        self.dialog = Some(NotesDialog { file, composer, confirming: None });
        self.failed = false;
        self.refusal = None;
    }

    pub fn refuse(&mut self, refusal: Option<CredentialStoreUnavailableReason>) {
        self.refusal = refusal;
    }

    pub fn refusal(&self) -> Option<CredentialStoreUnavailableReason> {
        self.refusal
    }

    pub fn leave(&mut self, close: bool) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if dialog.composer.as_ref().is_some_and(NoteComposer::dirty) {
            dialog.confirming = Some(NoteConfirmation::Discard { close });
        } else if close || dialog.composer.is_none() {
            self.dialog = None;
        } else {
            dialog.composer = None;
        }
    }

    pub fn compose(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            dialog.composer = Some(NoteComposer::new(NoteTarget::File, String::new()));
        }
    }

    pub fn edit(&mut self, id: String) {
        let text = self.dialog.as_ref().and_then(|dialog| {
            let entry = self.notes(&dialog.file).find(|entry| entry.held.note.id == id)?;
            Some(entry.held.note.text.clone())
        });
        if let (Some(dialog), Some(text)) = (&mut self.dialog, text) {
            dialog.composer = Some(NoteComposer::new(NoteTarget::Edit(id), text));
        }
    }

    pub fn type_text(&mut self, text: String) {
        if let Some(composer) = self.dialog.as_mut().and_then(|dialog| dialog.composer.as_mut()) {
            composer.text = text;
        }
    }

    pub fn take_change(&mut self) -> Option<(u64, CodeNoteChange)> {
        let dialog = self.dialog.as_mut()?;
        let composer = dialog.composer.as_mut()?;
        if self.refusal.is_some() || composer.saving.is_some() || composer.text.trim().is_empty() {
            return None;
        }
        self.saves += 1;
        composer.saving = Some(self.saves);
        let text = composer.text.clone();
        let (lines, checked) = match &composer.target {
            NoteTarget::File => (None, None),
            NoteTarget::Line { line, checked } => (Some((*line, *line)), Some(checked.clone())),
            NoteTarget::Edit(id) => {
                return Some((self.saves, CodeNoteChange::Edit { id: id.clone(), text }));
            }
        };
        let path = dialog.file.clone();
        let draft = CodeNoteDraft { path, lines, text, agent: None, checked };
        Some((self.saves, CodeNoteChange::Add(draft)))
    }

    pub fn saved(&mut self, save: Option<u64>, stored: bool) -> bool {
        if stored {
            self.identity = CodeNoteIdentity::default();
        }
        let Some(dialog) = &mut self.dialog else {
            return false;
        };
        let answered =
            dialog.composer.as_mut().filter(|composer| save.is_some() && composer.saving == save);
        let Some(composer) = answered else {
            return false;
        };
        if stored {
            dialog.composer = None;
            dialog.confirming = None;
        } else {
            composer.saving = None;
        }
        true
    }

    pub fn ask_remove(&mut self, id: String) {
        if let Some(dialog) = &mut self.dialog {
            dialog.confirming = Some(NoteConfirmation::Remove(id));
        }
    }

    pub fn keep(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            dialog.confirming = None;
        }
    }

    pub fn confirm(&mut self) -> Option<CodeNoteChange> {
        let dialog = self.dialog.as_mut()?;
        match dialog.confirming.take()? {
            NoteConfirmation::Remove(id) => return Some(CodeNoteChange::Remove(id)),
            NoteConfirmation::Discard { close: true } => self.dialog = None,
            NoteConfirmation::Discard { close: false } => dialog.composer = None,
        }
        None
    }
}
