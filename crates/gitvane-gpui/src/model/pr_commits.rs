use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gitvane_core::review_comparison::missing_from_provider;
use shared_errors::Result;
use shared_types::CommitNode;
use shared_types::provider::ProviderChangedFile;
use workspace_runtime::review_inventory::LocalReviewFile;

use super::file_tree::FileTree;
use super::provider_review::{build_entries, review_rows, tree_paths};
use super::{AgentMarks, Anchoring, DiffModel, FileEntry, ReviewMarks, ReviewRow};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRequest {
    pub sha: String,
    pub parent: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitRefusal {
    Unlinked,
    NoBase,
    NoParent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitOpening {
    pub request: CommitRequest,
    pub checkout: PathBuf,
    pub base: String,
    pub head: String,
}

pub struct ShownCommit {
    pub request: CommitRequest,
    files: Vec<ProviderChangedFile>,
    entries: Vec<FileEntry>,
    tree: FileTree,
    collapsed: HashSet<String>,
    rows: Vec<ReviewRow>,
    selected: Option<usize>,
}

impl ShownCommit {
    fn new(request: CommitRequest, local: Vec<LocalReviewFile>) -> Result<Self> {
        let files = missing_from_provider(&[], local)?;
        let entries = build_entries(&files)?;
        let mut tree = FileTree::default();
        tree.extend(&tree_paths(&files)?, 0);
        let mut shown = Self {
            request,
            files,
            entries,
            tree,
            collapsed: HashSet::new(),
            rows: Vec::new(),
            selected: None,
        };
        shown.rebuild_rows()?;
        Ok(shown)
    }

    fn rebuild_rows(&mut self) -> Result<()> {
        self.rows = review_rows(
            &self.files,
            &self.tree,
            &self.entries,
            &self.collapsed,
            &ReviewMarks::default(),
            &HashMap::new(),
            &HashMap::new(),
        )?;
        Ok(())
    }

    pub fn rows(&self) -> &[ReviewRow] {
        &self.rows
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn toggle_directory(&mut self, path: &str) -> Result<()> {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_owned());
        }
        self.rebuild_rows()
    }

    pub fn step(&self, delta: isize) -> Option<usize> {
        let next = self.selected?.checked_add_signed(delta)?;
        (next < self.files.len()).then_some(next)
    }
}

#[derive(Default)]
pub struct PrCommits {
    head: Option<String>,
    listed: Option<Vec<CommitNode>>,
    opening: Option<CommitRequest>,
    cursor: Option<usize>,
    shown: Option<ShownCommit>,
    pub marks: AgentMarks,
    pub diff: DiffModel,
}

impl PrCommits {
    pub fn settle(&mut self, head: &str, listed: Option<Vec<CommitNode>>) -> bool {
        if self.head.as_deref() != Some(head) {
            self.head = Some(head.to_owned());
            self.listed = None;
            self.cursor = None;
        }
        let Some(listed) = listed else {
            return false;
        };
        let gone =
            self.current().is_some_and(|read| !listed.iter().any(|commit| commit.sha == read.sha));
        self.listed = Some(listed);
        gone
    }

    pub fn listed(&self) -> Option<&[CommitNode]> {
        self.listed.as_deref()
    }

    pub fn ask(
        &mut self,
        index: usize,
        checkout: Option<PathBuf>,
        range: Option<(String, String)>,
    ) -> std::result::Result<CommitOpening, CommitRefusal> {
        let checkout = checkout.ok_or(CommitRefusal::Unlinked)?;
        let (base, head) = range.ok_or(CommitRefusal::NoBase)?;
        let commit = self.listed.as_ref().and_then(|listed| listed.get(index));
        let (sha, parent) = commit
            .and_then(|commit| Some((commit.sha.clone(), commit.parents.first()?.clone())))
            .ok_or(CommitRefusal::NoParent)?;
        let request = CommitRequest { sha, parent };
        self.opening = Some(request.clone());
        self.cursor = Some(index);
        Ok(CommitOpening { request, checkout, base, head })
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn neighbour(&self, delta: isize) -> Option<usize> {
        self.beside(self.position(), delta)
    }

    pub fn move_cursor(&mut self, delta: isize) -> Option<usize> {
        let next = self.beside(self.cursor.or_else(|| self.position()), delta)?;
        self.cursor = Some(next);
        self.cursor
    }

    pub fn abandon(&mut self, request: &CommitRequest) {
        if self.opening.as_ref() == Some(request) {
            self.opening = None;
        }
    }

    pub fn idle(&self) -> bool {
        self.current().is_none()
    }

    fn current(&self) -> Option<&CommitRequest> {
        self.opening.as_ref().or_else(|| self.shown.as_ref().map(|shown| &shown.request))
    }

    fn position(&self) -> Option<usize> {
        let sha = &self.current()?.sha;
        self.listed.as_ref()?.iter().position(|commit| &commit.sha == sha)
    }

    fn beside(&self, from: Option<usize>, delta: isize) -> Option<usize> {
        let count = self.listed.as_ref()?.len();
        let next = match from {
            Some(at) => at.checked_add_signed(delta)?,
            None if delta > 0 => 0,
            None => count.checked_sub(1)?,
        };
        (next < count).then_some(next)
    }

    pub fn show(&mut self, request: CommitRequest, files: Vec<LocalReviewFile>) -> Result<bool> {
        if self.opening.as_ref() != Some(&request) {
            return Ok(false);
        }
        self.opening = None;
        self.diff.reset();
        self.diff.set_anchoring(Anchoring::Commenting);
        self.shown = Some(ShownCommit::new(request, files)?);
        Ok(true)
    }

    pub fn select(&mut self, index: usize) -> Option<(u64, &ProviderChangedFile)> {
        let commit = self.shown.as_mut()?;
        let file = commit.files.get(index)?;
        commit.selected = Some(index);
        Some((self.diff.begin(&file.path), file))
    }

    pub fn answered(&self) -> bool {
        self.head.is_some()
    }

    pub fn show_all(&mut self) {
        self.opening = None;
        self.shown = None;
    }

    pub fn shown(&self) -> Option<&ShownCommit> {
        self.shown.as_ref()
    }

    pub fn shown_mut(&mut self) -> Option<&mut ShownCommit> {
        self.shown.as_mut()
    }
}
