use std::path::PathBuf;

use gitvane_core::team_document_endpoint::local_key_vault;
use shared_errors::{CredentialStoreUnavailableReason, Result};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::code_notes::{CodeNoteIdentity, CodeNoteOverview, CodeNotes};

use super::{RepositoryRuntime, RuntimeFuture, repository_text};
use crate::model::CodeNoteChange;

const CODE_NOTE_OPERATION: &str = "code note";

impl RepositoryRuntime {
    pub fn code_notes(
        &self,
        path: PathBuf,
        identity: CodeNoteIdentity,
    ) -> RuntimeFuture<CodeNoteOverview> {
        self.on_code_notes(path, move |notes| notes.overview(&local_key_vault(), &identity))
    }

    pub fn code_note_store_refusal(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<CredentialStoreUnavailableReason>> {
        self.on_code_notes(path, |_| local_key_vault().refusal_without_asking())
    }

    pub fn code_note_line_blob(
        &self,
        path: PathBuf,
        file: String,
        shown: Option<String>,
    ) -> RuntimeFuture<Option<String>> {
        self.on_code_notes(path, move |notes| notes.current_blob(&file, shown.as_deref()))
    }

    pub fn change_code_note(&self, path: PathBuf, change: CodeNoteChange) -> RuntimeFuture<()> {
        self.on_code_notes(path, move |notes| {
            let vault = local_key_vault();
            match change {
                CodeNoteChange::Add(draft) => notes.add(&vault, draft),
                CodeNoteChange::Edit { id, text } => notes.edit(&vault, &id, text),
                CodeNoteChange::Remove(id) => notes.remove(&vault, &id),
            }
            .map(drop)
        })
    }

    fn on_code_notes<T: Send + 'static>(
        &self,
        path: PathBuf,
        task: impl FnOnce(CodeNotes<'_>) -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        self.on_session(move |session| async move {
            let store = session.store();
            run_blocking(CODE_NOTE_OPERATION, move || {
                task(CodeNotes::new(&store, repository_text(&path)?))
            })
            .await
        })
    }
}
