mod build;
mod generated;
mod meaning;
mod search;
pub(crate) mod secrets;
mod share;
mod text;

pub use meaning::{CodeMeaning, MeaningAccess};
pub use secrets::{holds_config_secret, is_secret_path, secret_lines};
pub use share::{CodeShare, CodeShareReport, share_code_index};

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use engine_git::{CodeIndexReader, IndexableFile};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use store::engine::RecordVersion;
use store::{CodeIndexNamespace, CodeIndexStore, CodeIndexView, CodeTreeFiles};
use team_docs::SpaceId;

use crate::app_data::DataDirectory;
use search::SearchView;

pub const DEFAULT_CODE_SEARCH_LIMIT: u32 = 10;
pub const MAX_CODE_SEARCH_LIMIT: u32 = 50;
pub const MAX_CODE_QUERY_BYTES: usize = 4096;
pub const MAX_CODE_HIT_TEXT_BYTES: usize = 4096;
const FOREIGN_SEPARATOR: char = '\\';
const REBUILDING: &str = "the stored code index is unreadable and is rebuilt";
const STATE_POISONED: &str = "code index state lock is poisoned";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeSearchHit {
    pub blob_oid: String,
    pub path: String,
    pub first_line: u32,
    pub last_line: u32,
    pub score: f64,
    pub text: String,
    pub text_truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeSearchReport {
    pub hits: Vec<CodeSearchHit>,
    pub truncated: bool,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub words_only: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeIndexReport {
    pub indexed: u32,
    pub skipped: u32,
    pub remaining: u32,
    pub over_budget: bool,
}

#[derive(PartialEq)]
struct IndexedTree {
    namespace: CodeIndexNamespace,
    version: RecordVersion,
    tree: Option<String>,
}

pub struct CodeIndexService {
    directory: DataDirectory,
    store: OnceLock<CodeIndexStore>,
    views: Mutex<Vec<Arc<SearchView>>>,
    indexed: Mutex<Vec<IndexedTree>>,
    meaning: Option<Arc<dyn CodeMeaning>>,
    shared: Mutex<Vec<share::SharedTree>>,
    full: Mutex<Vec<SpaceId>>,
}

impl CodeIndexService {
    pub fn new(directory: impl Into<DataDirectory>) -> Self {
        Self {
            directory: directory.into(),
            store: OnceLock::new(),
            views: Mutex::default(),
            indexed: Mutex::default(),
            meaning: None,
            shared: Mutex::default(),
            full: Mutex::default(),
        }
    }

    pub fn with_meaning(mut self, meaning: Arc<dyn CodeMeaning>) -> Self {
        self.meaning = Some(meaning);
        self
    }

    fn store(&self) -> Result<&CodeIndexStore> {
        if let Some(store) = self.store.get() {
            return Ok(store);
        }
        let opened = CodeIndexStore::open(self.directory.path()?)?;
        Ok(self.store.get_or_init(|| opened))
    }
}

fn namespace(common_directory: &Path) -> CodeIndexNamespace {
    CodeIndexNamespace::for_repository(common_directory.as_os_str())
}

fn stored_files(
    store: &CodeIndexStore,
    view: &CodeIndexView,
    reader: &CodeIndexReader,
    namespace: CodeIndexNamespace,
    tree: Option<&str>,
) -> Result<Vec<IndexableFile>> {
    let Some(tree) = tree else {
        return Ok(Vec::new());
    };
    if let Some(stored) = view.tree_files(tree)? {
        return Ok(stored
            .files
            .into_iter()
            .map(|(path, blob_oid)| IndexableFile { path, blob_oid })
            .collect());
    }
    let files = searchable_files(reader, tree)?;
    let listed = files.iter().map(|file| (file.path.clone(), file.blob_oid.clone())).collect();
    store.record_tree_files(namespace, &CodeTreeFiles { tree: tree.to_owned(), files: listed })?;
    Ok(files)
}

fn searchable_files(reader: &CodeIndexReader, tree: &str) -> Result<Vec<IndexableFile>> {
    let mut files = reader.tree_files(tree)?;
    let secret: HashSet<String> = files
        .iter()
        .filter(|file| secrets::is_secret_path(&file.path))
        .map(|file| file.blob_oid.clone())
        .collect();
    files.retain(|file| {
        !secret.contains(&file.blob_oid)
            && !file.path.contains(|c: char| c.is_control() || c == FOREIGN_SEPARATOR)
    });
    generated::own_files(reader, files)
}

fn poisoned() -> Error {
    Error::Ipc { detail: STATE_POISONED.to_owned() }
}
