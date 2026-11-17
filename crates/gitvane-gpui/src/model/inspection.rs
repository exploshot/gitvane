use std::ops::Range;

use gpui::SharedString;
use shared_errors::Result;
use shared_types::{DiffFile, FileBlame, FileHistoryEntry};

use super::detail::Unavailable;
use super::graph::timestamp_label;
use super::repository::{LoadGate, unavailable_reason};
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectionMode {
    History,
    Blame,
}

impl InspectionMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::History => copy::DETAIL_HISTORY,
            Self::Blame => copy::DETAIL_BLAME,
        }
    }

    pub fn job_label(self) -> &'static str {
        match self {
            Self::History => copy::JOB_LOADING_FILE_HISTORY,
            Self::Blame => copy::JOB_LOADING_BLAME,
        }
    }

    pub fn empty_line(self) -> &'static str {
        match self {
            Self::History => copy::INSPECTION_NO_HISTORY,
            Self::Blame => copy::INSPECTION_NO_LINES,
        }
    }
}

#[derive(Debug, Clone)]
pub enum FileInspection {
    History(Vec<FileHistoryEntry>),
    Blame(FileBlame),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before {
    pub revision: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub sha: String,
    pub parent: Option<String>,
    pub path: String,
}

pub fn preview_files(files: Vec<DiffFile>, path: &str) -> Vec<DiffFile> {
    files
        .into_iter()
        .filter(|file| {
            file.new_path.as_deref() == Some(path) || file.old_path.as_deref() == Some(path)
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionRow {
    pub sha: String,
    pub number: Option<SharedString>,
    pub short: SharedString,
    pub date: SharedString,
    pub summary: SharedString,
    pub content: Option<SharedString>,
    pub before: Option<Before>,
    pub preview: Option<Preview>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionRequest {
    pub generation: u64,
    pub mode: InspectionMode,
    pub path: String,
    pub revision: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InspectionStatus {
    #[default]
    Closed,
    Loading,
    Ready,
    Unavailable(Unavailable),
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectionEffect {
    Stale,
    Applied,
    Unavailable,
    Failed(String),
}

#[derive(Debug, Default)]
pub struct InspectionModel {
    gate: LoadGate,
    mode: Option<InspectionMode>,
    path: SharedString,
    status: InspectionStatus,
    rows: Vec<InspectionRow>,
}

fn short(sha: &str) -> SharedString {
    SharedString::from(super::rebase::short_oid(sha))
}

fn history_row(entry: &FileHistoryEntry) -> Result<InspectionRow> {
    Ok(InspectionRow {
        sha: entry.sha.clone(),
        number: None,
        short: short(&entry.sha),
        date: SharedString::from(timestamp_label(entry.timestamp, entry.offset_minutes)?),
        summary: SharedString::from(entry.summary.clone()),
        content: None,
        before: None,
        preview: Some(Preview {
            sha: entry.sha.clone(),
            parent: entry.parent_sha.clone(),
            path: entry.path.clone(),
        }),
    })
}

fn rows_of(inspection: FileInspection) -> Result<Vec<InspectionRow>> {
    match inspection {
        FileInspection::History(entries) => entries.iter().map(history_row).collect(),
        FileInspection::Blame(blame) => blame
            .lines
            .into_iter()
            .map(|line| {
                let before = line
                    .parent_sha
                    .zip(line.parent_path)
                    .map(|(revision, path)| Before { revision, path });
                Ok(InspectionRow {
                    short: short(&line.sha),
                    sha: line.sha,
                    number: Some(SharedString::from(line.number.to_string())),
                    date: SharedString::from(timestamp_label(line.timestamp, line.offset_minutes)?),
                    summary: SharedString::from(line.summary),
                    content: Some(SharedString::from(line.content)),
                    before,
                    preview: None,
                })
            })
            .collect(),
    }
}

impl InspectionModel {
    pub fn begin(
        &mut self,
        mode: InspectionMode,
        path: String,
        revision: String,
    ) -> InspectionRequest {
        self.mode = Some(mode);
        self.path = SharedString::from(path.clone());
        self.status = InspectionStatus::Loading;
        self.rows.clear();
        InspectionRequest { generation: self.gate.begin(), mode, path, revision }
    }

    pub fn mark_outside_window(&mut self) {
        self.gate.begin();
        self.status = InspectionStatus::Unavailable(Unavailable::OutsideWindow);
        self.rows.clear();
    }

    pub fn close(&mut self) {
        self.gate.begin();
        self.mode = None;
        self.path = SharedString::default();
        self.status = InspectionStatus::Closed;
        self.rows.clear();
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<FileInspection>) -> InspectionEffect {
        if !self.gate.admits(generation) {
            return InspectionEffect::Stale;
        }
        match outcome.and_then(rows_of) {
            Ok(rows) => {
                self.rows = rows;
                self.status = InspectionStatus::Ready;
                InspectionEffect::Applied
            }
            Err(error) => match unavailable_reason(&error) {
                Some(reason) => {
                    self.status = InspectionStatus::Unavailable(Unavailable::Repository(reason));
                    InspectionEffect::Unavailable
                }
                None => {
                    self.status = InspectionStatus::Failed;
                    InspectionEffect::Failed(error.to_string())
                }
            },
        }
    }

    pub fn mode(&self) -> Option<InspectionMode> {
        self.mode
    }

    pub fn path(&self) -> &SharedString {
        &self.path
    }

    pub fn status(&self) -> InspectionStatus {
        self.status
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn row(&self, index: usize) -> Option<&InspectionRow> {
        self.rows.get(index)
    }

    pub fn visible(&self, window: Range<usize>) -> &[InspectionRow] {
        let end = window.end.min(self.rows.len());
        let start = window.start.min(end);
        &self.rows[start..end]
    }
}
