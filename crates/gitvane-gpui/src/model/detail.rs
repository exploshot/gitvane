use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui::SharedString;
use shared_errors::{Error, Result};
use shared_types::{
    CommitNode, DiffFileStats, DiffFileStatus, DiffFileSummary, RepositoryUnavailableReason,
};

use super::blame::BlameModel;
use super::diff::{current_path, path_title};
use super::file_tree::{DetailRow, DirectoryRow, TreePath, tree_rows};
use super::inspection::InspectionModel;
use super::repository::{LoadGate, unavailable_reason};
use super::times::relative_long;
use crate::atoms::AvatarSource;
use crate::copy;
use crate::theme;

const INITIALS_LENGTH: usize = 2;
const BULLET_MARKERS: [&str; 2] = ["- ", "* "];
const CODE_FENCES: [&str; 2] = ["```", "~~~"];
const QUOTE_MARKER: &str = ">";
const TRAILER_SEPARATOR: &str = ": ";
const ORDERED_MARKER_SUFFIX: &str = ". ";

#[derive(Debug, Clone)]
pub struct CommitHeader {
    pub sha: String,
    pub summary: SharedString,
    pub body: Option<SharedString>,
    pub author: SharedString,
    pub initials: SharedString,
    pub picture: Option<AvatarSource>,
    pub committed: SharedString,
    pub parents: Vec<String>,
}

fn is_list_item(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    BULLET_MARKERS.iter().any(|marker| line.starts_with(marker))
        || (digits > 0 && line[digits..].starts_with(ORDERED_MARKER_SUFFIX))
}

fn is_trailer(line: &str) -> bool {
    line.split_once(TRAILER_SEPARATOR).is_some_and(|(key, _)| {
        !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

fn is_prose(line: &str, trailers: bool) -> bool {
    !line.trim().is_empty()
        && !line.starts_with([' ', '\t'])
        && !line.starts_with(QUOTE_MARKER)
        && !is_list_item(line)
        && !(trailers && is_trailer(line))
}

pub fn reflow_message(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut fenced = false;
    let mut joinable = false;
    let lines: Vec<&str> = body.lines().collect();
    let trailer_start =
        lines.iter().rposition(|line| line.trim().is_empty()).map_or(0, |at| at + 1);
    for (index, line) in lines.into_iter().enumerate() {
        let fence = CODE_FENCES.iter().any(|fence| line.trim_start().starts_with(fence));
        let prose = !fenced && !fence && is_prose(line, index >= trailer_start);
        if index > 0 {
            out.push(if prose && joinable { ' ' } else { '\n' });
        }
        out.push_str(if prose { line.trim_end() } else { line });
        joinable = prose;
        fenced ^= fence;
    }
    out
}

pub fn trimmed_body(node: &CommitNode) -> Option<SharedString> {
    node.body
        .as_deref()
        .map(str::trim)
        .filter(|body| !body.is_empty())
        .map(|body| SharedString::from(reflow_message(body)))
}

pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let letters: String = match words.as_slice() {
        [] => copy::ANONYMOUS_INITIALS.to_owned(),
        [only] => only.chars().take(INITIALS_LENGTH).collect(),
        [first, .., last] => first.chars().take(1).chain(last.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

impl CommitHeader {
    pub fn new(node: &CommitNode, now_seconds: i64) -> Self {
        Self {
            sha: node.sha.clone(),
            summary: SharedString::from(node.summary.clone()),
            body: trimmed_body(node),
            author: SharedString::from(node.author.name.clone()),
            initials: SharedString::from(initials(&node.author.name)),
            picture: None,
            committed: SharedString::from(copy::detail_committed(&relative_long(
                now_seconds,
                node.author.timestamp,
            ))),
            parents: node.parents.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineCounts {
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatCells {
    pub additions: usize,
    pub deletions: usize,
}

impl LineCounts {
    pub fn saturating(additions: i64, deletions: i64) -> Self {
        let clamp = |value: i64| value.clamp(0, i64::from(u32::MAX)) as u32;
        Self { additions: clamp(additions), deletions: clamp(deletions) }
    }

    pub fn cells(self) -> StatCells {
        let total = u64::from(self.additions) + u64::from(self.deletions);
        if total == 0 {
            return StatCells { additions: 0, deletions: 0 };
        }
        let cells = theme::STAT_BAR_CELLS as u64;
        let proportional = (u64::from(self.additions) * cells + total / 2) / total;
        let additions = proportional
            .max(u64::from(self.additions > 0))
            .min(cells - u64::from(self.deletions > 0)) as usize;
        StatCells { additions, deletions: theme::STAT_BAR_CELLS - additions }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileStats {
    #[default]
    Pending,
    Ready(LineCounts),
    Binary,
    Unavailable,
    Absent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusCode {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    Conflicted,
}

impl StatusCode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Added => copy::STATUS_ADDED,
            Self::Modified => copy::STATUS_MODIFIED,
            Self::Deleted => copy::STATUS_DELETED,
            Self::Renamed => copy::STATUS_RENAMED,
            Self::Copied => copy::COMMIT_CARD_COPIED,
            Self::Untracked => copy::GROUP_UNTRACKED,
            Self::Conflicted => copy::STATUS_CONFLICTED,
        }
    }

    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => copy::STATUS_LETTER_ADDED,
            Self::Modified => copy::STATUS_LETTER_MODIFIED,
            Self::Deleted => copy::STATUS_LETTER_DELETED,
            Self::Renamed => copy::STATUS_LETTER_RENAMED,
            Self::Copied => copy::STATUS_LETTER_COPIED,
            Self::Untracked => copy::STATUS_LETTER_UNTRACKED,
            Self::Conflicted => copy::STATUS_LETTER_CONFLICTED,
        }
    }
}

impl From<DiffFileStatus> for StatusCode {
    fn from(status: DiffFileStatus) -> Self {
        match status {
            DiffFileStatus::Added => Self::Added,
            DiffFileStatus::Modified | DiffFileStatus::TypeChanged => Self::Modified,
            DiffFileStatus::Deleted => Self::Deleted,
            DiffFileStatus::Renamed => Self::Renamed,
            DiffFileStatus::Copied => Self::Copied,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatsTruncation {
    pub shown: u32,
    pub total: u32,
}

pub(super) fn merge_stats(
    files: &mut [FileEntry],
    stats: &[DiffFileStats],
) -> Option<StatsTruncation> {
    let by_path = stats_by_path(stats);
    for file in files {
        if let Some(stat) = by_path.get(file.path.as_ref()) {
            file.stats = stat.0;
            file.stats_reason = stat.1.clone();
        }
    }
    stats.iter().find_map(|stat| match stat {
        DiffFileStats::Truncated { shown, total } => {
            Some(StatsTruncation { shown: *shown, total: *total })
        }
        _ => None,
    })
}

pub(super) fn changed_paths(files: &[FileEntry]) -> Vec<String> {
    files
        .iter()
        .filter(|file| file.status != StatusCode::Deleted)
        .map(|file| file.path.to_string())
        .collect()
}

pub fn stats_by_path(stats: &[DiffFileStats]) -> HashMap<&str, (FileStats, Option<SharedString>)> {
    stats
        .iter()
        .filter_map(|stat| match stat {
            DiffFileStats::Ready { path, binary: true, .. } => {
                Some((path.as_str(), (FileStats::Binary, None)))
            }
            DiffFileStats::Ready { path, additions, deletions, .. } => Some((
                path.as_str(),
                (
                    FileStats::Ready(LineCounts { additions: *additions, deletions: *deletions }),
                    None,
                ),
            )),
            DiffFileStats::Unavailable { path, reason } => Some((
                path.as_str(),
                (FileStats::Unavailable, Some(SharedString::from(reason.clone()))),
            )),
            DiffFileStats::Truncated { .. } => None,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub title: SharedString,
    pub path: SharedString,
    pub status: StatusCode,
    pub stats: FileStats,
    pub stats_reason: Option<SharedString>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    Commit,
    OutsideWindow,
    Repository(RepositoryUnavailableReason),
}

impl Unavailable {
    pub fn line(self) -> &'static str {
        match self {
            Self::Commit => copy::DETAIL_COMMIT_MISSING,
            Self::OutsideWindow => copy::DETAIL_OUTSIDE_WINDOW,
            Self::Repository(_) => copy::REPOSITORY_UNAVAILABLE,
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::Commit => copy::DETAIL_COMMIT_MISSING_LINE,
            Self::OutsideWindow => copy::DETAIL_OUTSIDE_WINDOW_LINE,
            Self::Repository(reason) => super::repository::unavailable_line(reason),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DetailStatus {
    #[default]
    Idle,
    Loading,
    Ready,
    Unavailable(Unavailable),
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailEffect {
    Stale,
    Applied,
    Unavailable(Unavailable),
    Failed(String),
}

#[derive(Debug, Default)]
pub struct DetailModel {
    gate: LoadGate,
    status: DetailStatus,
    header: Option<CommitHeader>,
    missing: Option<String>,
    copied: Option<String>,
    files: Vec<FileEntry>,
    paths: Vec<TreePath>,
    selected: Option<usize>,
    cursor: Option<usize>,
    truncation: Option<StatsTruncation>,
    inspection: InspectionModel,
    blame: BlameModel,
    tree: bool,
    collapsed: HashSet<String>,
    rows: Vec<DetailRow>,
}

pub(super) fn entry(file: &DiffFileSummary) -> FileEntry {
    FileEntry {
        title: SharedString::from(path_title(&file.old_path, &file.new_path)),
        path: SharedString::from(current_path(&file.old_path, &file.new_path)),
        status: StatusCode::from(file.status),
        stats: FileStats::Pending,
        stats_reason: None,
    }
}

fn file_path(file: &DiffFileSummary) -> Result<TreePath> {
    let path = file
        .new_path
        .as_deref()
        .or(file.old_path.as_deref())
        .ok_or_else(|| Error::Validation { reason: copy::DETAIL_PATH_MISSING.to_owned() })?;
    TreePath::parse(path)
}

impl DetailModel {
    pub fn begin(&mut self, header: CommitHeader) -> u64 {
        self.status = DetailStatus::Loading;
        self.header = Some(header);
        self.missing = None;
        self.copied = None;
        self.clear_files();
        self.gate.begin()
    }

    pub fn mark_commit_missing(&mut self, sha: &str) {
        self.clear(DetailStatus::Unavailable(Unavailable::Commit));
        self.missing = Some(sha.to_owned());
    }

    pub fn missing_sha(&self) -> Option<&str> {
        self.missing.as_deref()
    }

    pub fn mark_clock_failed(&mut self) {
        self.clear(DetailStatus::Failed);
    }

    pub fn mark_copied(&mut self, sha: &str) {
        self.copied = Some(sha.to_owned());
    }

    pub fn copied(&self) -> Option<&str> {
        self.copied.as_deref()
    }

    pub fn reset(&mut self) {
        self.clear(DetailStatus::Idle);
    }

    fn clear(&mut self, status: DetailStatus) {
        self.gate.begin();
        self.status = status;
        self.header = None;
        self.missing = None;
        self.copied = None;
        self.clear_files();
    }

    fn clear_files(&mut self) {
        self.files.clear();
        self.paths.clear();
        self.selected = None;
        self.cursor = None;
        self.truncation = None;
        self.collapsed.clear();
        self.rows.clear();
        self.inspection.close();
        self.blame.disable();
    }

    pub fn apply(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFileSummary>>,
    ) -> DetailEffect {
        if !self.gate.admits(generation) {
            return DetailEffect::Stale;
        }
        match outcome {
            Ok(files) => {
                let paths: Result<Vec<TreePath>> = files.iter().map(file_path).collect();
                let paths = match paths {
                    Ok(paths) => paths,
                    Err(error) => {
                        self.status = DetailStatus::Failed;
                        return DetailEffect::Failed(error.to_string());
                    }
                };
                self.files = files.iter().map(entry).collect();
                self.paths = paths;
                self.status = DetailStatus::Ready;
                self.rebuild_rows();
                DetailEffect::Applied
            }
            Err(error) => match unavailable_reason(&error) {
                Some(reason) => {
                    let unavailable = Unavailable::Repository(reason);
                    self.status = DetailStatus::Unavailable(unavailable);
                    DetailEffect::Unavailable(unavailable)
                }
                None => {
                    self.status = DetailStatus::Failed;
                    DetailEffect::Failed(error.to_string())
                }
            },
        }
    }

    pub fn apply_stats(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFileStats>>,
    ) -> DetailEffect {
        if !self.gate.admits(generation) || self.status != DetailStatus::Ready {
            return DetailEffect::Stale;
        }
        match outcome {
            Ok(stats) => {
                self.truncation = merge_stats(&mut self.files, &stats);
                DetailEffect::Applied
            }
            Err(error) => DetailEffect::Failed(error.to_string()),
        }
    }

    pub fn is_ready_for(&self, generation: u64) -> bool {
        self.gate.admits(generation) && self.status == DetailStatus::Ready
    }

    pub fn changed_paths(&self) -> Vec<String> {
        changed_paths(&self.files)
    }

    pub fn selected_path(&self) -> Option<&str> {
        self.paths.get(self.selected?).map(TreePath::as_str)
    }

    pub fn truncation(&self) -> Option<StatsTruncation> {
        self.truncation
    }

    pub fn inspection(&self) -> &InspectionModel {
        &self.inspection
    }

    pub fn inspection_mut(&mut self) -> &mut InspectionModel {
        &mut self.inspection
    }

    pub fn blame(&self) -> &BlameModel {
        &self.blame
    }

    pub fn blame_mut(&mut self) -> &mut BlameModel {
        &mut self.blame
    }

    pub fn status(&self) -> DetailStatus {
        self.status
    }

    pub fn header(&self) -> Option<&CommitHeader> {
        self.header.as_ref()
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn totals(&self) -> Option<LineCounts> {
        self.files.iter().try_fold(LineCounts::default(), |sum, file| match file.stats {
            FileStats::Ready(counts) => Some(LineCounts {
                additions: sum.additions.saturating_add(counts.additions),
                deletions: sum.deletions.saturating_add(counts.deletions),
            }),
            FileStats::Binary => Some(sum),
            FileStats::Pending | FileStats::Unavailable | FileStats::Absent => None,
        })
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn select(&mut self, index: usize) -> Option<&FileEntry> {
        let file = self.files.get(index)?;
        self.selected = Some(index);
        self.cursor = None;
        Some(file)
    }

    pub fn file(&self, index: usize) -> Option<&FileEntry> {
        self.files.get(index)
    }

    pub fn is_tree(&self) -> bool {
        self.tree
    }

    pub fn toggle_tree(&mut self) {
        self.tree = !self.tree;
        self.cursor = None;
        self.rebuild_rows();
    }

    pub fn cursor(&self) -> Option<usize> {
        if self.cursor.is_some() {
            return self.cursor;
        }
        let selected = self.selected?;
        if !self.tree {
            return Some(selected);
        }
        self.rows
            .iter()
            .position(|row| matches!(row, DetailRow::File { index, .. } if *index == selected))
    }

    pub fn row(&self, position: usize) -> Option<DetailRow> {
        self.visible_rows(position..position + 1).pop()
    }

    pub fn set_cursor(&mut self, position: usize) {
        self.cursor = Some(position);
    }

    pub fn fold_cursor(&mut self, collapsed: bool) -> bool {
        let Some(DetailRow::Directory(DirectoryRow { path, collapsed: current, .. })) =
            self.cursor().and_then(|position| self.row(position))
        else {
            return false;
        };
        if current == collapsed {
            return false;
        }
        self.toggle_directory(&path);
        true
    }

    pub fn toggle_directory(&mut self, path: &str) {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_owned());
        }
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        self.rows = if self.tree { tree_rows(&self.paths, &self.collapsed) } else { Vec::new() };
    }

    pub fn row_count(&self) -> usize {
        if self.tree { self.rows.len() } else { self.files.len() }
    }

    pub fn visible_rows(&self, window: Range<usize>) -> Vec<DetailRow> {
        let end = window.end.min(self.row_count());
        let start = window.start.min(end);
        if self.tree {
            return self.rows[start..end].to_vec();
        }
        self.files[start..end]
            .iter()
            .enumerate()
            .map(|(offset, file)| DetailRow::File {
                index: start + offset,
                depth: 0,
                label: file.title.clone(),
            })
            .collect()
    }
}
