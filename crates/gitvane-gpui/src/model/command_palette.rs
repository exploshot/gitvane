use std::path::PathBuf;

use super::{AgentsMode, PullRequestRowView, RefRowView, RepositorySurface, RowView};
use crate::copy;
use crate::shortcuts::ShortcutRegistry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteStep {
    Previous,
    Next,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CommandPalette {
    query: String,
    active: usize,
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
    }

    pub fn step(&mut self, step: PaletteStep, count: usize) {
        let Some(current) = self.active(count) else {
            return;
        };
        self.active = match step {
            PaletteStep::Next => (current + 1) % count,
            PaletteStep::Previous => (current + count - 1) % count,
        };
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

pub const PALETTE_RESULT_LIMIT: usize = 8;
const COMMAND_PREFIX: char = '>';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteAction {
    Settings,
    RepositorySettings,
    Dashboard,
    Repository,
    BranchForm,
    LaunchWorker,
    CodeSearch,
    Agents(AgentsMode),
    Surface(RepositorySurface),
}

struct ActionSpec {
    action: PaletteAction,
    key: &'static str,
    label: &'static str,
    needs_repository: bool,
}

const fn action(
    action: PaletteAction,
    key: &'static str,
    label: &'static str,
    needs_repository: bool,
) -> ActionSpec {
    ActionSpec { action, key, label, needs_repository }
}

const ACTIONS: [ActionSpec; 15] = [
    action(PaletteAction::CodeSearch, "action-code-search", copy::PALETTE_ACTION_CODE_SEARCH, true),
    action(
        PaletteAction::RepositorySettings,
        "action-repository-settings",
        copy::PALETTE_ACTION_REPOSITORY_SETTINGS,
        true,
    ),
    action(PaletteAction::Dashboard, "action-dashboard", copy::PALETTE_ACTION_DASHBOARD, false),
    action(
        PaletteAction::Surface(RepositorySurface::PullRequests),
        "action-pull-requests",
        copy::PALETTE_ACTION_REPOSITORY_PULL_REQUESTS,
        true,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Issues),
        "action-issues",
        copy::PALETTE_ACTION_ISSUES,
        true,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Stack),
        "action-stack",
        copy::PALETTE_ACTION_STACK,
        true,
    ),
    action(PaletteAction::BranchForm, "action-branch", copy::PALETTE_ACTION_BRANCH, true),
    action(
        PaletteAction::Surface(RepositorySurface::Stashes),
        "action-stash",
        copy::ACTION_STASH_CHANGES,
        true,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::HistoryPurge),
        "action-history-purge",
        copy::PALETTE_ACTION_HISTORY_PURGE,
        true,
    ),
    action(
        PaletteAction::LaunchWorker,
        "action-launch-worker",
        copy::PALETTE_ACTION_LAUNCH_WORKER,
        true,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::BranchReview),
        "action-branch-review",
        copy::PALETTE_ACTION_BRANCH_REVIEW,
        true,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Releases),
        "action-release",
        copy::PALETTE_ACTION_RELEASE,
        true,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Worktrees),
        "action-worktrees",
        copy::PALETTE_ACTION_WORKTREES,
        true,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Discards),
        "action-discards",
        copy::PALETTE_ACTION_DISCARDS,
        true,
    ),
    action(
        PaletteAction::Surface(RepositorySurface::Bisect),
        "action-bisect",
        copy::PALETTE_ACTION_BISECT,
        true,
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteTarget {
    Command(&'static str),
    Action(PaletteAction),
    Repository(PathBuf),
    Ref(String),
    PullRequest(Box<PullRequestRowView>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub key: String,
    pub section: &'static str,
    pub label: String,
    pub detail: Option<String>,
    pub tokens: Vec<String>,
    pub target: PaletteTarget,
    pub disabled_reason: Option<&'static str>,
}

pub struct PaletteSources<'a> {
    pub registry: &'a ShortcutRegistry,
    pub repositories: &'a [RowView],
    pub refs: &'a [RefRowView],
    pub pull_requests: &'a [PullRequestRowView],
    pub repository_open: bool,
}

fn matches(term: &str, values: &[&str]) -> bool {
    term.is_empty() || values.iter().any(|value| value.to_lowercase().contains(term))
}

fn entity(
    key: &str,
    section: &'static str,
    label: String,
    detail: Option<String>,
    target: PaletteTarget,
) -> PaletteEntry {
    PaletteEntry {
        key: key.to_owned(),
        section,
        label,
        detail,
        tokens: Vec::new(),
        target,
        disabled_reason: None,
    }
}

pub fn palette_entries(sources: &PaletteSources<'_>, query: &str) -> Vec<PaletteEntry> {
    let (commands_only, query) = match query.trim_start().strip_prefix(COMMAND_PREFIX) {
        Some(rest) => (true, rest),
        None => (false, query),
    };
    let term = query.trim().to_lowercase();
    let platform = sources.registry.platform();
    let commands = sources.registry.commands(query).into_iter().map(|command| PaletteEntry {
        key: command.id.to_owned(),
        section: copy::PALETTE_SECTION_COMMANDS,
        label: command.label.to_owned(),
        detail: None,
        tokens: command.tokens(platform).iter().map(ToString::to_string).collect(),
        target: PaletteTarget::Command(command.id),
        disabled_reason: None,
    });
    let actions =
        ACTIONS.iter().filter(|spec| matches(&term, &[spec.label])).map(|spec| PaletteEntry {
            disabled_reason: (spec.needs_repository && !sources.repository_open)
                .then_some(copy::PALETTE_REASON_NO_REPOSITORY),
            ..entity(
                spec.key,
                copy::PALETTE_SECTION_ACTIONS,
                spec.label.to_owned(),
                None,
                PaletteTarget::Action(spec.action),
            )
        });
    let agent_actions = AgentsMode::EVERY
        .into_iter()
        .map(|mode| (mode, format!("{}{}", copy::PALETTE_ACTION_AGENTS_PREFIX, mode.label())))
        .filter(|(_, label)| matches(&term, &[label]))
        .map(|(mode, label)| {
            entity(
                &format!("action-agents-{}", mode.label()),
                copy::PALETTE_SECTION_ACTIONS,
                label,
                None,
                PaletteTarget::Action(PaletteAction::Agents(mode)),
            )
        });
    let entity_limit = if commands_only { 0 } else { PALETTE_RESULT_LIMIT };
    let repositories = sources
        .repositories
        .iter()
        .filter(|row| matches(&term, &[&row.title, &row.display_path, &row.path]))
        .take(entity_limit)
        .map(|row| {
            entity(
                &row.path,
                copy::PALETTE_SECTION_REPOSITORIES,
                row.title.clone(),
                Some(row.display_path.clone()),
                PaletteTarget::Repository(PathBuf::from(&row.path)),
            )
        });
    let refs =
        sources.refs.iter().filter(|row| matches(&term, &[&row.label])).take(entity_limit).map(
            |row| {
                entity(
                    &row.id,
                    copy::PALETTE_SECTION_REFS,
                    row.label.clone(),
                    None,
                    PaletteTarget::Ref(row.id.clone()),
                )
            },
        );
    let pull_requests = sources
        .pull_requests
        .iter()
        .filter(|row| matches(&term, &[&row.title, &row.reference, &row.repository]))
        .take(entity_limit)
        .map(|row| {
            entity(
                &row.key,
                copy::PALETTE_SECTION_PULL_REQUESTS,
                format!("{} {}", row.reference, row.title),
                Some(row.repository.clone()),
                PaletteTarget::PullRequest(Box::new(row.clone())),
            )
        });
    commands
        .chain(actions)
        .chain(agent_actions)
        .chain(repositories)
        .chain(refs)
        .chain(pull_requests)
        .collect()
}
