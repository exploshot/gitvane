use std::ops::Range;
use std::rc::Rc;

use gpui::SharedString;
use shared_errors::{Error, Result};
use shared_types::FileHistoryEntry;

use super::detail::Unavailable;
use super::graph::timestamp_label;
use super::repository::{LoadGate, unavailable_reason};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before {
    pub revision: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionRow {
    pub sha: String,
    pub path: String,
    pub short: SharedString,
    pub author: SharedString,
    pub date: SharedString,
    pub summary: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionRequest {
    pub generation: u64,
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

#[derive(Debug, Clone, Default)]
pub struct InspectionModel {
    gate: LoadGate,
    status: InspectionStatus,
    rows: Rc<[InspectionRow]>,
}

fn history_row(entry: &FileHistoryEntry) -> Result<InspectionRow> {
    Ok(InspectionRow {
        sha: entry.sha.clone(),
        path: entry.path.clone(),
        short: SharedString::from(super::rebase::short_oid(&entry.sha)),
        author: SharedString::from(entry.author.clone()),
        date: SharedString::from(timestamp_label(entry.timestamp, entry.offset_minutes)?),
        summary: SharedString::from(entry.summary.clone()),
    })
}

pub(super) fn settle_failure(status: &mut InspectionStatus, error: Error) -> InspectionEffect {
    match unavailable_reason(&error) {
        Some(reason) => {
            *status = InspectionStatus::Unavailable(Unavailable::Repository(reason));
            InspectionEffect::Unavailable
        }
        None => {
            *status = InspectionStatus::Failed;
            InspectionEffect::Failed(error.to_string())
        }
    }
}

impl InspectionModel {
    pub fn begin(&mut self, path: String, revision: String) -> InspectionRequest {
        self.status = InspectionStatus::Loading;
        self.rows = Rc::default();
        InspectionRequest { generation: self.gate.begin(), path, revision }
    }

    pub fn mark_outside_window(&mut self) {
        self.gate.begin();
        self.status = InspectionStatus::Unavailable(Unavailable::OutsideWindow);
        self.rows = Rc::default();
    }

    pub fn close(&mut self) {
        self.gate.begin();
        self.status = InspectionStatus::Closed;
        self.rows = Rc::default();
    }

    pub fn apply(
        &mut self,
        generation: u64,
        outcome: Result<Vec<FileHistoryEntry>>,
    ) -> InspectionEffect {
        if !self.gate.admits(generation) {
            return InspectionEffect::Stale;
        }
        match outcome
            .and_then(|entries| entries.iter().map(history_row).collect::<Result<Vec<_>>>())
        {
            Ok(rows) => {
                self.rows = rows.into();
                self.status = InspectionStatus::Ready;
                InspectionEffect::Applied
            }
            Err(error) => settle_failure(&mut self.status, error),
        }
    }

    pub fn is_open(&self) -> bool {
        self.status != InspectionStatus::Closed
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

    pub fn visible(&self, window: Range<usize>) -> &[InspectionRow] {
        let end = window.end.min(self.rows.len());
        let start = window.start.min(end);
        &self.rows[start..end]
    }
}
