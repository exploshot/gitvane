use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};
use workspace_runtime::code_notes::{CodeNoteDraft, CodeNoteEntry, CodeNoteOverview};

use crate::model::LoadGate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteLine {
    pub path: String,
    pub line: u32,
    pub blob: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteTarget {
    New(Option<u32>),
    Edit(String),
}

#[derive(Debug, Clone)]
pub struct NoteComposer {
    pub target: NoteTarget,
    pub text: String,
    pub saving: bool,
}

#[derive(Debug, Clone)]
pub struct NotesDialog {
    pub file: String,
    pub composer: Option<NoteComposer>,
    pub removing: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeNotesAction {
    Close,
    Compose,
    Edit(String),
    Type(String),
    Discard,
    Save,
    AskRemove(String),
    KeepNote,
    Remove,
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
    dialog: Option<NotesDialog>,
}

impl CodeNotesModel {
    pub fn begin(&mut self, checkout: &Path) -> u64 {
        if self.checkout != checkout {
            self.checkout = checkout.to_path_buf();
            self.overview = None;
            self.failed = false;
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
        let composer =
            target.map(|target| NoteComposer { target, text: String::new(), saving: false });
        self.dialog = Some(NotesDialog { file, composer, removing: None });
        self.failed = false;
    }

    pub fn close(&mut self) {
        self.dialog = None;
    }

    pub fn compose(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            let target = NoteTarget::New(None);
            dialog.composer = Some(NoteComposer { target, text: String::new(), saving: false });
        }
    }

    pub fn edit(&mut self, id: String) {
        let text = self.dialog.as_ref().and_then(|dialog| {
            let entry = self.notes(&dialog.file).find(|entry| entry.held.note.id == id)?;
            Some(entry.held.note.text.clone())
        });
        if let (Some(dialog), Some(text)) = (&mut self.dialog, text) {
            let target = NoteTarget::Edit(id);
            dialog.composer = Some(NoteComposer { target, text, saving: false });
        }
    }

    pub fn type_text(&mut self, text: String) {
        if let Some(composer) = self.dialog.as_mut().and_then(|dialog| dialog.composer.as_mut()) {
            composer.text = text;
        }
    }

    pub fn discard(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            dialog.composer = None;
        }
    }

    pub fn take_change(&mut self) -> Option<CodeNoteChange> {
        let dialog = self.dialog.as_mut()?;
        let composer = dialog.composer.as_mut()?;
        if composer.saving || composer.text.trim().is_empty() {
            return None;
        }
        composer.saving = true;
        let text = composer.text.clone();
        Some(match &composer.target {
            NoteTarget::New(line) => CodeNoteChange::Add(CodeNoteDraft {
                path: dialog.file.clone(),
                lines: line.map(|line| (line, line)),
                text,
                agent: None,
            }),
            NoteTarget::Edit(id) => CodeNoteChange::Edit { id: id.clone(), text },
        })
    }

    pub fn saved(&mut self, stored: bool) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        match &mut dialog.composer {
            Some(composer) if composer.saving && !stored => composer.saving = false,
            Some(composer) if composer.saving => dialog.composer = None,
            _ => {}
        }
    }

    pub fn ask_remove(&mut self, id: String) {
        if let Some(dialog) = &mut self.dialog {
            dialog.removing = Some(id);
        }
    }

    pub fn keep_note(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            dialog.removing = None;
        }
    }

    pub fn take_removal(&mut self) -> Option<CodeNoteChange> {
        self.dialog.as_mut()?.removing.take().map(CodeNoteChange::Remove)
    }
}
