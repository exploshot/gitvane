use super::{RepositoryKind, WriteAction};
use shared_types::LocalChange;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{
    AgentsMode, HighlightStep, ManagementTab, Needle, OfferedOperations, OperationAction,
    PaletteMatch, PullRequestRowView, Ranked, RefRowView, RepositorySurface, RowView, is_offered,
};
use crate::copy;
use crate::shortcuts::{
    COMMIT_STAGED_ID, FETCH_REPOSITORY_ID, MOVE_COMMIT_DOWN_ID, MOVE_COMMIT_UP_ID,
    PULL_REPOSITORY_ID, PUSH_REPOSITORY_ID, REDO_REPOSITORY_ID, REFRESH_REPOSITORY_ID,
    REPOSITORY_CONTEXT, STAGE_SELECTED_ID, ShortcutRegistry, UNDO_REPOSITORY_ID,
    UNSTAGE_SELECTED_ID,
};
use crate::theme;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum FileListing {
    #[default]
    Unasked,
    Loading,
    Ready(Arc<[String]>),
    Failed,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CommandPalette {
    query: String,
    active: usize,
    generation: u64,
    session: u64,
    uses: BTreeMap<String, u32>,
    listing: FileListing,
    files: Vec<PaletteEntry>,
    commits: Vec<PaletteEntry>,
    searching: bool,
    entries: Vec<PaletteEntry>,
    repository: Option<PaletteRepository>,
}

impl CommandPalette {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn active(&self, count: usize) -> Option<usize> {
        count.checked_sub(1).map(|last| self.active.min(last))
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.active = 0;
        self.generation += 1;
        self.files.clear();
        self.commits.clear();
        self.searching = false;
    }

    pub fn step(&mut self, step: HighlightStep, count: usize) {
        let Some(current) = self.active(count) else {
            return;
        };
        self.active = match step {
            HighlightStep::First => 0,
            HighlightStep::Last => count - 1,
            HighlightStep::Next => (current + 1) % count,
            HighlightStep::Previous => (current + count - 1) % count,
        };
    }

    pub fn clear(&mut self) {
        self.set_query(String::new());
        self.session += 1;
        self.listing = FileListing::Unasked;
        self.entries.clear();
        self.repository = None;
    }

    pub fn entries(&self) -> &[PaletteEntry] {
        &self.entries
    }

    pub fn repository(&self) -> Option<PaletteRepository> {
        self.repository
    }

    pub fn active_entry(&self) -> Option<&PaletteEntry> {
        self.entries.get(self.active(self.entries.len())?)
    }

    pub fn set_entries(
        &mut self,
        entries: Vec<PaletteEntry>,
        repository: Option<PaletteRepository>,
    ) {
        let held = self.entries.get(self.active).filter(|_| self.active > 0);
        if let Some(position) =
            held.and_then(|held| entries.iter().position(|entry| entry.key == held.key))
        {
            self.active = position;
        }
        self.entries = entries;
        self.repository = repository;
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn files(&self) -> &[PaletteEntry] {
        &self.files
    }

    pub fn commits(&self) -> &[PaletteEntry] {
        &self.commits
    }

    pub fn searching(&self) -> bool {
        self.searching || self.listing == FileListing::Loading
    }

    pub fn begin_commits(&mut self) {
        self.searching = true;
    }

    pub fn apply_commits(&mut self, generation: u64, commits: Vec<PaletteEntry>) -> bool {
        let current = generation == self.generation;
        if current {
            self.commits = commits;
        }
        current
    }

    pub fn finish_commits(&mut self, generation: u64) {
        if generation == self.generation {
            self.searching = false;
        }
    }

    pub fn apply_files(&mut self, generation: u64, files: Vec<PaletteEntry>) -> bool {
        let current = generation == self.generation;
        if current {
            self.files = files;
        }
        current
    }

    pub fn listing(&self) -> &FileListing {
        &self.listing
    }

    pub fn set_listing(&mut self, session: u64, listing: FileListing) -> bool {
        let current = session == self.session;
        if current {
            self.listing = listing;
        }
        current
    }

    pub fn uses(&self) -> &BTreeMap<String, u32> {
        &self.uses
    }

    pub fn merge_uses(&mut self, stored: BTreeMap<String, u32>) {
        for (key, stored) in stored {
            if let Some(count) = self.uses.get_mut(&key) {
                *count = (*count).max(stored);
            } else if self.make_room(stored) {
                self.uses.insert(key, stored);
            }
        }
    }

    pub fn count_use(&mut self, key: &str) {
        if !self.uses.contains_key(key) {
            self.make_room(u32::MAX);
        }
        let count = self.uses.entry(key.to_owned()).or_default();
        *count = count.saturating_add(1);
    }

    fn make_room(&mut self, newcomer: u32) -> bool {
        if self.uses.len() < PALETTE_USE_LIMIT {
            return true;
        }
        let least = self.uses.iter().min_by_key(|(_, count)| **count);
        let least = least.filter(|(_, count)| **count < newcomer).map(|(key, _)| key.clone());
        least.is_some_and(|least| self.uses.remove(&least).is_some())
    }
}

pub const PALETTE_RESULT_LIMIT: usize = 8;
pub const PALETTE_USE_LIMIT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteScope {
    All,
    Refs,
    Commits,
    Files,
    PullRequests,
    Commands,
}

const SCOPE_PREFIXES: [(char, PaletteScope); 5] = [
    ('@', PaletteScope::Refs),
    ('#', PaletteScope::Commits),
    ('/', PaletteScope::Files),
    ('!', PaletteScope::PullRequests),
    ('>', PaletteScope::Commands),
];

impl PaletteScope {
    pub fn split(query: &str) -> (Self, &str) {
        let query = query.trim_start();
        for (prefix, scope) in SCOPE_PREFIXES {
            if let Some(rest) = query.strip_prefix(prefix) {
                return (scope, rest.trim());
            }
        }
        (Self::All, query.trim())
    }

    fn admits(self, scope: Self) -> bool {
        self == Self::All || self == scope
    }

    fn searches(self, scope: Self, term: &str) -> bool {
        self == scope
            || self == Self::All && term.chars().count() >= theme::PALETTE_HISTORY_MIN_CHARS
    }

    pub fn searches_commits(self, term: &str) -> bool {
        self.searches(Self::Commits, term)
    }

    pub fn searches_files(self, term: &str) -> bool {
        self.searches(Self::Files, term)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteAction {
    Settings,
    RepositorySettings,
    Dashboard,
    Repository,
    BranchForm,
    LaunchWorker,
    CodeSearch,
    SplitChanges,
    Agents(AgentsMode),
    Surface(RepositorySurface),
    Operation(OperationAction),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteNeed {
    Nothing,
    Repository,
    Remote,
    Branch,
    Operation(OperationAction),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteRepository {
    Loading,
    Ready { remote: bool, branch: bool, offered: OfferedOperations, kind: RepositoryKind },
}

impl PaletteNeed {
    fn unmet(self, repository: Option<PaletteRepository>) -> Option<::texts::Text> {
        match (self, repository) {
            (Self::Nothing | Self::Operation(_), _) => None,
            (_, None) => Some(copy::PALETTE_REASON_NO_REPOSITORY),
            (_, Some(PaletteRepository::Loading)) => Some(copy::PALETTE_REASON_LOADING),
            (Self::Remote | Self::Branch, Some(PaletteRepository::Ready { remote: false, .. })) => {
                Some(copy::PALETTE_REASON_NO_REMOTE)
            }
            (Self::Branch, Some(PaletteRepository::Ready { branch: false, .. })) => {
                Some(copy::MENU_REASON_NO_CURRENT_BRANCH)
            }
            (_, Some(PaletteRepository::Ready { .. })) => None,
        }
    }
}

struct ActionSpec {
    action: PaletteAction,
    key: &'static str,
    label: ::texts::Text,
    need: PaletteNeed,
}

const fn action(
    action: PaletteAction,
    key: &'static str,
    label: ::texts::Text,
    need: PaletteNeed,
) -> ActionSpec {
    ActionSpec { action, key, label, need }
}

const fn operation(
    stopped: OperationAction,
    key: &'static str,
    label: ::texts::Text,
) -> ActionSpec {
    action(PaletteAction::Operation(stopped), key, label, PaletteNeed::Operation(stopped))
}

const ACTIONS: [ActionSpec; 28] = [
    operation(OperationAction::Continue, "action-continue", copy::PALETTE_ACTION_CONTINUE),
    operation(OperationAction::Skip, "action-skip", copy::PALETTE_ACTION_SKIP),
    operation(OperationAction::Abort, "action-abort", copy::PALETTE_ACTION_ABORT),
    operation(OperationAction::Forget, "action-forget", copy::PALETTE_ACTION_FORGET),
    operation(OperationAction::Conflicts, "action-conflicts", copy::COMMON_RESOLVE_CONFLICTS),
    action(
        PaletteAction::SplitChanges,
        "action-split-changes",
        copy::PALETTE_ACTION_SPLIT,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::CodeSearch,
        "action-code-search",
        copy::PALETTE_ACTION_CODE_SEARCH,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::RepositorySettings,
        "action-repository-settings",
        copy::PALETTE_ACTION_REPOSITORY_SETTINGS,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Dashboard,
        "action-dashboard",
        copy::PALETTE_ACTION_DASHBOARD,
        PaletteNeed::Nothing,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::PullRequests),
        "action-pull-requests",
        copy::PALETTE_ACTION_REPOSITORY_PULL_REQUESTS,
        PaletteNeed::Remote,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Issues),
        "action-issues",
        copy::PALETTE_ACTION_ISSUES,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Stack),
        "action-stack",
        copy::PALETTE_ACTION_STACK,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::BranchForm,
        "action-branch",
        copy::COMMON_NEW_BRANCH,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Management(ManagementTab::Stashes)),
        "action-stash",
        copy::ACTION_STASH_CHANGES,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::HistoryPurge),
        "action-history-purge",
        copy::PALETTE_ACTION_HISTORY_PURGE,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::LaunchWorker,
        "action-launch-worker",
        copy::PALETTE_ACTION_LAUNCH_WORKER,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Fit(LocalChange::Unfinished)),
        "action-fit-unfinished",
        copy::PALETTE_ACTION_FIT_UNFINISHED,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Fit(LocalChange::Branch)),
        "action-fit-branch",
        copy::PALETTE_ACTION_FIT_BRANCH,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::BranchReview),
        "action-branch-review",
        copy::PALETTE_ACTION_BRANCH_REVIEW,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Releases),
        "action-release",
        copy::PALETTE_ACTION_RELEASE,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Management(ManagementTab::Remotes)),
        "action-remotes",
        copy::PALETTE_ACTION_REMOTES,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Management(ManagementTab::Submodules)),
        "action-submodules",
        copy::PALETTE_ACTION_SUBMODULES,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Management(ManagementTab::Subtrees)),
        "action-subtrees",
        copy::PALETTE_ACTION_SUBTREES,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Management(ManagementTab::BranchHealth)),
        "action-branch-health",
        copy::PALETTE_ACTION_BRANCH_HEALTH,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Management(ManagementTab::TeamDocuments)),
        "action-team-documents",
        copy::PALETTE_ACTION_TEAM_DOCUMENTS,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Management(ManagementTab::Worktrees)),
        "action-worktrees",
        copy::PALETTE_ACTION_WORKTREES,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Discards),
        "action-discards",
        copy::PALETTE_ACTION_DISCARDS,
        PaletteNeed::Repository,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Bisect),
        "action-bisect",
        copy::PALETTE_ACTION_BISECT,
        PaletteNeed::Repository,
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteTarget {
    Command(&'static str),
    Action(PaletteAction),
    Repository(PathBuf),
    Ref { id: String, counted: String },
    PullRequest(Box<PullRequestRowView>),
    File(String),
    Commit(String),
    HistorySearch(String),
}

fn agents_key(mode: AgentsMode) -> String {
    format!("action-agents-{}", mode.label())
}

impl PaletteTarget {
    pub fn use_key(&self) -> Option<String> {
        match self {
            Self::Command(id) => Some((*id).to_owned()),
            Self::Action(PaletteAction::Agents(mode)) => Some(agents_key(*mode)),
            Self::Action(action) => {
                ACTIONS.iter().find(|spec| spec.action == *action).map(|spec| spec.key.to_owned())
            }
            Self::Repository(path) => path.to_str().map(str::to_owned),
            Self::Ref { counted, .. } => Some(counted.clone()),
            Self::PullRequest(row) => Some(row.key.clone()),
            Self::File(_) | Self::Commit(_) | Self::HistorySearch(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub key: String,
    pub section: &'static str,
    pub label: String,
    pub matched: Vec<Range<usize>>,
    pub detail: Option<String>,
    pub tokens: Vec<String>,
    pub target: PaletteTarget,
    pub disabled_reason: Option<&'static str>,
    pub misspelled: bool,
}

pub struct PaletteSources<'a> {
    pub registry: &'a ShortcutRegistry,
    pub repositories: &'a [RowView],
    pub refs: &'a [RefRowView],
    pub refs_repository: Option<&'a Path>,
    pub pull_requests: &'a [&'a PullRequestRowView],
    pub files: &'a [PaletteEntry],
    pub commits: &'a [PaletteEntry],
    pub uses: &'a BTreeMap<String, u32>,
    pub repository: Option<PaletteRepository>,
}

impl PaletteEntry {
    pub(super) fn new(
        key: &str,
        section: &'static str,
        label: String,
        matched: PaletteMatch,
        target: PaletteTarget,
    ) -> Self {
        Self {
            key: key.to_owned(),
            section,
            label,
            misspelled: matched.errors > 0,
            matched: matched.ranges,
            detail: None,
            tokens: Vec::new(),
            target,
            disabled_reason: None,
        }
    }
}

fn matched_any(
    needle: &Needle,
    label: &str,
    others: &[&str],
    misspellings: bool,
) -> Option<PaletteMatch> {
    needle.search(label, misspellings).or_else(|| {
        others
            .iter()
            .find_map(|value| needle.search(value, misspellings))
            .map(|found| PaletteMatch { errors: found.errors, ranges: Vec::new() })
    })
}

fn command_need(id: &str, group: &str, context: Option<&str>) -> PaletteNeed {
    let repository = group == copy::SHORTCUT_GROUP_REPO_ACTIONS && id != REFRESH_REPOSITORY_ID
        || context == Some(REPOSITORY_CONTEXT);
    match id {
        FETCH_REPOSITORY_ID => PaletteNeed::Remote,
        PULL_REPOSITORY_ID | PUSH_REPOSITORY_ID => PaletteNeed::Branch,
        _ if repository => PaletteNeed::Repository,
        _ => PaletteNeed::Nothing,
    }
}

fn write_action(target: &PaletteTarget) -> Option<WriteAction> {
    match target {
        PaletteTarget::Command(id) => match *id {
            COMMIT_STAGED_ID => Some(WriteAction::Commit),
            STAGE_SELECTED_ID | UNSTAGE_SELECTED_ID => Some(WriteAction::Stage),
            UNDO_REPOSITORY_ID | REDO_REPOSITORY_ID => Some(WriteAction::Undo),
            MOVE_COMMIT_UP_ID | MOVE_COMMIT_DOWN_ID => Some(WriteAction::Rewrite),
            PULL_REPOSITORY_ID => Some(WriteAction::Pull),
            _ => None,
        },
        PaletteTarget::Action(action) => match action {
            PaletteAction::BranchForm => Some(WriteAction::Branch),
            PaletteAction::LaunchWorker => Some(WriteAction::Agent),
            PaletteAction::Surface(RepositorySurface::Discards) => Some(WriteAction::Stage),
            PaletteAction::Surface(RepositorySurface::Stack) => Some(WriteAction::Stack),
            PaletteAction::Surface(RepositorySurface::HistoryPurge | RepositorySurface::Bisect) => {
                Some(WriteAction::Rebase)
            }
            PaletteAction::Surface(RepositorySurface::Management(ManagementTab::Stashes)) => {
                Some(WriteAction::Stash)
            }
            _ => None,
        },
        PaletteTarget::Repository(_)
        | PaletteTarget::Ref { .. }
        | PaletteTarget::PullRequest(_)
        | PaletteTarget::File(_)
        | PaletteTarget::Commit(_)
        | PaletteTarget::HistorySearch(_) => None,
    }
}

struct CommandRow {
    key: String,
    label: String,
    group: Option<&'static str>,
    target: PaletteTarget,
    tokens: Vec<String>,
    need: PaletteNeed,
}

fn commands(sources: &PaletteSources<'_>, needle: &Needle) -> Vec<PaletteEntry> {
    let platform = sources.registry.platform();
    let registered = sources.registry.commands().into_iter().map(|command| CommandRow {
        key: command.id.to_owned(),
        label: command.label.to_owned(),
        group: Some(command.group.as_str()),
        target: PaletteTarget::Command(command.id),
        tokens: command.tokens(platform).iter().map(ToString::to_string).collect(),
        need: command_need(command.id, command.group.as_str(), command.context),
    });
    let (offered, kind) = match sources.repository {
        Some(PaletteRepository::Ready { offered, kind, .. }) => (offered, kind),
        _ => (OfferedOperations::default(), RepositoryKind::default()),
    };
    let shown = ACTIONS.iter().filter(|spec| match spec.need {
        PaletteNeed::Operation(stopped) => is_offered(offered, stopped),
        _ => true,
    });
    let actions = shown.map(|spec| CommandRow {
        key: spec.key.to_owned(),
        label: spec.label.to_owned(),
        group: None,
        target: PaletteTarget::Action(spec.action),
        tokens: Vec::new(),
        need: spec.need,
    });
    let agents = AgentsMode::EVERY.into_iter().map(|mode| CommandRow {
        key: agents_key(mode),
        label: copy::palette_action_agents(mode.label()),
        group: None,
        target: PaletteTarget::Action(PaletteAction::Agents(mode)),
        tokens: Vec::new(),
        need: PaletteNeed::Nothing,
    });
    let mut ranked: Vec<_> = registered
        .chain(actions)
        .chain(agents)
        .filter_map(|row| {
            let matched = matched_any(needle, &row.label, row.group.as_slice(), true)?;
            let errors = matched.errors;
            let section = copy::PALETTE_SECTION_COMMANDS;
            let mut found =
                PaletteEntry::new(&row.key, section.as_str(), row.label, matched, row.target);
            found.tokens = row.tokens;
            found.disabled_reason = kind
                .refusal_for(write_action(&found.target))
                .or_else(|| row.need.unmet(sources.repository))
                .map(|text| text.as_str());
            Some((errors, found))
        })
        .collect();
    ranked.sort_by_key(|(errors, found)| (*errors, Reverse(sources.uses.get(&found.key))));
    ranked.into_iter().map(|(_, found)| found).collect()
}

fn best<'a, T>(
    rows: impl Iterator<Item = &'a T>,
    used: impl Fn(&T) -> Option<u32>,
    matched: impl Fn(&T, bool) -> Option<PaletteMatch>,
    build: impl Fn(&T, PaletteMatch) -> PaletteEntry,
) -> Vec<PaletteEntry>
where
    T: 'a,
{
    let mut rows: Vec<_> = rows.collect();
    rows.sort_by_cached_key(|row| Reverse(used(row)));
    let mut ranked = Ranked::default();
    for row in rows {
        if ranked.is_full() {
            break;
        }
        if let Some(found) = matched(row, ranked.wants_misspellings()) {
            ranked.keep(found.errors, || (row, found));
        }
    }
    ranked.values().map(|(row, found)| build(row, found.clone())).collect()
}

fn repositories(
    rows: &[RowView],
    needle: &Needle,
    uses: &BTreeMap<String, u32>,
) -> Vec<PaletteEntry> {
    best(
        rows.iter(),
        |row| uses.get(&row.path).copied(),
        |row, misspellings| {
            matched_any(needle, &row.title, &[&row.display_path, &row.path], misspellings)
        },
        |row, matched| {
            let target = PaletteTarget::Repository(PathBuf::from(&row.path));
            let section = copy::COMMON_REPOSITORIES;
            let mut found =
                PaletteEntry::new(&row.path, section.as_str(), row.title.clone(), matched, target);
            found.detail = Some(row.display_path.clone());
            found
        },
    )
}

fn ref_key(repository: Option<&Path>, id: &str) -> String {
    match repository {
        Some(repository) => format!("{}:{id}", repository.display()),
        None => id.to_owned(),
    }
}

fn refs(
    rows: &[RefRowView],
    repository: Option<&Path>,
    needle: &Needle,
    uses: &BTreeMap<String, u32>,
) -> Vec<PaletteEntry> {
    best(
        rows.iter(),
        |row| uses.get(&ref_key(repository, &row.id)).copied(),
        |row, misspellings| needle.search(&row.label, misspellings),
        |row, matched| {
            let key = ref_key(repository, &row.id);
            let target = PaletteTarget::Ref { id: row.id.clone(), counted: key.clone() };
            PaletteEntry::new(
                &key,
                copy::PALETTE_SECTION_REFS.as_str(),
                row.label.clone(),
                matched,
                target,
            )
        },
    )
}

fn pull_request_label(row: &PullRequestRowView) -> String {
    format!("{} {}", row.reference, row.title)
}

fn pull_requests(
    rows: &[&PullRequestRowView],
    needle: &Needle,
    uses: &BTreeMap<String, u32>,
) -> Vec<PaletteEntry> {
    best(
        rows.iter().copied(),
        |row| uses.get(&row.key).copied(),
        |row, misspellings| {
            matched_any(needle, &pull_request_label(row), &[&row.repository], misspellings)
        },
        |row, matched| {
            let target = PaletteTarget::PullRequest(Box::new(row.clone()));
            let section = copy::COMMON_PULL_REQUESTS;
            let mut found = PaletteEntry::new(
                &row.key,
                section.as_str(),
                pull_request_label(row),
                matched,
                target,
            );
            found.detail = Some(row.repository.clone());
            found
        },
    )
}

fn history_search(term: &str) -> PaletteEntry {
    PaletteEntry::new(
        "history-search",
        copy::COMMON_COMMITS.as_str(),
        copy::PALETTE_SHOW_ALL_IN_HISTORY.to_owned(),
        PaletteMatch::default(),
        PaletteTarget::HistorySearch(term.to_owned()),
    )
}

fn lead_with_most_used(entries: &mut [PaletteEntry], uses: &BTreeMap<String, u32>) {
    let used = |entry: &PaletteEntry| {
        uses.get(&entry.key).copied().filter(|_| entry.disabled_reason.is_none())
    };
    entries.sort_by_key(|entry| Reverse(used(entry)));
    for entry in entries.iter_mut().take_while(|entry| used(entry).is_some()) {
        entry.section = copy::PALETTE_SECTION_MOST_USED.as_str();
    }
}

pub fn palette_entries(sources: &PaletteSources<'_>, query: &str) -> Vec<PaletteEntry> {
    let (scope, term) = PaletteScope::split(query);
    let needle = Needle::new(term);
    let mut entries = Vec::new();
    if scope.admits(PaletteScope::Commands) {
        entries.extend(commands(sources, &needle));
    }
    if scope == PaletteScope::All {
        entries.extend(repositories(sources.repositories, &needle, sources.uses));
    }
    if scope.admits(PaletteScope::Refs) {
        entries.extend(refs(sources.refs, sources.refs_repository, &needle, sources.uses));
    }
    if scope.admits(PaletteScope::PullRequests) {
        entries.extend(pull_requests(sources.pull_requests, &needle, sources.uses));
    }
    if scope.searches_files(term) {
        entries.extend_from_slice(sources.files);
    }
    if scope.searches_commits(term) {
        entries.extend_from_slice(sources.commits);
    }
    entries.sort_by_key(|entry| entry.misspelled);
    let ready = matches!(sources.repository, Some(PaletteRepository::Ready { .. }));
    let exact = entries.partition_point(|entry| !entry.misspelled);
    for entry in &mut entries[exact..] {
        entry.section = copy::PALETTE_SECTION_SIMILAR.as_str();
    }
    if scope == PaletteScope::All && term.is_empty() {
        lead_with_most_used(&mut entries, sources.uses);
    }
    if scope.searches_commits(term) && !term.is_empty() && ready {
        let mut search = history_search(term);
        if exact == 0 && !entries.is_empty() {
            search.section = copy::PALETTE_SECTION_SIMILAR.as_str();
            entries.push(search);
        } else {
            entries.insert(exact, search);
        }
    }
    entries
}
