use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use engine_git::MAX_STATS_PATHS;
use gpui::SharedString;
use shared_types::{
    CommitIdentity, DiffFileStats, DiffTarget, HunkSelection, RepositoryStatus,
    RepositoryUnavailableReason, WorkingTreeStatus,
};
use workspace_runtime::mutations::MutationOperation;

use super::commit_card::{CardMove, cursor_target};
use super::composer::{CommitMoment, ComposerModel, ComposerRefusal};
use super::detail::{FileEntry, FileStats, StatusCode, stats_by_path};
use super::diff::path_title;
use super::repository::{LoadGate, matches_query, unavailable_reason};
use crate::copy;
use crate::jobs::is_superseded;

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum WorkingGroup {
        #[default]
        Staged => (
            copy::GROUP_STAGED.as_str(),
            Self::Staged,
            DiffTarget::IndexToHead,
            true,
            false,
            Self::Unstaged,
            copy::COMMON_UNSTAGE.as_str(),
        ),
        Unstaged => (
            copy::GROUP_UNSTAGED.as_str(),
            Self::Unstaged,
            DiffTarget::WorkdirToIndex,
            true,
            true,
            Self::Staged,
            copy::COMMON_STAGE.as_str(),
        ),
        Conflicted => (
            copy::GROUP_UNSTAGED.as_str(),
            Self::Unstaged,
            DiffTarget::WorkdirToIndex,
            false,
            false,
            Self::Staged,
            copy::COMMON_STAGE.as_str(),
        ),
        Untracked => (
            copy::GROUP_UNTRACKED.as_str(),
            Self::Untracked,
            DiffTarget::WorkdirToIndex,
            true,
            true,
            Self::Staged,
            copy::COMMON_STAGE.as_str(),
        ),
    }
    label: &'static str = 0;
    section: Self = 1;
    diff_target: DiffTarget = 2;
    selects_lines: bool = 3;
    edits_source: bool = 4;
    counterpart: Self = 5;
    action_label: &'static str = 6;
}

const SECTION_COUNT: usize = 3;
const SECTIONS: [WorkingGroup; SECTION_COUNT] =
    [WorkingGroup::Staged, WorkingGroup::Unstaged, WorkingGroup::Untracked];

impl WorkingGroup {
    pub fn can_ignore(self) -> bool {
        self != Self::Staged
    }

    pub fn bulk_label(self, filtered: bool) -> ::texts::Text {
        match (self, filtered) {
            (Self::Staged, false) => copy::ACTION_UNSTAGE_ALL,
            (Self::Staged, true) => copy::ACTION_UNSTAGE_FILTERED,
            (_, false) => copy::ACTION_STAGE_ALL,
            (_, true) => copy::ACTION_STAGE_FILTERED,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChangeCounts {
    pub conflicted: usize,
    pub modified: usize,
    pub added: usize,
    pub deleted: usize,
}

impl ChangeCounts {
    pub fn total(self) -> usize {
        self.conflicted + self.modified + self.added + self.deleted
    }

    pub fn of_rows<'a>(rows: impl Iterator<Item = &'a WorkingRow>) -> Self {
        let mut statuses = BTreeMap::new();
        for row in rows {
            let status = statuses.entry(row.path.as_str()).or_insert(row.entry.status);
            if row.entry.status == StatusCode::Conflicted {
                *status = StatusCode::Conflicted;
            }
        }
        let mut counts = Self::default();
        statuses.into_values().for_each(|status| counts.record(status));
        counts
    }

    pub fn of_status(status: &RepositoryStatus) -> Self {
        Self::of_rows(rows_of(status).iter())
    }

    fn record(&mut self, status: StatusCode) {
        match status {
            StatusCode::Conflicted => self.conflicted += 1,
            StatusCode::Added | StatusCode::Untracked | StatusCode::Copied => self.added += 1,
            StatusCode::Deleted => self.deleted += 1,
            StatusCode::Modified | StatusCode::Renamed => self.modified += 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingRow {
    pub group: WorkingGroup,
    pub path: String,
    pub orig_path: Option<String>,
    pub entry: FileEntry,
}

impl WorkingRow {
    fn key(&self) -> WorkingSelection {
        (self.group, self.path.clone())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkingSection {
    pub group: WorkingGroup,
    pub count: usize,
    pub filtered: bool,
    pub collapsed: bool,
    pub files: Vec<(usize, Rc<WorkingRow>)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WorkingStatus {
    #[default]
    Loading,
    Ready,
    Stored(i64),
    Unavailable(RepositoryUnavailableReason),
    Failed,
}

#[derive(Debug, Clone)]
pub enum WorkingEffect {
    Stale,
    Applied,
    Unavailable,
    Failed(shared_errors::Error),
}

fn distinct_paths(rows: &[Rc<WorkingRow>]) -> usize {
    rows.iter().map(|row| row.path.as_str()).collect::<BTreeSet<_>>().len()
}

pub type WorkingSelection = (WorkingGroup, String);

fn literal_pathspec(path: String) -> String {
    if matches!(engine_git::is_raw_path_identity(&path), Ok(true)) {
        path
    } else {
        format!(":(literal){path}")
    }
}

fn paths_of<'a>(rows: impl IntoIterator<Item = &'a Rc<WorkingRow>>) -> Vec<String> {
    let mut seen = HashSet::new();
    rows.into_iter()
        .filter(|row| seen.insert(row.path.as_str()))
        .map(|row| row.path.clone())
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkingChoice {
    pub restorable: Vec<String>,
    pub kept: Vec<WorkingGroup>,
    pub all: Vec<String>,
    pub moving: usize,
    pub ignorable: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StashSelection {
    pub paths: Vec<String>,
    pub files: usize,
    pub untracked: bool,
}

#[derive(Debug)]
pub struct WorkingMutation {
    pub job: ::texts::Text,
    pub failure: ::texts::Text,
    pub operations: Vec<MutationOperation>,
    pub follow: Option<WorkingSelection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkAction {
    Stage,
    Unstage,
    Discard,
}

impl WorkingMutation {
    pub fn for_hunk(action: HunkAction, selection: HunkSelection) -> Self {
        let (job, failure, operation) = match action {
            HunkAction::Stage => {
                (copy::JOB_STAGING, copy::STAGE_FAILED, MutationOperation::StageHunk { selection })
            }
            HunkAction::Unstage => (
                copy::JOB_UNSTAGING,
                copy::UNSTAGE_FAILED,
                MutationOperation::UnstageHunk { selection },
            ),
            HunkAction::Discard => (
                copy::JOB_DISCARDING,
                copy::DISCARD_FAILED,
                MutationOperation::DiscardHunk { selection, confirm_without_backup: false },
            ),
        };
        Self { job, failure, operations: vec![operation], follow: None }
    }

    pub fn revert_hunk(operation: MutationOperation) -> Self {
        let (job, failure) = if matches!(operation, MutationOperation::RevertFile { .. }) {
            (copy::JOB_REVERTING_FILE, copy::FILE_REVERT_FAILED)
        } else {
            (copy::JOB_REVERTING_HUNK, copy::HUNK_REVERT_FAILED)
        };
        Self { job, failure, operations: vec![operation], follow: None }
    }

    pub fn commit(operation: MutationOperation) -> Self {
        Self {
            job: copy::JOB_COMMITTING,
            failure: copy::COMMIT_FAILED,
            operations: vec![operation],
            follow: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct WorkingTreeModel {
    gate: LoadGate,
    status: WorkingStatus,
    source: Vec<Rc<WorkingRow>>,
    rows: Vec<Rc<WorkingRow>>,
    sections: [WorkingSection; SECTION_COUNT],
    filter: String,
    collapsed: Vec<WorkingGroup>,
    head_sha: Option<String>,
    head: Option<String>,
    jujutsu: bool,
    listed: Option<RepositoryStatus>,
    listed_outdated: bool,
    uncounted: BTreeSet<PathBuf>,
    count_all: bool,
    selected: Option<WorkingSelection>,
    anchor: Option<WorkingSelection>,
    marked: HashSet<WorkingSelection>,
    hovered: Option<usize>,
    mutating: bool,
    committing: bool,
}

fn status_code(status: WorkingTreeStatus) -> Option<StatusCode> {
    match status {
        WorkingTreeStatus::Unmodified | WorkingTreeStatus::Ignored => None,
        WorkingTreeStatus::Modified | WorkingTreeStatus::TypeChanged => Some(StatusCode::Modified),
        WorkingTreeStatus::Added => Some(StatusCode::Added),
        WorkingTreeStatus::Deleted => Some(StatusCode::Deleted),
        WorkingTreeStatus::Renamed => Some(StatusCode::Renamed),
        WorkingTreeStatus::Copied => Some(StatusCode::Copied),
        WorkingTreeStatus::Untracked => Some(StatusCode::Untracked),
        WorkingTreeStatus::Conflicted => Some(StatusCode::Conflicted),
    }
}

fn row(
    group: WorkingGroup,
    path: &str,
    orig_path: &Option<String>,
    status: StatusCode,
) -> WorkingRow {
    WorkingRow {
        group,
        path: path.to_owned(),
        orig_path: orig_path.clone(),
        entry: FileEntry {
            title: SharedString::from(path_title(orig_path, &Some(path.to_owned()))),
            path: SharedString::from(path.to_owned()),
            status,
            stats: FileStats::Absent,
            stats_reason: None,
        },
    }
}

fn rows_of(status: &RepositoryStatus) -> Vec<WorkingRow> {
    let mut rows = Vec::new();
    for entry in &status.entries {
        let conflicted = entry.is_conflicted();
        if conflicted {
            rows.push(row(
                WorkingGroup::Conflicted,
                &entry.path,
                &entry.orig_path,
                StatusCode::Conflicted,
            ));
            continue;
        }
        let staged = match entry.index_status {
            WorkingTreeStatus::Untracked => None,
            other => status_code(other),
        };
        if let Some(code) = staged {
            rows.push(row(WorkingGroup::Staged, &entry.path, &entry.orig_path, code));
        }
        if let Some(code) = status_code(entry.worktree_status) {
            let group = match entry.worktree_status {
                WorkingTreeStatus::Untracked => WorkingGroup::Untracked,
                _ => WorkingGroup::Unstaged,
            };
            let mut row = row(group, &entry.path, &None, code);
            if status.jujutsu && group == WorkingGroup::Untracked {
                row.entry.stats = FileStats::Unavailable;
                row.entry.stats_reason = Some(SharedString::from(copy::JUJUTSU_STAYS_OUT));
            }
            rows.push(row);
        }
    }
    rows.sort_by_key(|row| (row.group.section() as u8, row.group as u8));
    rows
}

fn sections_of(
    rows: &[Rc<WorkingRow>],
    filtered: bool,
    collapsed_groups: &[WorkingGroup],
) -> [WorkingSection; SECTION_COUNT] {
    SECTIONS.map(|group| {
        let members: Vec<_> =
            rows.iter().enumerate().filter(|(_, row)| row.group.section() == group).collect();
        let collapsed = collapsed_groups.contains(&group);
        let count = members.len();
        let files = if collapsed {
            Vec::new()
        } else {
            members.into_iter().map(|(index, row)| (index, Rc::clone(row))).collect()
        };
        WorkingSection { group, count, filtered, collapsed, files }
    })
}

fn live(status: WorkingStatus, rows: &[Rc<WorkingRow>]) -> &[Rc<WorkingRow>] {
    match status {
        WorkingStatus::Stored(_) => &[],
        _ => rows,
    }
}

impl WorkingTreeModel {
    pub fn generation(&self) -> u64 {
        self.gate.current()
    }

    pub fn begin(&mut self) -> u64 {
        self.listed = None;
        self.listed_outdated = false;
        self.gate.begin()
    }

    pub fn change_count(&self) -> Option<usize> {
        matches!(self.status, WorkingStatus::Ready).then(|| self.tracked_count())
    }

    pub fn tracked_count(&self) -> usize {
        distinct_paths(&self.source)
    }

    pub fn matched_count(&self) -> usize {
        distinct_paths(&self.rows)
    }

    pub fn change_counts(&self) -> Option<ChangeCounts> {
        matches!(self.status, WorkingStatus::Ready)
            .then(|| ChangeCounts::of_rows(self.source.iter().map(Rc::as_ref)))
    }

    pub fn show_stored(&mut self, status: &RepositoryStatus, read_at_millis: i64) -> bool {
        if self.status != WorkingStatus::Loading {
            return false;
        }
        self.source = rows_of(status).into_iter().map(Rc::new).collect();
        self.head_sha = status.head_sha.clone();
        self.head = status.head.clone();
        self.jujutsu = status.jujutsu;
        self.rebuild();
        self.status = WorkingStatus::Stored(read_at_millis);
        true
    }

    pub fn stored_at(&self) -> Option<i64> {
        match self.status {
            WorkingStatus::Stored(read_at_millis) => Some(read_at_millis),
            _ => None,
        }
    }

    pub fn apply(
        &mut self,
        generation: u64,
        outcome: shared_errors::Result<RepositoryStatus>,
    ) -> WorkingEffect {
        if !self.gate.admits(generation) {
            return WorkingEffect::Stale;
        }
        match outcome {
            Ok(status) => {
                let carried: HashMap<(&str, WorkingGroup), (FileStats, Option<SharedString>)> =
                    self.source
                        .iter()
                        .map(|row| {
                            (
                                (row.path.as_str(), row.group),
                                (row.entry.stats, row.entry.stats_reason.clone()),
                            )
                        })
                        .collect();
                let mut rows = rows_of(&status);
                for row in &mut rows {
                    if let Some((stats, reason)) = carried.get(&(row.path.as_str(), row.group)) {
                        row.entry.stats = *stats;
                        row.entry.stats_reason = reason.clone();
                    }
                }
                self.source = rows.into_iter().map(Rc::new).collect();
                self.head_sha = status.head_sha.clone();
                self.head = status.head.clone();
                self.jujutsu = status.jujutsu;
                self.listed = (!self.listed_outdated).then_some(status);
                self.rebuild();
                self.status = WorkingStatus::Ready;
                WorkingEffect::Applied
            }
            Err(error) if is_superseded(&error) => WorkingEffect::Stale,
            Err(error) => match unavailable_reason(&error) {
                Some(reason) => {
                    self.clear();
                    self.status = WorkingStatus::Unavailable(reason);
                    WorkingEffect::Unavailable
                }
                None => {
                    self.clear();
                    self.status = WorkingStatus::Failed;
                    WorkingEffect::Failed(error)
                }
            },
        }
    }

    pub fn apply_stats(
        &mut self,
        generation: u64,
        target: &DiffTarget,
        only: Option<&[String]>,
        outcome: shared_errors::Result<Vec<DiffFileStats>>,
    ) -> WorkingEffect {
        if !self.gate.admits(generation) {
            return WorkingEffect::Stale;
        }
        if outcome.as_ref().is_err_and(is_superseded) {
            return WorkingEffect::Stale;
        }
        let by_path = match &outcome {
            Ok(stats) => stats_by_path(stats),
            Err(_) => HashMap::new(),
        };
        for row in &mut self.source {
            if std::mem::discriminant(&row.group.diff_target()) != std::mem::discriminant(target)
                || only.is_some_and(|only| !only.contains(&row.path))
                || (self.jujutsu && row.group == WorkingGroup::Untracked)
            {
                continue;
            }
            let (counts, reason) = by_path
                .get(row.path.as_str())
                .map_or((FileStats::Absent, None), |(counts, reason)| (*counts, reason.clone()));
            let row = Rc::make_mut(row);
            row.entry.stats = counts;
            row.entry.stats_reason = reason;
        }
        self.rebuild();
        if outcome.is_ok() && *target == DiffTarget::WorkdirToIndex {
            self.counted(only);
        }
        match outcome {
            Ok(_) => WorkingEffect::Applied,
            Err(error) => WorkingEffect::Failed(error),
        }
    }

    pub fn set_hover(&mut self, index: usize, entered: bool) -> bool {
        let next = if entered {
            Some(index)
        } else if self.hovered == Some(index) {
            None
        } else {
            self.hovered
        };
        std::mem::replace(&mut self.hovered, next) != next
    }

    pub fn is_hovered(&self, index: usize) -> bool {
        self.hovered == Some(index)
    }

    pub fn mark_unavailable(&mut self, reason: RepositoryUnavailableReason) {
        self.gate.begin();
        self.clear();
        self.status = WorkingStatus::Unavailable(reason);
    }

    pub fn reset(&mut self) {
        self.gate.begin();
        self.clear();
        self.status = WorkingStatus::Loading;
        self.filter.clear();
        self.mutating = false;
        self.committing = false;
    }

    fn clear(&mut self) {
        self.source.clear();
        self.rows.clear();
        self.sections = sections_of(&[], false, &[]);
        self.head_sha = None;
        self.head = None;
        self.jujutsu = false;
        self.listed = None;
        self.uncounted.clear();
        self.count_all = false;
        self.selected = None;
        self.anchor = None;
        self.marked.clear();
        self.hovered = None;
    }

    fn rebuild(&mut self) {
        let filtered = !self.filter.trim().is_empty();
        self.rows = self
            .source
            .iter()
            .filter(|row| matches_query(&row.path, self.filter.trim()))
            .map(Rc::clone)
            .collect();
        let shown: HashSet<WorkingSelection> = self
            .rows
            .iter()
            .filter(|row| !self.collapsed.contains(&row.group.section()))
            .map(|row| row.key())
            .collect();
        self.marked.retain(|key| shown.contains(key));
        self.sections = sections_of(&self.rows, filtered, &self.collapsed);
        self.hovered = self.hovered.filter(|index| *index < self.rows.len());
    }

    pub fn toggle_group(&mut self, group: WorkingGroup) {
        match self.collapsed.iter().position(|collapsed| *collapsed == group) {
            Some(position) => {
                self.collapsed.remove(position);
            }
            None => self.collapsed.push(group),
        }
        self.rebuild();
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.rebuild();
    }

    pub fn jujutsu(&self) -> bool {
        self.jujutsu
    }

    pub fn branch(&self) -> Option<&str> {
        self.head.as_deref()
    }

    pub fn unborn_branch(&self) -> Option<&str> {
        self.head.as_deref().filter(|_| self.head_sha.is_none())
    }

    pub fn unborn_label(&self) -> Option<String> {
        self.unborn_branch().map(copy::unborn_branch_label)
    }

    pub fn take_listed(&mut self) -> Option<RepositoryStatus> {
        self.listed.take()
    }

    pub fn forget_listed(&mut self) {
        self.listed = None;
        self.listed_outdated = true;
    }

    pub fn counts_for(&mut self, named: Option<&BTreeSet<PathBuf>>) -> Option<Vec<String>> {
        let only =
            named.filter(|_| !self.count_all).and_then(|named| self.unstaged_without_stats(named));
        match &only {
            Some(only) => self.uncounted = only.iter().map(PathBuf::from).collect(),
            None => self.count_all = true,
        }
        only
    }

    fn counted(&mut self, only: Option<&[String]>) {
        match only {
            Some(only) => {
                self.uncounted.retain(|path| !only.iter().any(|counted| Path::new(counted) == path))
            }
            None => {
                self.count_all = false;
                self.uncounted.clear();
            }
        }
    }

    fn unstaged_without_stats(&self, named: &BTreeSet<PathBuf>) -> Option<Vec<String>> {
        let mut paths = Vec::new();
        for row in &self.source {
            let path = Path::new(&row.path);
            let edited = row.group != WorkingGroup::Staged
                && (named.contains(path) || self.uncounted.contains(path));
            if row.path.ends_with('/') || (!edited && row.entry.stats != FileStats::Absent) {
                continue;
            }
            let plain = matches!(row.group, WorkingGroup::Unstaged | WorkingGroup::Untracked);
            if !plain {
                return None;
            }
            paths.push(row.path.clone());
        }
        (paths.len() <= MAX_STATS_PATHS).then_some(paths)
    }

    pub fn unstaged_files(&self) -> Vec<String> {
        self.source
            .iter()
            .filter(|row| row.group != WorkingGroup::Staged && !row.path.ends_with('/'))
            .map(|row| row.path.clone())
            .collect()
    }

    pub fn head_sha(&self) -> Option<&str> {
        self.head_sha.as_deref()
    }

    pub fn start(&mut self, plan: WorkingMutation, commit: bool) -> Option<WorkingMutation> {
        if self.stored_at().is_some() || std::mem::replace(&mut self.mutating, true) {
            return None;
        }
        self.committing = commit;
        self.follow(plan.follow.clone());
        Some(plan)
    }

    pub fn finish(&mut self) {
        self.mutating = false;
        self.committing = false;
    }

    pub fn committing(&self) -> bool {
        self.committing
    }

    pub fn mutating(&self) -> bool {
        self.mutating
    }

    pub fn submit_commit(
        &mut self,
        composer: &ComposerModel,
        identity: Option<&CommitIdentity>,
        moment: CommitMoment,
    ) -> Result<WorkingMutation, ComposerRefusal> {
        let operation = composer.submit(self.staged_count(), identity, self.head_sha(), moment)?;
        self.start(WorkingMutation::commit(operation), true).ok_or(ComposerRefusal::Busy)
    }

    pub fn follow(&mut self, selection: Option<WorkingSelection>) {
        if let Some(selection) = selection {
            self.selected = Some(selection);
        }
    }

    fn move_plan(
        group: WorkingGroup,
        paths: Vec<String>,
        follow: Option<WorkingSelection>,
    ) -> Option<WorkingMutation> {
        if paths.is_empty() {
            return None;
        }
        let (job, failure, operations) = match group {
            WorkingGroup::Staged => (
                copy::JOB_UNSTAGING,
                copy::UNSTAGE_FAILED,
                vec![MutationOperation::UnstagePaths { paths }],
            ),
            WorkingGroup::Unstaged | WorkingGroup::Conflicted | WorkingGroup::Untracked => {
                let operation = match <[String; 1]>::try_from(paths) {
                    Ok([path]) => MutationOperation::StageFile { path },
                    Err(paths) => MutationOperation::StagePathspec {
                        paths: paths.into_iter().map(literal_pathspec).collect(),
                        force: false,
                    },
                };
                (copy::JOB_STAGING, copy::STAGE_FAILED, vec![operation])
            }
        };
        Some(WorkingMutation { job, failure, operations, follow })
    }

    fn followed(&self, staged: bool, paths: &[String]) -> Option<WorkingSelection> {
        self.selected
            .as_ref()
            .filter(|(group, path)| {
                (*group == WorkingGroup::Staged) == staged && paths.contains(path)
            })
            .map(|(group, path)| (group.counterpart(), path.clone()))
    }

    fn move_rows(&self, rows: Vec<&Rc<WorkingRow>>, staged: bool) -> Option<WorkingMutation> {
        let rows: Vec<_> =
            rows.into_iter().filter(|row| (row.group == WorkingGroup::Staged) == staged).collect();
        let group = rows.first()?.group;
        let paths = paths_of(rows);
        let follow = self.followed(staged, &paths);
        Self::move_plan(group, paths, follow)
    }

    fn chosen(&self, index: usize) -> Vec<&Rc<WorkingRow>> {
        let Some(target) = live(self.status, &self.rows).get(index) else {
            return Vec::new();
        };
        if self.marked.contains(&target.key()) {
            self.rows.iter().filter(|row| self.marked.contains(&row.key())).collect()
        } else {
            vec![target]
        }
    }

    pub fn selection(&self) -> Vec<&Rc<WorkingRow>> {
        if self.marked.is_empty() {
            self.visible_files()
                .filter(|(index, _)| self.is_selected(*index))
                .map(|(_, row)| row)
                .collect()
        } else {
            self.rows.iter().filter(|row| self.marked.contains(&row.key())).collect()
        }
    }

    pub fn selection_paths(&self) -> Vec<String> {
        paths_of(self.selection())
    }

    pub fn choice(&self, index: usize) -> WorkingChoice {
        let chosen = self.chosen(index);
        let restorable =
            paths_of(chosen.iter().copied().filter(|row| row.group == WorkingGroup::Unstaged));
        let staged = self.rows.get(index).is_some_and(|row| row.group == WorkingGroup::Staged);
        let moving = paths_of(
            chosen.iter().copied().filter(|row| (row.group == WorkingGroup::Staged) == staged),
        )
        .len();
        let ignorable = paths_of(chosen.iter().copied().filter(|row| row.group.can_ignore())).len();
        let kept = chosen
            .iter()
            .map(|row| row.group)
            .filter(|group| *group != WorkingGroup::Unstaged)
            .collect();
        WorkingChoice { restorable, kept, moving, ignorable, all: paths_of(chosen) }
    }

    pub fn toggle(&self, index: usize) -> Option<WorkingMutation> {
        let staged = self.rows.get(index)?.group == WorkingGroup::Staged;
        self.move_rows(self.chosen(index), staged)
    }

    pub fn move_selected(&self, from: WorkingGroup) -> Option<WorkingMutation> {
        self.move_rows(self.selection(), from == WorkingGroup::Staged)
    }

    fn bulk_rows(&self, group: WorkingGroup) -> impl Iterator<Item = &Rc<WorkingRow>> {
        let staged = group == WorkingGroup::Staged;
        self.rows.iter().filter(move |row| (row.group == WorkingGroup::Staged) == staged)
    }

    pub fn bulk_count(&self, group: WorkingGroup) -> usize {
        self.bulk_rows(group).count()
    }

    pub fn bulk(&self, group: WorkingGroup) -> Option<WorkingMutation> {
        if self.stored_at().is_some() {
            return None;
        }
        let paths: Vec<String> = self.bulk_rows(group).map(|row| row.path.clone()).collect();
        let follow = self.followed(group == WorkingGroup::Staged, &paths);
        let stage_all =
            group != WorkingGroup::Staged && !paths.is_empty() && self.filter.trim().is_empty();
        if stage_all {
            return Some(WorkingMutation {
                job: copy::JOB_STAGING,
                failure: copy::STAGE_FAILED,
                operations: vec![MutationOperation::StagePathspec {
                    paths: vec![String::new()],
                    force: false,
                }],
                follow,
            });
        }
        Self::move_plan(group, paths, follow)
    }

    pub fn ignore(&self, index: usize) -> Option<WorkingMutation> {
        live(self.status, &self.rows).get(index).filter(|row| row.group.can_ignore())?;
        let paths = paths_of(self.chosen(index).into_iter().filter(|row| row.group.can_ignore()));
        let operation = match <[String; 1]>::try_from(paths) {
            Ok([file]) => MutationOperation::IgnoreFile { file },
            Err(paths) => MutationOperation::IgnorePaths { paths },
        };
        Some(WorkingMutation {
            job: copy::JOB_IGNORING,
            failure: copy::IGNORE_FAILED,
            operations: vec![operation],
            follow: None,
        })
    }

    pub fn status(&self) -> WorkingStatus {
        self.status
    }

    pub fn sections(&self) -> &[WorkingSection; SECTION_COUNT] {
        &self.sections
    }

    pub fn first_shown(&self) -> Option<usize> {
        self.visible_files().next().map(|(index, _)| *index)
    }

    pub fn index_of(&self, path: &str, group: WorkingGroup) -> Option<usize> {
        self.visible_files()
            .find_map(|(index, row)| (row.path == path && row.group == group).then_some(*index))
    }

    pub fn row(&self, index: usize) -> Option<&WorkingRow> {
        live(self.status, &self.rows).get(index).map(Rc::as_ref)
    }

    pub fn row_paths(&self) -> impl Iterator<Item = &str> {
        live(self.status, &self.source).iter().map(|row| row.path.as_str())
    }

    pub fn touched_paths(&self) -> BTreeSet<String> {
        live(self.status, &self.source)
            .iter()
            .flat_map(|row| std::iter::once(row.path.clone()).chain(row.orig_path.clone()))
            .collect()
    }

    pub fn staged_paths(&self) -> Vec<String> {
        live(self.status, &self.source)
            .iter()
            .filter(|row| row.group == WorkingGroup::Staged)
            .map(|row| row.path.clone())
            .collect()
    }

    pub fn has_changes(&self) -> bool {
        !self.source.is_empty()
    }

    pub fn staged_count(&self) -> usize {
        let counted = |group| match group {
            WorkingGroup::Staged => true,
            WorkingGroup::Untracked => false,
            WorkingGroup::Unstaged | WorkingGroup::Conflicted => self.jujutsu,
        };
        self.source.iter().filter(|row| counted(row.group)).count()
    }

    pub fn select(&mut self, index: usize) -> Option<&WorkingRow> {
        let row = live(self.status, &self.rows).get(index)?;
        self.selected = Some(row.key());
        self.anchor = self.selected.clone();
        self.marked.clear();
        Some(row.as_ref())
    }

    pub fn mark(&mut self, index: usize) {
        let Some(key) = live(self.status, &self.rows).get(index).map(|row| row.key()) else {
            return;
        };
        if self.marked.is_empty() {
            let focused: Vec<_> = self.selection().iter().map(|row| row.key()).collect();
            self.marked.extend(focused);
        }
        if !self.marked.remove(&key) {
            self.marked.insert(key.clone());
        }
        self.anchor = Some(key);
    }

    pub fn extend(&mut self, index: usize) -> Option<&WorkingRow> {
        let visible = self.visible_files().map(|(index, _)| *index).collect::<Vec<_>>();
        let position = |key: &Option<WorkingSelection>| {
            let key = key.as_ref()?;
            visible
                .iter()
                .position(|index| self.rows.get(*index).is_some_and(|row| row.key() == *key))
        };
        let start = position(&self.anchor).or_else(|| position(&self.selected));
        let end = visible.iter().position(|visible| *visible == index)?;
        let Some(start) = start else {
            return self.select(index);
        };
        self.marked = visible[start.min(end)..=start.max(end)]
            .iter()
            .filter_map(|index| self.rows.get(*index))
            .map(|row| row.key())
            .collect();
        let row = self.rows.get(index)?;
        self.selected = Some(row.key());
        Some(row.as_ref())
    }

    pub fn mark_all(&mut self) {
        if self.stored_at().is_some() {
            return;
        }
        let all: HashSet<WorkingSelection> =
            self.visible_files().map(|(_, row)| row.key()).collect();
        self.marked = all;
    }

    pub fn is_highlighted(&self, index: usize) -> bool {
        if self.marked.is_empty() {
            return self.is_selected(index);
        }
        self.rows.get(index).is_some_and(|row| self.marked.contains(&row.key()))
    }

    pub fn stash_selection(&self, index: usize) -> StashSelection {
        let chosen = self.chosen(index);
        let files = chosen.iter().map(|row| &row.path).collect::<BTreeSet<_>>().len();
        let mut paths = BTreeSet::new();
        let mut untracked = false;
        for row in chosen {
            paths.insert(row.path.clone());
            paths.extend(row.orig_path.clone());
            untracked = untracked || row.group == WorkingGroup::Untracked;
        }
        StashSelection { paths: paths.into_iter().collect(), files, untracked }
    }

    pub fn move_target(&self, movement: CardMove) -> Option<usize> {
        let visible = self.visible_files().map(|(index, _)| *index).collect::<Vec<_>>();
        let current = visible.iter().position(|index| self.is_selected(*index));
        visible.get(cursor_target(movement, current, visible.len())?).copied()
    }

    pub fn listed_sections(&self) -> impl Iterator<Item = &WorkingSection> {
        self.sections.iter().filter(|section| {
            section.count > 0
                || (section.group == WorkingGroup::Unstaged && self.bulk_count(section.group) > 0)
        })
    }

    pub fn list_position(&self, index: usize) -> Option<usize> {
        self.listed_sections()
            .flat_map(|section| {
                let files = section.files.iter().map(|(file, _)| Some(*file));
                std::iter::once(None).chain(files)
            })
            .position(|file| file == Some(index))
    }

    fn visible_files(&self) -> impl Iterator<Item = &(usize, Rc<WorkingRow>)> {
        self.sections.iter().flat_map(|section| &section.files)
    }

    pub fn is_selected(&self, index: usize) -> bool {
        self.rows
            .get(index)
            .zip(self.selected.as_ref())
            .is_some_and(|(row, (group, path))| row.group == *group && row.path == *path)
    }

    pub fn selected_group(&self) -> Option<WorkingGroup> {
        self.selected.as_ref().map(|(group, _)| *group)
    }

    pub fn selected_path(&self) -> Option<&str> {
        self.selected.as_ref().map(|(_, path)| path.as_str())
    }
}
