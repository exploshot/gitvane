use git_engine::{GrepReport, TreeEntry};
use shared_errors::{Error, Result};

use crate::model::excalidraw::drawing_preview;
use crate::model::{ImagePreview, LoadGate};

const BLOB_KIND: &str = "blob";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevisionBrowserAction {
    Query(String),
    Search,
    Open(usize),
    Back,
    Close,
}

#[derive(Debug, Clone, Default)]
pub enum FileState {
    #[default]
    Loading,
    Ready(String),
    Drawing(ImagePreview),
    Unavailable(Option<String>),
}

impl FileState {
    pub fn read(path: &str, bytes: Vec<u8>) -> Self {
        if git_engine::is_drawing_path(path.as_bytes())
            && let preview @ ImagePreview::Ready(_) = drawing_preview(&bytes)
        {
            return Self::Drawing(preview);
        }
        match String::from_utf8(bytes) {
            Ok(text) => Self::Ready(text),
            Err(error) => Self::Unavailable(Some(error.to_string())),
        }
    }

    pub fn settle(&mut self, outcome: Result<Self>) -> Option<Error> {
        match outcome {
            Ok(state) => {
                *self = state;
                None
            }
            Err(
                error @ (Error::FileInspectionRefused { .. } | Error::RevisionFileNotFound { .. }),
            ) => {
                *self = Self::Unavailable(Some(error.to_string()));
                None
            }
            Err(error) => {
                *self = Self::Unavailable(None);
                Some(error)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserRow {
    pub path: String,
    pub line: Option<usize>,
    pub text: Option<String>,
}

#[derive(Debug)]
enum Listing {
    Loading,
    Listed(Vec<String>),
    Unavailable,
}

#[derive(Debug)]
enum Contents {
    Idle,
    Searching,
    Found(GrepReport),
    Unavailable,
}

#[derive(Debug)]
struct OpenFile {
    path: String,
    line: Option<usize>,
    state: FileState,
}

#[derive(Debug)]
pub struct RevisionBrowserModel {
    revision: Option<String>,
    query: String,
    listing: Listing,
    matching: Vec<usize>,
    contents: Contents,
    file: Option<OpenFile>,
    tree_gate: LoadGate,
    grep_gate: LoadGate,
    file_gate: LoadGate,
}

impl Default for RevisionBrowserModel {
    fn default() -> Self {
        Self {
            revision: None,
            query: String::new(),
            listing: Listing::Loading,
            matching: Vec::new(),
            contents: Contents::Idle,
            file: None,
            tree_gate: LoadGate::default(),
            grep_gate: LoadGate::default(),
            file_gate: LoadGate::default(),
        }
    }
}

impl RevisionBrowserModel {
    pub fn is_open(&self) -> bool {
        self.revision.is_some()
    }

    pub fn revision(&self) -> Option<&str> {
        self.revision.as_deref()
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn open(&mut self, revision: String) -> u64 {
        self.close();
        self.revision = Some(revision);
        self.tree_gate.begin()
    }

    pub fn close(&mut self) {
        self.revision = None;
        self.query.clear();
        self.listing = Listing::Loading;
        self.matching.clear();
        self.contents = Contents::Idle;
        self.file = None;
        self.tree_gate.begin();
        self.grep_gate.begin();
        self.file_gate.begin();
    }

    pub fn apply_tree(
        &mut self,
        generation: u64,
        outcome: Result<Vec<TreeEntry>>,
    ) -> Option<Error> {
        if !self.tree_gate.admits(generation) {
            return None;
        }
        match outcome {
            Ok(entries) => {
                let mut paths: Vec<String> = entries
                    .into_iter()
                    .filter(|entry| entry.kind == BLOB_KIND)
                    .map(|entry| entry.path)
                    .collect();
                paths.sort();
                self.listing = Listing::Listed(paths);
                self.refilter();
                None
            }
            Err(error) => {
                self.listing = Listing::Unavailable;
                Some(error)
            }
        }
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.contents = Contents::Idle;
        self.grep_gate.begin();
        self.refilter();
    }

    fn refilter(&mut self) {
        let needle = self.query.trim().to_lowercase();
        self.matching = match &self.listing {
            Listing::Listed(paths) => paths
                .iter()
                .enumerate()
                .filter(|(_, path)| needle.is_empty() || path.to_lowercase().contains(&needle))
                .map(|(index, _)| index)
                .collect(),
            Listing::Loading | Listing::Unavailable => Vec::new(),
        };
    }

    pub fn begin_search(&mut self) -> Option<(u64, String)> {
        let pattern = self.query.trim().to_owned();
        if pattern.is_empty() || !matches!(self.listing, Listing::Listed(_)) {
            return None;
        }
        self.contents = Contents::Searching;
        Some((self.grep_gate.begin(), pattern))
    }

    pub fn apply_search(&mut self, generation: u64, outcome: Result<GrepReport>) -> Option<Error> {
        if !self.grep_gate.admits(generation) {
            return None;
        }
        match outcome {
            Ok(report) => {
                self.contents = Contents::Found(report);
                None
            }
            Err(error) => {
                self.contents = Contents::Unavailable;
                Some(error)
            }
        }
    }

    pub fn show_hits(&self) -> bool {
        matches!(self.contents, Contents::Found(_))
    }

    pub fn searching(&self) -> bool {
        matches!(self.contents, Contents::Searching)
    }

    pub fn truncated(&self) -> bool {
        matches!(&self.contents, Contents::Found(report) if report.truncated)
    }

    pub fn total_paths(&self) -> usize {
        match &self.listing {
            Listing::Listed(paths) => paths.len(),
            Listing::Loading | Listing::Unavailable => 0,
        }
    }

    pub fn loading(&self) -> bool {
        matches!(self.listing, Listing::Loading)
    }

    pub fn tree_unavailable(&self) -> bool {
        matches!(self.listing, Listing::Unavailable)
    }

    pub fn search_unavailable(&self) -> bool {
        matches!(self.contents, Contents::Unavailable)
    }

    pub fn row_count(&self) -> usize {
        match &self.contents {
            Contents::Found(report) => report.matches.len(),
            _ => self.matching.len(),
        }
    }

    pub fn row(&self, position: usize) -> Option<BrowserRow> {
        match (&self.contents, &self.listing) {
            (Contents::Found(report), _) => {
                let hit = report.matches.get(position)?;
                Some(BrowserRow {
                    path: hit.path.clone(),
                    line: Some(hit.line),
                    text: Some(hit.text.clone()),
                })
            }
            (_, Listing::Listed(paths)) => {
                let path = paths.get(*self.matching.get(position)?)?;
                Some(BrowserRow { path: path.clone(), line: None, text: None })
            }
            _ => None,
        }
    }

    pub fn open_file(&mut self, row: &BrowserRow) -> u64 {
        self.file =
            Some(OpenFile { path: row.path.clone(), line: row.line, state: FileState::Loading });
        self.file_gate.begin()
    }

    pub fn close_file(&mut self) {
        self.file = None;
        self.file_gate.begin();
    }

    pub fn file(&self) -> Option<(&str, Option<usize>, &FileState)> {
        let open = self.file.as_ref()?;
        Some((open.path.as_str(), open.line, &open.state))
    }

    pub fn apply_file(&mut self, generation: u64, outcome: Result<FileState>) -> Option<Error> {
        if !self.file_gate.admits(generation) {
            return None;
        }
        self.file.as_mut()?.state.settle(outcome)
    }
}
