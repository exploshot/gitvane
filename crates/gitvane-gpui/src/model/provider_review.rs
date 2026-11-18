use std::collections::HashSet;

use gpui::SharedString;
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderChangeRequest, ProviderChangedFile, ProviderRepository, ProviderRequestState,
    ProviderReviewAction, ProviderReviewDetail, ProviderReviewDiagnosticKind, ProviderReviewSubmit,
};
use shared_types::{DiffFile, DiffFileStatus};

use crate::atoms::BadgeTone;
use crate::copy;
use crate::model::file_tree::{DetailRow, TreePath, tree_rows};
use crate::model::rebase::short_oid;
use crate::model::review_actions::{ReviewForm, ReviewVerdict, verdict_block};
use crate::model::{
    DiffEffect, DiffModel, FileEntry, FileStats, LineCounts, LoadGate, PillView,
    PullRequestRowView, StatusCode, state_pill,
};

const KIND_ADDED: &str = "added";
const KIND_MODIFIED: &str = "modified";
const KIND_TYPE_CHANGED: &str = "typechanged";
const KIND_REMOVED: &str = "removed";
const KIND_RENAMED: &str = "renamed";
const KIND_COPIED: &str = "copied";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReviewSection {
    #[default]
    Changes,
    Overview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewTarget {
    pub connection_id: String,
    pub remote_id: String,
    pub full_path: String,
    pub number: u64,
    pub title: String,
    pub state: Option<PillView>,
    pub section: ReviewSection,
    pub verdict: Option<ReviewVerdict>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewAvailability {
    Loading,
    Ready,
    Unavailable,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReviewLookup {
    #[default]
    Absent,
    Unavailable,
    Open(ReviewTarget),
}

impl ReviewTarget {
    pub fn from_row(row: &PullRequestRowView) -> Self {
        Self {
            connection_id: row.connection_id.clone(),
            remote_id: row.repository_remote_id.clone(),
            full_path: row.repository.clone(),
            number: row.number,
            title: row.title.clone(),
            state: row.detail.state.as_ref().map(state_pill),
            section: ReviewSection::Changes,
            verdict: None,
        }
    }

    pub fn with_verdict(self, verdict: ReviewVerdict) -> Self {
        Self { verdict: Some(verdict), ..self }
    }

    pub fn in_section(self, section: ReviewSection) -> Self {
        Self { section, ..self }
    }

    pub fn repository(&self) -> ProviderRepository {
        ProviderRepository {
            connection_id: self.connection_id.clone(),
            remote_id: self.remote_id.clone(),
            full_path: self.full_path.clone(),
            web_url: String::new(),
            can_write: false,
        }
    }

    pub fn footer_label(&self) -> String {
        copy::review_footer_label(&self.full_path, self.number)
    }

    pub fn tab_title(&self) -> String {
        copy::review_heading(self.number, &self.title)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewRow {
    File { index: usize, depth: usize, label: SharedString, entry: FileEntry },
    Directory { path: String, label: SharedString, depth: usize, files: usize, collapsed: bool },
}

pub struct ProviderReviewModel {
    target: ReviewTarget,
    gate: LoadGate,
    failed: bool,
    files_unavailable: bool,
    request: Option<ProviderChangeRequest>,
    offered: Vec<ProviderReviewAction>,
    form: ReviewForm,
    files: Vec<ProviderChangedFile>,
    truncated: bool,
    selected: Option<usize>,
    collapsed: HashSet<String>,
    entries: Vec<FileEntry>,
    rows: Vec<ReviewRow>,
    diff: DiffModel,
}

impl ProviderReviewModel {
    pub fn new(target: ReviewTarget) -> Self {
        Self {
            target,
            gate: LoadGate::default(),
            failed: false,
            files_unavailable: false,
            request: None,
            offered: Vec::new(),
            form: ReviewForm::default(),
            files: Vec::new(),
            truncated: false,
            selected: None,
            collapsed: HashSet::new(),
            entries: Vec::new(),
            rows: Vec::new(),
            diff: DiffModel::default(),
        }
    }

    pub fn target(&self) -> &ReviewTarget {
        &self.target
    }

    pub fn request(&self) -> Option<&ProviderChangeRequest> {
        self.request.as_ref()
    }

    pub fn form(&self) -> &ReviewForm {
        &self.form
    }

    pub fn form_mut(&mut self) -> &mut ReviewForm {
        &mut self.form
    }

    pub fn verdict_block(&self, verdict: ReviewVerdict) -> Option<&'static str> {
        match &self.request {
            None => Some(copy::REVIEW_VERDICT_LOADING),
            Some(request) => verdict_block(
                verdict,
                request.state == ProviderRequestState::Open,
                Some(&self.offered),
            ),
        }
    }

    pub fn begin_submit(&mut self) -> Option<ProviderReviewSubmit> {
        let verdict = self.form.verdict()?;
        if self.verdict_block(verdict).is_some() {
            return None;
        }
        let expected_head = self.request.as_ref()?.head_oid.clone();
        let body = self.form.begin_submit()?;
        Some(ProviderReviewSubmit {
            repository: self.target.repository(),
            number: self.target.number,
            expected_head,
            action: verdict.action(),
            body,
        })
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn line_totals(&self) -> LineCounts {
        self.entries.iter().fold(LineCounts { additions: 0, deletions: 0 }, |total, entry| {
            match entry.stats {
                FileStats::Ready(counts) => LineCounts {
                    additions: total.additions.saturating_add(counts.additions),
                    deletions: total.deletions.saturating_add(counts.deletions),
                },
                _ => total,
            }
        })
    }

    pub fn diff(&self) -> &DiffModel {
        &self.diff
    }

    pub fn diff_mut(&mut self) -> &mut DiffModel {
        &mut self.diff
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_file(&self) -> Option<&ProviderChangedFile> {
        self.files.get(self.selected?)
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn begin(&mut self) -> u64 {
        self.failed = false;
        self.gate.begin()
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        let admitted = self.gate.admits(generation);
        self.failed = self.failed || admitted;
        admitted
    }

    pub fn availability(&self) -> ReviewAvailability {
        match (&self.request, self.failed) {
            (Some(_), _) => ReviewAvailability::Ready,
            (None, true) => ReviewAvailability::Unavailable,
            (None, false) => ReviewAvailability::Loading,
        }
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn files_empty(&self) -> bool {
        self.files.is_empty() && !self.files_unavailable
    }

    pub fn apply(&mut self, generation: u64, detail: ProviderReviewDetail) -> Result<bool> {
        if !self.gate.admits(generation) {
            return Ok(false);
        }
        let collapsed = HashSet::new();
        let entries = build_entries(&detail.files.items)?;
        let rows = review_rows(&detail.files.items, &entries, &collapsed)?;
        self.files_unavailable = detail
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == ProviderReviewDiagnosticKind::Files);
        self.truncated = detail.files.next_cursor.is_some();
        self.files = detail.files.items;
        self.offered = detail.actions;
        self.request = Some(detail.request);
        self.collapsed = collapsed;
        self.entries = entries;
        self.rows = rows;
        self.selected = None;
        self.diff.reset();
        if !self.files.is_empty() {
            self.select(0)?;
        }
        Ok(true)
    }

    pub fn select(&mut self, index: usize) -> Result<Option<DiffEffect>> {
        let Some(file) = self.files.get(index) else {
            return Ok(None);
        };
        self.selected = Some(index);
        let converted = match diff_file(file) {
            Ok(converted) => converted,
            Err(error) => {
                self.diff.reset();
                return Err(error);
            }
        };
        let generation = self.diff.begin(&file.path);
        Ok(Some(self.diff.apply(generation, Ok(vec![converted]))))
    }

    pub fn step_file(&mut self, delta: isize) -> Result<Option<DiffEffect>> {
        let Some(current) = self.selected else {
            return Ok(None);
        };
        let step = delta.unsigned_abs();
        let next = if delta < 0 { current.checked_sub(step) } else { current.checked_add(step) };
        match next.filter(|index| *index < self.files.len()) {
            Some(index) => self.select(index),
            None => Ok(None),
        }
    }

    pub fn toggle_directory(&mut self, path: &str) -> Result<()> {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_owned());
        }
        self.rebuild_rows()
    }

    pub fn deselect(&mut self) {
        self.selected = None;
        self.diff.reset();
    }

    pub fn rows(&self) -> &[ReviewRow] {
        &self.rows
    }

    fn rebuild_rows(&mut self) -> Result<()> {
        self.rows = review_rows(&self.files, &self.entries, &self.collapsed)?;
        Ok(())
    }

    pub fn file_notice(&self) -> Option<&'static str> {
        let file = self.selected_file()?;
        if file.binary == Some(true) {
            None
        } else if file.patch.is_none() {
            Some(copy::REVIEW_PATCH_UNAVAILABLE)
        } else {
            None
        }
    }

    pub fn header(&self) -> Option<ReviewHeader> {
        let request = self.request.as_ref()?;
        Some(ReviewHeader {
            heading: SharedString::from(copy::review_heading(request.number, &request.title)),
            author: request.author.clone(),
            source_branch: request.source_branch.clone(),
            target_branch: request.target_branch.clone(),
            head_oid: request.head_oid.clone(),
            head_short: short_oid(&request.head_oid),
            state: state_label(request.state),
            state_tone: state_tone(request.state),
            draft: request.draft,
            from_fork: request.from_fork,
            description: (!request.body.trim().is_empty()).then(|| request.body.clone()),
            web_url: request.web_url.clone(),
            repository: self.target.full_path.clone(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct ReviewHeader {
    pub heading: SharedString,
    pub author: String,
    pub source_branch: String,
    pub target_branch: String,
    pub head_oid: String,
    pub head_short: String,
    pub state: &'static str,
    pub state_tone: BadgeTone,
    pub draft: bool,
    pub from_fork: bool,
    pub description: Option<String>,
    pub web_url: String,
    pub repository: String,
}

fn build_entries(files: &[ProviderChangedFile]) -> Result<Vec<FileEntry>> {
    files
        .iter()
        .map(|file| {
            Ok(FileEntry {
                title: SharedString::from(file.path.clone()),
                path: SharedString::from(file.path.clone()),
                status: StatusCode::from(status_of(&file.kind)?),
                stats: stats_of(file)?,
                stats_reason: stats_reason_of(file),
            })
        })
        .collect()
}

fn review_rows(
    files: &[ProviderChangedFile],
    entries: &[FileEntry],
    collapsed: &HashSet<String>,
) -> Result<Vec<ReviewRow>> {
    let paths = files.iter().map(|file| TreePath::parse(&file.path)).collect::<Result<Vec<_>>>()?;
    tree_rows(&paths, collapsed)
        .into_iter()
        .map(|row| match row {
            DetailRow::File { index, depth, label } => {
                let entry = entries.get(index).cloned().ok_or_else(|| Error::Validation {
                    reason: copy::REVIEW_FILE_INDEX_INVALID.to_owned(),
                })?;
                Ok(ReviewRow::File { index, depth, label, entry })
            }
            DetailRow::Directory { path, label, depth, files, collapsed } => {
                Ok(ReviewRow::Directory { path, label, depth, files, collapsed })
            }
        })
        .collect()
}

pub(super) fn state_label(state: ProviderRequestState) -> &'static str {
    match state {
        ProviderRequestState::Open => copy::REVIEW_STATE_OPEN,
        ProviderRequestState::Closed => copy::REVIEW_STATE_CLOSED,
        ProviderRequestState::Merged => copy::REVIEW_STATE_MERGED,
        ProviderRequestState::Locked => copy::REVIEW_STATE_LOCKED,
    }
}

pub(super) fn state_tone(state: ProviderRequestState) -> BadgeTone {
    match state {
        ProviderRequestState::Open => BadgeTone::Success,
        ProviderRequestState::Closed => BadgeTone::Danger,
        ProviderRequestState::Merged => BadgeTone::Accent,
        ProviderRequestState::Locked => BadgeTone::Neutral,
    }
}

fn status_of(kind: &str) -> Result<DiffFileStatus> {
    match kind {
        KIND_ADDED => Ok(DiffFileStatus::Added),
        KIND_MODIFIED | KIND_TYPE_CHANGED => Ok(DiffFileStatus::Modified),
        KIND_REMOVED => Ok(DiffFileStatus::Deleted),
        KIND_RENAMED => Ok(DiffFileStatus::Renamed),
        KIND_COPIED => Ok(DiffFileStatus::Copied),
        other => Err(Error::Validation { reason: copy::review_kind_unknown(other) }),
    }
}

fn stats_of(file: &ProviderChangedFile) -> Result<FileStats> {
    if file.binary == Some(true) {
        return Ok(FileStats::Binary);
    }
    match file.additions.zip(file.deletions) {
        Some((additions, deletions)) => {
            let count = |value: u64| {
                u32::try_from(value).map_err(|_| Error::Validation {
                    reason: copy::REVIEW_COUNT_INVALID.to_owned(),
                })
            };
            Ok(FileStats::Ready(LineCounts {
                additions: count(additions)?,
                deletions: count(deletions)?,
            }))
        }
        None => Ok(FileStats::Unavailable),
    }
}

fn stats_reason_of(file: &ProviderChangedFile) -> Option<SharedString> {
    (file.binary != Some(true) && file.additions.zip(file.deletions).is_none())
        .then_some(SharedString::from(copy::STATS_UNAVAILABLE_PROVIDER))
}

fn diff_file(file: &ProviderChangedFile) -> Result<DiffFile> {
    let status = status_of(&file.kind)?;
    let binary = file.binary == Some(true);
    let hunks = if binary {
        Vec::new()
    } else {
        gitvane_core::provider_patch::parse_provider_patch(file.patch.as_deref())?
    };
    let old_path = match status {
        DiffFileStatus::Added => None,
        _ => file.previous_path.clone().or_else(|| Some(file.path.clone())),
    };
    let new_path = match status {
        DiffFileStatus::Deleted => None,
        _ => Some(file.path.clone()),
    };
    Ok(DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path,
        new_path,
        status,
        binary,
        old_blob: None,
        new_blob: None,
        hunks,
    })
}
