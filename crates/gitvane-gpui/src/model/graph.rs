use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use workspace_runtime::commit_query::CommitQuery;

use chrono::{DateTime, FixedOffset};
use gpui::SharedString;
use shared_errors::{Error, Result};
use shared_types::durable::{DEFAULT_GRAPH_NODE_LIMIT, DEFAULT_GRAPH_PAGE_SIZE};
use shared_types::{
    BranchRef, CommitMark, CommitNode, CommitRange, GraphCursor, GraphHoverLineage, GraphPage,
    GraphSeedFilter, Signature, Worktree,
};
use workspace_runtime::graph_rows::{GraphRows, RailLevel, RailSegment, RailStyle, RowRail};
use workspace_runtime::history_reveal::page_from_range;

use crate::atoms::AvatarSource;
use crate::copy;
use crate::jobs::{JobOutcome, SUPERSEDED_RETRY_LIMIT, is_scheduler_shutdown, is_superseded};
use crate::model::{
    BranchCardView, DisplayRail, GraphHover, GraphRefView, LoadGate, PickCommit, PrimaryRef,
    RefView, WorktreeReadout, WorktreeRowView, initials, near_end, pass_through, short_oid,
    tracker_index,
};
use crate::theme;

use super::person_picture::email_picture;
use providers::avatar::AvatarOrigin;

const SECONDS_PER_MINUTE: i32 = 60;
const FIRST_PAGE_ROWS: u32 = 500;
const BACKWARD_SHRINK_LIMIT: u32 = 12;

pub fn row_scroll_offset_px(row: usize) -> f32 {
    row as f32 * theme::sized(theme::COMMIT_ROW_HEIGHT_PX)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRowView {
    pub index: usize,
    pub sha: Rc<str>,
    pub parents: Rc<[String]>,
    pub short: String,
    pub summary: String,
    pub conflicted: bool,
    pub working_copies: Vec<String>,
    pub author: String,
    pub initials: SharedString,
    pub picture: Option<AvatarSource>,
    pub timestamp: i64,
    pub refs: Vec<GraphRefView>,
    pub unlinked_worktrees: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphRowKey {
    Commit(String),
    Worktree(String),
}

impl GraphRowKey {
    pub fn id(&self) -> &str {
        match self {
            Self::Commit(id) | Self::Worktree(id) => id,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum GraphRow {
    Commit(Rc<CommitRowView>, DisplayRail),
    Wip { worktree: WorktreeRowView, rail: DisplayRail, anchor: Option<usize> },
}

#[derive(Debug)]
struct CachedWindow {
    range: Range<usize>,
    rows: Vec<(Rc<CommitRowView>, RowRail)>,
}

#[derive(Debug, Clone, Copy)]
struct WipSlot {
    ordinal: usize,
    wip: usize,
    anchor: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
enum Placed {
    Wip(usize),
    Commit(usize),
}

fn place(slots: &[WipSlot], display: usize) -> Placed {
    let mut before = 0;
    for (position, slot) in slots.iter().enumerate() {
        let at = slot.ordinal + position;
        if display == at {
            return Placed::Wip(position);
        }
        if display < at {
            break;
        }
        before = position + 1;
    }
    Placed::Commit(display - before)
}

fn lane_segment(lane: usize, anchor: usize, from: RailLevel, to: RailLevel) -> RailSegment {
    RailSegment {
        style: RailStyle::Pending,
        from_lane: lane,
        to_lane: lane,
        from,
        to,
        child_lane: lane,
        color_lane: lane,
        child_row: anchor,
        parent_row: anchor,
        parent_lane: lane,
    }
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum GraphStatus {
        Loading => (None,),
        Empty => (Some(copy::COMMON_NO_COMMITS_YET.as_str()),),
        Complete => (None,),
        Limited => (None,),
        Failed => (None,),
    }
    line: Option<&'static str> = 0;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageEffect {
    Stale,
    Applied,
    Prepended,
    Restart,
    Retry { before: bool },
    Abandoned,
    Stopped,
    Unavailable(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequest {
    pub generation: u64,
    pub cursor: Option<GraphCursor>,
    pub limit: u32,
    pub pinned_sha: Option<String>,
    pub seed_filter: Option<GraphSeedFilter>,
}

#[derive(Debug)]
struct MatchCount {
    query: String,
    first: usize,
    end: usize,
    indices: Rc<VecDeque<usize>>,
}

#[derive(Debug)]
struct Staged {
    rows: GraphRows,
    dates: VecDeque<String>,
    target: usize,
}

impl Staged {
    fn settled(&self, limit: usize) -> bool {
        let len = self.rows.nodes().len();
        !self.rows.has_more() || len >= limit || len >= self.target
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewReconcile {
    pub moved: bool,
    pub cleared: bool,
    pub filter_dropped: bool,
}

type BranchColor = (bool, Rc<str>, usize);

#[derive(Debug, Default)]
pub struct GraphModel {
    colors: VecDeque<Option<BranchColor>>,
    pending_colors: HashMap<String, BranchColor>,
    labels: HashMap<String, BranchColor>,
    staged: Option<Staged>,
    match_count: RefCell<Option<MatchCount>>,
    row_cache: RefCell<HashMap<String, Rc<CommitRowView>>>,
    window_cache: RefCell<Option<CachedWindow>>,
    rows: GraphRows,
    dates: VecDeque<String>,
    refs: HashMap<String, Vec<GraphRefView>>,
    marks: HashMap<String, CommitMark>,
    initials: RefCell<HashMap<String, SharedString>>,
    picture_origin: Option<AvatarOrigin>,
    picture_gate: LoadGate,
    email_logins: HashMap<String, String>,
    pictures: RefCell<HashMap<String, Option<AvatarSource>>>,
    pinned_ref: Option<String>,
    pinned_sha: Option<String>,
    hidden_refs: Vec<String>,
    solo_ref: Option<String>,
    wip: Vec<WorktreeRowView>,
    worktree_heads: HashMap<String, Vec<String>>,
    gate: LoadGate,
    fresh: bool,
    previewing: bool,
    loading: bool,
    failed: bool,
    backward: Option<usize>,
    backward_shrink: u32,
    fresh_origin: usize,
    restarts: u32,
    reload_pending: bool,
    retired: Option<(GraphRows, VecDeque<String>)>,
}

pub(super) fn timestamp_label(timestamp: i64, offset_minutes: i32) -> Result<String> {
    let invalid = || Error::Validation { reason: copy::HISTORY_INVALID_COMMIT_DATE.to_owned() };
    let seconds = offset_minutes.checked_mul(SECONDS_PER_MINUTE).ok_or_else(invalid)?;
    let offset = FixedOffset::east_opt(seconds).ok_or_else(invalid)?;
    let time = DateTime::from_timestamp(timestamp, 0).ok_or_else(invalid)?;
    Ok(time.with_timezone(&offset).format(copy::COMMIT_DATE_FORMAT.as_str()).to_string())
}

fn commit_date(signature: &Signature) -> Result<String> {
    timestamp_label(signature.timestamp, signature.offset_minutes)
}

fn classify(error: &Error, restarts: &mut u32, before: bool) -> PageEffect {
    match error {
        Error::GraphCursorExpired { .. } | Error::GraphCursorRejected { .. }
            if *restarts < SUPERSEDED_RETRY_LIMIT =>
        {
            *restarts += 1;
            PageEffect::Restart
        }
        _ if error.is_repository_unavailable() => PageEffect::Unavailable(error.to_string()),
        _ if is_scheduler_shutdown(error) => {
            *restarts = 0;
            PageEffect::Stopped
        }
        _ if is_superseded(error) && *restarts < SUPERSEDED_RETRY_LIMIT => {
            *restarts += 1;
            PageEffect::Retry { before }
        }
        _ if is_superseded(error) => {
            *restarts = 0;
            PageEffect::Abandoned
        }
        _ => PageEffect::Failed(error.to_string()),
    }
}

impl GraphModel {
    fn recolor(&mut self) {
        let mut labels = HashMap::new();
        for (sha, refs) in &self.refs {
            let owner = refs
                .iter()
                .filter(|entry| {
                    !self.hidden_refs.contains(&entry.id)
                        && self.solo_ref.as_ref().is_none_or(|solo| solo == &entry.id)
                })
                .filter_map(|entry| {
                    let index = entry.color?;
                    Some((index != theme::TRUNK_COLOR, theme::branch_name(&entry.id).into(), index))
                })
                .min();
            if let Some(owner) = owner {
                labels.insert(sha.clone(), owner);
            }
        }
        if self.labels == labels {
            return;
        }
        self.labels = labels;
        self.color_loaded(true);
    }

    fn color_loaded(&mut self, reset: bool) {
        if reset {
            self.colors.clear();
            self.pending_colors.clear();
        }
        self.colors.resize(self.rows.nodes().len(), None);
        let pending = std::mem::take(&mut self.pending_colors);
        let mut seeds: Vec<_> = self.labels.iter().chain(pending.iter()).collect();
        seeds.sort_unstable_by(|left, right| left.1.cmp(right.1));
        for (seed, owner) in seeds {
            let mut sha = seed.as_str();
            while self.labels.get(sha).is_none_or(|label| label == owner) {
                let Some(row) = self.rows.index_of(sha) else {
                    self.pending_colors.entry(sha.to_owned()).or_insert_with(|| owner.clone());
                    break;
                };
                if self.colors[row].as_ref().is_some_and(|painted| painted <= owner) {
                    break;
                }
                self.colors[row] = Some(owner.clone());
                let Some(parent) = self.rows.nodes()[row].parents.first() else {
                    break;
                };
                sha = parent;
            }
        }
    }

    pub fn lane_count(&self) -> usize {
        self.rows.lane_count()
    }

    pub fn hover_for(&self, sha: &str, mode: GraphHoverLineage) -> Option<GraphHover> {
        let lineage = self.rows.lineage_rows(sha, mode)?;
        let target = self.rows.index_of(sha)?;
        Some(GraphHover::new(sha.to_owned(), target, lineage, mode))
    }

    pub fn len(&self) -> usize {
        self.rows.nodes().len()
    }

    pub fn loaded_count(&self) -> Result<u32> {
        u32::try_from(self.len())
            .map_err(|_| Error::Validation { reason: copy::HISTORY_PAGE_TOO_LARGE.to_owned() })
    }

    pub fn history_job_outcome(&self, query: &str) -> Option<JobOutcome> {
        if self.status() == GraphStatus::Failed {
            Some(JobOutcome::Failed)
        } else if self.reload_pending() {
            Some(JobOutcome::Cancelled)
        } else if self.in_flight() {
            None
        } else if self.status() == GraphStatus::Limited && !query.trim().is_empty() {
            Some(JobOutcome::Warning(copy::HISTORY_SEARCH_LOADED_ONLY.into()))
        } else {
            Some(JobOutcome::Finished)
        }
    }

    pub fn in_flight(&self) -> bool {
        self.loading || self.staged.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.nodes().is_empty()
    }

    pub fn set_worktrees(&mut self, repository: &Path, worktrees: &[Worktree]) {
        self.drop_row_views();
        for row in self.refs.values_mut().flatten() {
            row.occupy(repository, worktrees);
        }
        self.worktree_heads.clear();
        for tree in worktrees.iter().filter(|tree| Path::new(&tree.path) != repository) {
            if let Some(head) = &tree.head_oid {
                self.worktree_heads.entry(head.clone()).or_default().push(tree.path.clone());
            }
        }
    }

    pub fn set_wip(&mut self, wip: Vec<WorktreeRowView>) {
        self.wip = wip;
    }

    pub fn display_len(&self) -> usize {
        self.len() + self.slots().len()
    }

    pub fn set_refs(
        &mut self,
        branches: &[BranchRef],
        uncounted: &HashSet<String>,
        trunk: Option<&str>,
    ) -> ViewReconcile {
        self.drop_row_views();
        self.refs.clear();
        let trackers = tracker_index(branches, uncounted);
        for branch in branches {
            let view = GraphRefView::of(branch, &trackers, trunk);
            self.refs.entry(branch.target_sha.clone()).or_default().push(view);
        }
        for refs in self.refs.values_mut() {
            refs.sort_by_key(|view| (!view.current(), view.color != Some(theme::TRUNK_COLOR)));
        }
        self.match_count.take();
        self.reconcile(branches)
    }

    pub fn reconcile(&mut self, branches: &[BranchRef]) -> ViewReconcile {
        let cleared = self
            .pinned_ref
            .as_ref()
            .is_some_and(|pinned| !branches.iter().any(|branch| &branch.full_name == pinned));
        if cleared {
            self.pinned_ref = None;
        }
        let filter_dropped = self.reconcile_filter(branches);
        ViewReconcile { moved: self.resolve_pin(branches), cleared, filter_dropped }
    }

    pub fn pin(&mut self, pinned_ref: Option<String>, branches: &[BranchRef]) -> bool {
        self.pinned_ref = pinned_ref;
        self.resolve_pin(branches)
    }

    pub fn pinned_ref(&self) -> Option<&str> {
        self.pinned_ref.as_deref()
    }

    pub fn pinned_sha(&self) -> Option<&str> {
        self.pinned_sha.as_deref()
    }

    pub fn primary_ref(&self, sha: &str) -> Option<PrimaryRef> {
        self.refs
            .get(sha)
            .and_then(|refs| refs.first())
            .map(|primary| PrimaryRef { view: self.ref_view(&primary.id), id: primary.id.clone() })
    }

    pub fn ref_view(&self, name: &str) -> RefView {
        RefView {
            pinned: self.pinned_ref() == Some(name),
            hidden: self.hidden_refs.iter().any(|hidden| hidden == name),
            solo: self.solo_ref.as_deref() == Some(name),
        }
    }

    pub fn seed_filter(&self) -> Option<GraphSeedFilter> {
        (!self.hidden_refs.is_empty() || self.solo_ref.is_some()).then(|| GraphSeedFilter {
            hidden_refs: self.hidden_refs.clone(),
            solo_ref: self.solo_ref.clone(),
        })
    }

    pub fn set_seed_filter(&mut self, filter: Option<GraphSeedFilter>) -> bool {
        let before = self.seed_filter();
        self.hidden_refs.clear();
        self.solo_ref = None;
        if let Some(filter) = filter {
            self.hidden_refs = filter.hidden_refs;
            self.hidden_refs.sort();
            self.hidden_refs.dedup();
            self.solo_ref = filter.solo_ref;
        }
        self.recolor();
        before != self.seed_filter()
    }

    pub fn toggle_hidden(&mut self, name: &str) {
        match self.hidden_refs.iter().position(|hidden| hidden == name) {
            Some(index) => {
                self.hidden_refs.remove(index);
            }
            None => {
                self.hidden_refs.push(name.to_owned());
                self.hidden_refs.sort();
            }
        }
        self.solo_ref = None;
        self.recolor();
    }

    pub fn toggle_solo(&mut self, name: &str) {
        self.solo_ref = (self.solo_ref.as_deref() != Some(name)).then(|| name.to_owned());
        self.recolor();
    }

    fn reconcile_filter(&mut self, branches: &[BranchRef]) -> bool {
        let before = self.seed_filter();
        let exists = |name: &str| branches.iter().any(|branch| branch.full_name == name);
        self.hidden_refs.retain(|hidden| exists(hidden));
        if self.solo_ref.as_deref().is_some_and(|solo| !exists(solo)) {
            self.solo_ref = None;
        }
        self.recolor();
        before != self.seed_filter()
    }

    fn resolve_pin(&mut self, branches: &[BranchRef]) -> bool {
        let resolved = self.pinned_ref.as_ref().and_then(|pinned| {
            branches
                .iter()
                .find(|branch| &branch.full_name == pinned)
                .map(|branch| branch.target_sha.clone())
        });
        let moved = resolved != self.pinned_sha;
        self.pinned_sha = resolved;
        moved
    }

    pub fn reload_pending(&self) -> bool {
        self.reload_pending
    }

    pub fn staging(&self) -> bool {
        self.staged.is_some()
    }

    pub fn begin_reload(&mut self) -> u64 {
        self.staged = (!self.is_empty()).then(|| Staged {
            rows: GraphRows::default(),
            dates: VecDeque::new(),
            target: self.len(),
        });
        self.fresh = true;
        self.loading = false;
        self.failed = false;
        self.reload_pending = false;
        self.backward = None;
        self.backward_shrink = 0;
        self.fresh_origin = 0;
        self.gate.begin()
    }

    pub fn show_window(&mut self, range: CommitRange) -> PageEffect {
        let validated = usize::try_from(range.start)
            .map_err(|_| Error::Validation { reason: copy::HISTORY_PAGE_TOO_LARGE.to_owned() })
            .and_then(|origin| {
                let page = page_from_range(range)?;
                page.nodes.iter().try_for_each(|node| commit_date(&node.author).map(drop))?;
                Ok((origin, page))
            });
        let (origin, page) = match validated {
            Ok(validated) => validated,
            Err(error) => return classify(&error, &mut self.restarts, false),
        };
        let generation = self.begin_reload();
        self.window_cache.get_mut().take();
        self.staged = None;
        self.retired = Some((std::mem::take(&mut self.rows), std::mem::take(&mut self.dates)));
        self.match_count.take();
        self.fresh_origin = origin;
        self.apply(generation, Ok(page))
    }

    pub fn take_retired(&mut self) -> Option<(GraphRows, VecDeque<String>)> {
        self.retired.take()
    }

    pub fn origin(&self) -> usize {
        self.rows.origin()
    }

    pub fn snapshot(&self) -> Option<&str> {
        if self.previewing { None } else { self.rows.snapshot() }
    }

    pub fn show_preview(&mut self, mut page: GraphPage) -> Result<bool> {
        if !self.is_empty() || self.failed || page.nodes.is_empty() {
            return Ok(false);
        }
        let dates =
            page.nodes.iter().map(|node| commit_date(&node.author)).collect::<Result<Vec<_>>>()?;
        let mut rows = GraphRows::starting_at(0);
        self.take_marks(&mut page);
        rows.append(page, Self::node_limit())?;
        self.window_cache.get_mut().take();
        self.rows = rows;
        self.color_loaded(true);
        self.dates = dates.into();
        self.match_count.take();
        self.previewing = true;
        Ok(true)
    }

    fn node_limit() -> usize {
        DEFAULT_GRAPH_NODE_LIMIT as usize
    }

    pub fn history_ended(&self) -> bool {
        self.failed || self.exhausted()
    }

    fn exhausted(&self) -> bool {
        !self.fresh && (!self.rows.has_more() || self.len() >= Self::node_limit())
    }

    pub fn request(&mut self) -> Result<Option<PageRequest>> {
        if self.loading || self.failed || self.reload_pending || self.exhausted() {
            return Ok(None);
        }
        let (loaded, cursor) = match &self.staged {
            Some(staged) => (staged.rows.nodes().len(), staged.rows.cursor().cloned()),
            None if self.fresh => (0, None),
            None => (self.len(), self.rows.cursor().cloned()),
        };
        let remaining = u32::try_from(Self::node_limit().saturating_sub(loaded))
            .map_err(|_| Error::Validation { reason: copy::HISTORY_PAGE_TOO_LARGE.to_owned() })?;
        let page_size = if loaded == 0 && self.staged.is_none() {
            FIRST_PAGE_ROWS
        } else {
            DEFAULT_GRAPH_PAGE_SIZE
        };
        self.loading = true;
        Ok(Some(PageRequest {
            generation: self.gate.current(),
            cursor,
            limit: remaining.min(page_size),
            pinned_sha: self.pinned_sha.clone(),
            seed_filter: self.seed_filter(),
        }))
    }

    fn can_page_before(&self) -> bool {
        !self.loading
            && !self.failed
            && !self.reload_pending
            && !self.fresh
            && self.rows.origin() > 0
            && self.len() < Self::node_limit()
    }

    pub fn request_before(&mut self) -> Result<Option<PageRequest>> {
        if !self.can_page_before() {
            return Ok(None);
        }
        let sized = (DEFAULT_GRAPH_PAGE_SIZE as usize >> self.backward_shrink).max(1);
        let count = self.rows.origin().min(sized);
        let snapshot = self
            .rows
            .snapshot()
            .ok_or_else(|| Error::Validation { reason: copy::HISTORY_NOT_LOADED.to_owned() })?;
        let limit = u32::try_from(count)
            .map_err(|_| Error::Validation { reason: copy::HISTORY_PAGE_TOO_LARGE.to_owned() })?;
        let cursor = GraphCursor {
            snapshot_id: snapshot.to_owned(),
            position: (self.rows.origin() - count).to_string(),
        };
        self.loading = true;
        self.backward = Some(count);
        Ok(Some(PageRequest {
            generation: self.gate.current(),
            cursor: Some(cursor),
            limit,
            pinned_sha: self.pinned_sha.clone(),
            seed_filter: self.seed_filter(),
        }))
    }

    pub fn wants_before(&self, scrolled_rows: usize, viewport_rows: usize, query: &str) -> bool {
        let near_top = scrolled_rows <= theme::COMMIT_PREFETCH_VIEWPORTS * viewport_rows;
        self.can_page_before() && (near_top || !query.trim().is_empty())
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<GraphPage>) -> PageEffect {
        if !self.gate.admits(generation) {
            return PageEffect::Stale;
        }
        self.loading = false;
        self.window_cache.get_mut().take();
        let prepending = self.backward.take();
        let appended = outcome.and_then(|mut page| {
            self.take_marks(&mut page);
            let dates = page
                .nodes
                .iter()
                .map(|node| commit_date(&node.author))
                .collect::<Result<Vec<_>>>()?;
            if let Some(requested) = prepending {
                if page.nodes.len() < requested {
                    self.backward_shrink = (self.backward_shrink + 1).min(BACKWARD_SHRINK_LIMIT);
                    return Ok(PageEffect::Prepended);
                }
                let count = page.nodes.len();
                self.rows.prepend(page, Self::node_limit())?;
                for _ in 0..count {
                    self.colors.push_front(None);
                }
                self.color_loaded(false);
                for date in dates.into_iter().rev() {
                    self.dates.push_front(date);
                }
                self.backward_shrink = 0;
                return Ok(PageEffect::Prepended);
            }
            self.absorb(page, dates)?;
            Ok(PageEffect::Applied)
        });
        match appended {
            Ok(effect) => {
                self.fresh = self.staged.is_some();
                self.restarts = 0;
                effect
            }
            Err(error) => {
                let effect = classify(&error, &mut self.restarts, prepending.is_some());
                self.failed = matches!(effect, PageEffect::Failed(_) | PageEffect::Unavailable(_));
                if matches!(effect, PageEffect::Abandoned | PageEffect::Stopped) {
                    self.staged = None;
                    self.reload_pending = true;
                }
                effect
            }
        }
    }

    fn absorb(&mut self, page: GraphPage, dates: Vec<String>) -> Result<()> {
        let previewing = std::mem::take(&mut self.previewing);
        let Some(mut staged) = self.staged.take() else {
            if self.fresh || previewing {
                let mut rows = GraphRows::starting_at(self.fresh_origin);
                rows.append(page, Self::node_limit())?;
                self.rows = rows;
                self.color_loaded(true);
                self.dates = dates.into();
                self.match_count.take();
                return Ok(());
            }
            self.rows.append(page, Self::node_limit())?;
            self.color_loaded(false);
            self.dates.extend(dates);
            return Ok(());
        };
        staged.rows.append(page, Self::node_limit())?;
        staged.dates.extend(dates);
        if staged.settled(Self::node_limit()) {
            self.retired = Some((
                std::mem::replace(&mut self.rows, staged.rows),
                std::mem::replace(&mut self.dates, staged.dates),
            ));
            self.color_loaded(true);
            self.match_count.take();
        } else {
            self.staged = Some(staged);
        }
        Ok(())
    }

    pub fn status(&self) -> GraphStatus {
        if self.failed {
            GraphStatus::Failed
        } else if self.previewing || self.loading && !self.fresh || self.fresh && self.is_empty() {
            GraphStatus::Loading
        } else if self.is_empty() {
            GraphStatus::Empty
        } else if self.len() >= Self::node_limit() {
            GraphStatus::Limited
        } else if self.rows.has_more() || self.rows.origin() > 0 {
            GraphStatus::Loading
        } else {
            GraphStatus::Complete
        }
    }

    pub fn wants_more(
        &self,
        window_end: usize,
        viewport_rows: usize,
        query: &str,
        resume_staged: bool,
    ) -> bool {
        !self.loading
            && !self.failed
            && !self.exhausted()
            && (near_end(self.len(), window_end, viewport_rows)
                || resume_staged && self.staged.is_some()
                || !query.trim().is_empty())
    }

    fn matches_query(&self, node: &CommitNode, query: &CommitQuery) -> bool {
        query.matches(node)
            || self
                .refs
                .get(&node.sha)
                .is_some_and(|refs| refs.iter().any(|row| query.found_in(&row.name)))
            || self.mark(&node.sha).is_some_and(|mark| query.found_in(&mark.change_id))
    }

    fn matching(&self, query: &str) -> Rc<VecDeque<usize>> {
        let commit = CommitQuery::new(query);
        let origin = self.rows.origin();
        let end = origin + self.len();
        let mut cached = self.match_count.borrow_mut();
        let mut entry = match cached.take() {
            Some(entry)
                if entry.query == commit.text() && entry.first >= origin && entry.end <= end =>
            {
                entry
            }
            _ => MatchCount {
                query: commit.text().to_owned(),
                first: end,
                end,
                indices: Rc::default(),
            },
        };
        let nodes = self.rows.nodes();
        let matches = |absolute: usize| {
            let node = &nodes[absolute - origin];
            self.matches_query(node, &commit).then_some(absolute)
        };
        let tail: Vec<usize> = (entry.end..end).filter_map(matches).collect();
        let head: Vec<usize> = (origin..entry.first).filter_map(matches).collect();
        let indices = Rc::make_mut(&mut entry.indices);
        indices.extend(tail);
        for absolute in head.into_iter().rev() {
            indices.push_front(absolute);
        }
        entry.first = origin;
        entry.end = end;
        let indices = Rc::clone(&entry.indices);
        *cached = Some(entry);
        indices
    }

    pub fn display_index(&self, sha: &str) -> Option<usize> {
        let ordinal = self.index_of(sha)?;
        let above = self.slots().iter().filter(|slot| slot.ordinal <= ordinal).count();
        Some(ordinal + above)
    }

    fn slots(&self) -> Vec<WipSlot> {
        let mut slots: Vec<WipSlot> = self
            .wip
            .iter()
            .enumerate()
            .filter_map(|(wip, worktree)| {
                let anchored = worktree.head.as_deref().and_then(|head| self.rows.index_of(head));
                match (anchored, worktree.readout) {
                    (_, WorktreeReadout::Counts(counts)) if counts.total() == 0 => None,
                    (Some(anchor), _) => {
                        Some(WipSlot { ordinal: anchor, wip, anchor: Some(anchor) })
                    }
                    (None, WorktreeReadout::Unavailable(_)) => {
                        Some(WipSlot { ordinal: 0, wip, anchor: None })
                    }
                    (None, WorktreeReadout::Counts(_)) => None,
                }
            })
            .collect();
        slots.sort_by_key(|slot| (slot.ordinal, slot.anchor.is_some()));
        slots
    }

    pub fn find_hits(&self, query: &str) -> Rc<VecDeque<usize>> {
        if query.trim().is_empty() { Rc::default() } else { self.matching(query) }
    }

    pub fn hit_rank(&self, hits: &VecDeque<usize>, sha: &str) -> Option<usize> {
        hits.binary_search(&(self.index_of(sha)? + self.rows.origin())).ok()
    }

    pub fn hit_sha(&self, hits: &VecDeque<usize>, rank: usize) -> Option<&str> {
        let index = hits.get(rank)?.checked_sub(self.rows.origin())?;
        self.rows.nodes().get(index).map(|node| node.sha.as_str())
    }

    pub fn locate(&self, sha: &str) -> Option<(usize, Vec<String>)> {
        let index = self.rows.index_of(sha)?;
        Some((index, self.rows.nodes().get(index)?.parents.clone()))
    }

    pub fn detail(&self, sha: &str) -> Option<(&CommitNode, &str)> {
        let index = self.rows.index_of(sha)?;
        Some((self.rows.nodes().get(index)?, self.dates.get(index)?.as_str()))
    }

    pub fn commit_positions(&self, window: Range<usize>) -> Option<Range<u64>> {
        let slots = self.slots();
        let ordinal = |display: usize| match place(&slots, display) {
            Placed::Commit(ordinal) => Some(ordinal),
            Placed::Wip(_) => None,
        };
        let first = window.clone().find_map(ordinal)?;
        let last = window.rev().find_map(ordinal)?;
        let origin = self.rows.origin();
        Some((origin + first) as u64..(origin + last + 1) as u64)
    }

    pub fn row_at(&self, display: usize) -> Option<GraphRowKey> {
        let slots = self.slots();
        match place(&slots, display) {
            Placed::Commit(ordinal) => {
                let node = self.rows.nodes().get(ordinal)?;
                Some(GraphRowKey::Commit(node.sha.clone()))
            }
            Placed::Wip(position) => {
                let slot = slots.get(position)?;
                Some(GraphRowKey::Worktree(self.wip.get(slot.wip)?.path.clone()))
            }
        }
    }

    pub fn row_display(&self, id: &str) -> Option<usize> {
        if let Some(display) = self.display_index(id) {
            return Some(display);
        }
        let slots = self.slots();
        slots
            .iter()
            .enumerate()
            .find(|(_, slot)| self.wip.get(slot.wip).is_some_and(|tree| tree.path == id))
            .map(|(position, slot)| slot.ordinal + position)
    }

    pub fn anchor_sha_at(&self, display: usize) -> Option<&str> {
        let slots = self.slots();
        let index = match place(&slots, display) {
            Placed::Commit(ordinal) => ordinal,
            Placed::Wip(position) => slots[position].anchor?,
        };
        self.rows.nodes().get(index).map(|node| node.sha.as_str())
    }

    pub fn branch_card(&self, id: &str) -> Option<BranchCardView> {
        let (sha, entry) = self
            .refs
            .iter()
            .find_map(|(sha, refs)| refs.iter().find(|entry| entry.id == id).map(|e| (sha, e)))?;
        let (node, _) = self.detail(sha)?;
        Some(BranchCardView {
            entry: entry.clone(),
            tip_short: SharedString::from(short_oid(&node.sha)),
            tip_summary: SharedString::from(node.summary.clone()),
        })
    }

    pub fn refs(&self) -> impl Iterator<Item = &GraphRefView> {
        self.refs.values().flatten()
    }

    pub fn refs_for(&self, sha: &str) -> Vec<GraphRefView> {
        self.refs.get(sha).into_iter().flatten().cloned().collect()
    }

    pub fn index_of(&self, sha: &str) -> Option<usize> {
        self.rows.index_of(sha)
    }

    pub fn oldest_first(&self, members: &[String]) -> Option<Vec<PickCommit>> {
        let mut rows = members.iter().map(|sha| self.index_of(sha)).collect::<Option<Vec<_>>>()?;
        rows.sort_unstable_by_key(|row| std::cmp::Reverse(*row));
        rows.into_iter()
            .map(|row| {
                self.rows.nodes().get(row).map(|node| PickCommit {
                    sha: node.sha.clone(),
                    summary: node.summary.clone(),
                    merge: node.parents.len() > 1,
                })
            })
            .collect()
    }

    pub fn range(&self, from: &str, to: &str) -> Option<Vec<String>> {
        let (first, second) = (self.index_of(from)?, self.index_of(to)?);
        let (start, end) = (first.min(second), first.max(second));
        Some(self.rows.nodes().range(start..=end).map(|node| node.sha.clone()).collect())
    }

    pub fn recent_commits(&self, limit: usize) -> Vec<Rc<CommitRowView>> {
        self.visible(0..limit).into_iter().map(|(row, _)| row).collect()
    }

    pub fn visible(&self, window: Range<usize>) -> Vec<(Rc<CommitRowView>, RowRail)> {
        if let Some(cached) = &*self.window_cache.borrow()
            && cached.range == window
        {
            return cached.rows.clone();
        }
        let nodes = self.rows.nodes();
        let end = window.end.min(nodes.len());
        let shown = window.start.min(end)..end;
        let rows: Vec<_> = shown
            .clone()
            .zip(self.rows.rails(shown))
            .map(|(index, rail)| (self.cached_row(index, &nodes[index]), rail))
            .collect();
        *self.window_cache.borrow_mut() = Some(CachedWindow { range: window, rows: rows.clone() });
        rows
    }

    pub fn rows(&self, window: Range<usize>) -> Vec<GraphRow> {
        let slots = self.slots();
        let wip_rows: Rc<[usize]> = slots.iter().map(|slot| slot.ordinal).collect();
        let color_at =
            |row| self.colors.get(row).and_then(|owner| owner.as_ref()).map(|owner| owner.2);
        let rail_at = |mut rail: RowRail, display, node: Option<usize>| {
            for segment in &mut rail.segments {
                if let Some(color) = color_at(segment.child_row) {
                    segment.color_lane = color;
                }
            }
            let mut color = rail.node_lane;
            if let Some(branch) = node.and_then(color_at) {
                color = branch;
            }
            DisplayRail::new(rail, display, Rc::clone(&wip_rows)).with_node_color(color)
        };
        let total = self.len() + slots.len();
        let end = window.end.min(total);
        let placed: Vec<Placed> =
            (window.start.min(end)..end).map(|display| place(&slots, display)).collect();
        let mut ordinals = placed.iter().filter_map(|placed| match placed {
            Placed::Commit(ordinal) => Some(*ordinal),
            Placed::Wip(_) => None,
        });
        let first = ordinals.next();
        let last = ordinals.next_back().or(first);
        let mut commits = match first.zip(last) {
            Some((first, last)) => self.visible(first..last + 1),
            None => Vec::new(),
        }
        .into_iter();
        placed
            .into_iter()
            .enumerate()
            .filter_map(|(offset, placed)| match placed {
                Placed::Commit(_) => {
                    let (view, mut rail) = commits.next()?;
                    if slots.iter().any(|slot| slot.anchor == Some(view.index)) {
                        let (lane, index) = (rail.node_lane, view.index);
                        rail.segments.push(lane_segment(
                            lane,
                            index,
                            RailLevel::Top,
                            RailLevel::Center,
                        ));
                    }
                    let rail = rail_at(rail, window.start + offset, Some(view.index));
                    Some(GraphRow::Commit(view, rail))
                }
                Placed::Wip(position) => {
                    let slot = slots[position];
                    let worktree = self.wip[slot.wip].clone();
                    let Some(anchor) = slot.anchor else {
                        let rail = RowRail {
                            style: RailStyle::Pending,
                            node_lane: 0,
                            segments: Vec::new(),
                        };
                        return Some(GraphRow::Wip {
                            worktree,
                            rail: rail_at(rail, window.start + offset, None),
                            anchor: None,
                        });
                    };
                    let lane = self.rows.lane_of(anchor)?;
                    let first_above = position == 0 || slots[position - 1].anchor != slot.anchor;
                    let from = if first_above { RailLevel::Center } else { RailLevel::Top };
                    let mut segments: Vec<RailSegment> = self
                        .rows
                        .rails(anchor..anchor + 1)
                        .into_iter()
                        .flat_map(|rail| rail.segments)
                        .filter_map(|segment| pass_through(&segment, anchor))
                        .collect();
                    segments.push(lane_segment(lane, anchor, from, RailLevel::Bottom));
                    let rail = RowRail { style: RailStyle::Pending, node_lane: lane, segments };
                    Some(GraphRow::Wip {
                        worktree,
                        rail: rail_at(rail, window.start + offset, Some(anchor)),
                        anchor: Some(anchor),
                    })
                }
            })
            .collect()
    }

    fn unlinked_worktrees(&self, sha: &str, refs: &[GraphRefView]) -> Vec<String> {
        let shown: Vec<&str> = refs
            .iter()
            .take(theme::REF_CHIP_LIMIT)
            .filter_map(|entry| entry.worktree.as_deref())
            .collect();
        self.worktree_heads
            .get(sha)
            .into_iter()
            .flatten()
            .filter(|path| !shown.contains(&path.as_str()))
            .cloned()
            .collect()
    }

    fn initials_of(&self, name: &str) -> SharedString {
        let mut known = self.initials.borrow_mut();
        if let Some(initials) = known.get(name) {
            return initials.clone();
        }
        let initials = SharedString::from(initials(name));
        known.insert(name.to_owned(), initials.clone());
        initials
    }

    pub fn begin_picture_origin(&mut self) -> u64 {
        self.picture_gate.begin()
    }

    pub fn set_picture_origin(&mut self, generation: u64, origin: Option<AvatarOrigin>) -> bool {
        if !self.picture_gate.admits(generation) {
            return false;
        }
        self.drop_row_views();
        self.picture_origin = origin;
        self.email_logins.clear();
        self.pictures.borrow_mut().clear();
        true
    }

    pub fn admits_picture(&self, generation: u64) -> bool {
        self.picture_gate.admits(generation)
    }

    pub fn set_email_logins(&mut self, generation: u64, logins: HashMap<String, String>) -> bool {
        if !self.picture_gate.admits(generation) {
            return false;
        }
        self.drop_row_views();
        self.email_logins = logins;
        self.pictures.borrow_mut().clear();
        true
    }

    pub fn picture_of(&self, email: &str) -> Option<AvatarSource> {
        let origin = self.picture_origin.as_ref()?;
        let mut known = self.pictures.borrow_mut();
        if let Some(picture) = known.get(email) {
            return picture.clone();
        }
        let picture = email_picture(origin, &self.email_logins, email);
        known.insert(email.to_owned(), picture.clone());
        picture
    }

    fn take_marks(&mut self, page: &mut GraphPage) {
        let marks = std::mem::take(&mut page.marks);
        if !marks.is_empty() {
            self.marks.extend(marks);
            self.drop_row_views();
        }
    }

    pub fn mark(&self, sha: &str) -> Option<&CommitMark> {
        self.marks.get(sha)
    }

    fn drop_row_views(&mut self) {
        self.row_cache.get_mut().clear();
        self.window_cache.get_mut().take();
    }

    fn cached_row(&self, index: usize, node: &CommitNode) -> Rc<CommitRowView> {
        let mut cache = self.row_cache.borrow_mut();
        if let Some(row) = cache.get(&node.sha)
            && row.index == index
        {
            return Rc::clone(row);
        }
        if cache.len() >= theme::GRAPH_ROW_CACHE_LIMIT {
            cache.clear();
        }
        let row = Rc::new(self.row_view(index, node));
        cache.insert(node.sha.clone(), Rc::clone(&row));
        row
    }

    fn row_view(&self, index: usize, node: &CommitNode) -> CommitRowView {
        let refs: Vec<GraphRefView> =
            self.refs.get(&node.sha).into_iter().flatten().cloned().collect();
        let mark = self.marks.get(&node.sha);
        CommitRowView {
            unlinked_worktrees: self.unlinked_worktrees(&node.sha, &refs),
            index,
            sha: Rc::from(node.sha.as_str()),
            parents: Rc::from(node.parents.as_slice()),
            short: short_oid(mark.map_or(node.sha.as_str(), |mark| mark.change_id.as_str())),
            summary: node.summary.clone(),
            conflicted: mark.is_some_and(|mark| mark.conflicted),
            working_copies: mark
                .map(|mark| mark.working_copies.clone())
                .into_iter()
                .flatten()
                .collect(),
            author: node.author.name.clone(),
            initials: self.initials_of(&node.author.name),
            picture: self.picture_of(&node.author.email),
            timestamp: node.author.timestamp,
            refs,
        }
    }
}
