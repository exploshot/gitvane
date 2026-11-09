use std::collections::HashMap;

use chrono::{DateTime, FixedOffset};
use shared_errors::{Error, PreviewSourceUnavailableReason, Result};
use shared_types::durable::{DEFAULT_GRAPH_NODE_LIMIT, DEFAULT_GRAPH_PAGE_SIZE};
use shared_types::{BranchRef, CommitNode, GraphCursor, GraphPage, RefKind, Signature};
use workspace_runtime::graph_rows::GraphRows;

use crate::copy;
use crate::model::{LoadGate, RefRowKind, RefRowView};
use crate::theme;

const SECONDS_PER_MINUTE: i32 = 60;
const SNAPSHOT_RESTART_LIMIT: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRowView {
    pub index: usize,
    pub sha: String,
    pub short: String,
    pub summary: String,
    pub author: String,
    pub date: Option<String>,
    pub refs: Vec<RefRowView>,
    pub matched: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphStatus {
    Loading,
    Empty,
    Complete,
    Limited,
}

impl GraphStatus {
    pub fn line(self) -> &'static str {
        match self {
            Self::Loading => copy::HISTORY_LOADING,
            Self::Empty => copy::HISTORY_EMPTY,
            Self::Complete => copy::HISTORY_COMPLETE,
            Self::Limited => copy::HISTORY_LIMITED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageEffect {
    Stale,
    Applied,
    Restart,
    Unavailable,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequest {
    pub generation: u64,
    pub cursor: Option<GraphCursor>,
    pub limit: u32,
}

#[derive(Debug, Default)]
pub struct GraphModel {
    rows: GraphRows,
    refs: HashMap<String, Vec<RefRowView>>,
    gate: LoadGate,
    fresh: bool,
    loading: bool,
    failed: bool,
    restarts: u32,
}

fn ref_row_view(branch: &BranchRef) -> RefRowView {
    let kind = match branch.kind {
        RefKind::LocalBranch => RefRowKind::LocalBranch,
        RefKind::RemoteBranch => RefRowKind::RemoteBranch,
        RefKind::Tag => RefRowKind::Tag,
    };
    RefRowView {
        id: branch.full_name.clone(),
        kind,
        label: branch.name.clone(),
        current: branch.is_head,
        ahead: branch.ahead,
        behind: branch.behind,
    }
}

fn commit_date(signature: &Signature) -> Option<String> {
    let offset = FixedOffset::east_opt(signature.offset_minutes.checked_mul(SECONDS_PER_MINUTE)?)?;
    let time = DateTime::from_timestamp(signature.timestamp, 0)?;
    Some(time.with_timezone(&offset).format(copy::COMMIT_DATE_FORMAT).to_string())
}

fn matches_query(node: &CommitNode, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || node.summary.to_lowercase().contains(&query)
        || node.author.name.to_lowercase().contains(&query)
        || node.sha.starts_with(&query)
}

fn classify(error: &Error, restarts: &mut u32) -> PageEffect {
    match error {
        Error::GraphCursorExpired { .. } | Error::GraphCursorRejected { .. }
            if *restarts < SNAPSHOT_RESTART_LIMIT =>
        {
            *restarts += 1;
            PageEffect::Restart
        }
        Error::RepositoryNotFound { .. }
        | Error::RepositoryPathUnavailable { .. }
        | Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::PermissionDenied,
            ..
        } => PageEffect::Unavailable,
        _ => PageEffect::Failed(error.to_string()),
    }
}

impl GraphModel {
    pub fn rows(&self) -> &GraphRows {
        &self.rows
    }

    pub fn len(&self) -> usize {
        self.rows.nodes().len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.nodes().is_empty()
    }

    pub fn set_refs(&mut self, branches: &[BranchRef]) {
        self.refs.clear();
        for branch in branches {
            self.refs.entry(branch.target_sha.clone()).or_default().push(ref_row_view(branch));
        }
    }

    pub fn begin_reload(&mut self) -> u64 {
        self.fresh = true;
        self.loading = false;
        self.failed = false;
        self.gate.begin()
    }

    fn node_limit() -> usize {
        DEFAULT_GRAPH_NODE_LIMIT as usize
    }

    fn exhausted(&self) -> bool {
        !self.fresh && (!self.rows.has_more() || self.len() >= Self::node_limit())
    }

    pub fn request(&mut self) -> Option<PageRequest> {
        if self.loading || self.failed || self.exhausted() {
            return None;
        }
        self.loading = true;
        let loaded = if self.fresh { 0 } else { self.len() };
        let remaining = u32::try_from(Self::node_limit() - loaded).ok()?;
        Some(PageRequest {
            generation: self.gate.current(),
            cursor: if self.fresh { None } else { self.rows.cursor().cloned() },
            limit: remaining.min(DEFAULT_GRAPH_PAGE_SIZE),
        })
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<GraphPage>) -> PageEffect {
        if !self.gate.admits(generation) {
            return PageEffect::Stale;
        }
        self.loading = false;
        let appended = outcome.and_then(|page| {
            if self.fresh {
                self.rows = GraphRows::default();
            }
            self.rows.append(page, Self::node_limit())
        });
        match appended {
            Ok(()) => {
                self.fresh = false;
                self.restarts = 0;
                PageEffect::Applied
            }
            Err(error) => {
                let effect = classify(&error, &mut self.restarts);
                self.failed = effect != PageEffect::Restart;
                effect
            }
        }
    }

    pub fn status(&self) -> GraphStatus {
        if self.loading || self.fresh && self.is_empty() {
            GraphStatus::Loading
        } else if self.is_empty() {
            GraphStatus::Empty
        } else if self.rows.has_more() {
            GraphStatus::Limited
        } else {
            GraphStatus::Complete
        }
    }

    pub fn wants_more(&self, window_end: usize) -> bool {
        !self.loading
            && !self.failed
            && !self.exhausted()
            && window_end + theme::COMMIT_PREFETCH_ROWS >= self.len()
    }

    pub fn parents(&self, sha: &str) -> Option<Vec<String>> {
        self.rows.nodes().iter().find(|node| node.sha == sha).map(|node| node.parents.clone())
    }

    pub fn row(&self, index: usize, query: &str) -> Option<CommitRowView> {
        let node = self.rows.nodes().get(index)?;
        Some(CommitRowView {
            index,
            sha: node.sha.clone(),
            short: node.sha.chars().take(theme::SHORT_SHA_LEN).collect(),
            summary: node.summary.clone(),
            author: node.author.name.clone(),
            date: commit_date(&node.author),
            refs: self.refs.get(&node.sha).cloned().unwrap_or_default(),
            matched: matches_query(node, query),
        })
    }
}
