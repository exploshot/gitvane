mod build;
mod search;
mod secrets;
mod text;

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use git_engine::{CodeIndexReader, IndexableFile};
use serde::{Deserialize, Serialize};
use shared_errors::Result;
use store::{CodeIndexNamespace, CodeIndexStore};

use crate::app_data::DataDirectory;
use search::SearchView;

pub const DEFAULT_CODE_SEARCH_LIMIT: u32 = 10;
pub const MAX_CODE_SEARCH_LIMIT: u32 = 50;
pub const MAX_CODE_QUERY_BYTES: usize = 4096;
pub const MAX_CODE_HIT_TEXT_BYTES: usize = 4096;
const FOREIGN_SEPARATOR: char = '\\';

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
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeIndexReport {
    pub indexed: u32,
    pub skipped: u32,
    pub remaining: u32,
    pub over_budget: bool,
}

pub struct CodeIndexService {
    directory: DataDirectory,
    store: OnceLock<CodeIndexStore>,
    views: Mutex<Vec<Arc<SearchView>>>,
}

impl CodeIndexService {
    pub fn new(directory: impl Into<DataDirectory>) -> Self {
        Self { directory: directory.into(), store: OnceLock::new(), views: Mutex::default() }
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

fn searchable_files(reader: &CodeIndexReader) -> Result<Vec<IndexableFile>> {
    let mut files = reader.head_files()?;
    let secret: HashSet<String> = files
        .iter()
        .filter(|file| secrets::is_secret_path(&file.path))
        .map(|file| file.blob_oid.clone())
        .collect();
    files.retain(|file| {
        !secret.contains(&file.blob_oid)
            && !file.path.contains(|c: char| c.is_control() || c == FOREIGN_SEPARATOR)
    });
    Ok(files)
}
