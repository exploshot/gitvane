use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::{
    FetchOutcome, FetchRequest, JobId, PullOutcome, PullPolicy, PullRefusalReason, PullRequest,
    PullStatus, PushOutcome, PushRequest, PushWarning, RemoteEntry, RepositoryCommandOptions,
    RepositoryEndpoint, RepositoryUnavailableReason, parse_repository_endpoint,
};
use workspace_runtime::transport::{TransportOperation, TransportResult};

use super::management::{ManagementAction, ManagementTab};
use super::operations::OperationAction;
use crate::copy;
use crate::element_ids;
use crate::messages::MessageSeverity;
use crate::model::unavailable_reason;
use crate::shortcuts;

type Planned<T> = std::result::Result<T, CommandRefusal>;

const DEFAULT_REMOTE: &str = "origin";
const SHA1_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;
const PULL_JOB_QUERY_PREFIX: &str = "repository-pull:";
const JOB_SEQUENCE: u32 = 0;
const SIDEBAR_FETCH_PRUNE: bool = true;
const SIDEBAR_FETCH_TAGS: bool = true;
const REASON_PATH_NOT_UTF8: &str = "path is not valid UTF-8";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Fetch,
    Pull,
    Push,
}

impl CommandKind {
    pub const ALL: [Self; 3] = [Self::Fetch, Self::Pull, Self::Push];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Pull => "pull",
            Self::Push => "push",
        }
    }

    pub fn shortcut_id(self) -> &'static str {
        match self {
            Self::Fetch => shortcuts::FETCH_REPOSITORY_ID,
            Self::Pull => shortcuts::PULL_REPOSITORY_ID,
            Self::Push => shortcuts::PUSH_REPOSITORY_ID,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fetch => copy::COMMAND_FETCH,
            Self::Pull => copy::COMMAND_PULL,
            Self::Push => copy::COMMAND_PUSH,
        }
    }

    pub fn run_label(self) -> &'static str {
        match self {
            Self::Fetch => copy::COMMAND_RUN_FETCH,
            Self::Pull => copy::COMMAND_RUN_PULL,
            Self::Push => copy::COMMAND_RUN_PUSH,
        }
    }

    pub fn job(self) -> &'static str {
        match self {
            Self::Fetch => copy::JOB_FETCHING,
            Self::Pull => copy::JOB_PULLING,
            Self::Push => copy::JOB_PUSHING,
        }
    }

    pub fn failure(self, error: &Error) -> &'static str {
        match (self, error) {
            (Self::Push, Error::PushHookRejected { .. }) => copy::PUSH_HOOK_REJECTED,
            (Self::Fetch, _) => copy::FETCH_FAILED,
            (Self::Pull, _) => copy::PULL_FAILED,
            (Self::Push, _) => copy::PUSH_FAILED,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Refresh,
    Commit,
    Branch,
    Settings,
}

impl ToolbarAction {
    pub const ALL: [Self; 4] = [Self::Refresh, Self::Commit, Self::Branch, Self::Settings];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Refresh => element_ids::SLUG_REFRESH,
            Self::Commit => element_ids::SLUG_COMMIT,
            Self::Branch => element_ids::SLUG_BRANCHES,
            Self::Settings => element_ids::SLUG_SETTINGS,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Refresh => copy::REPOSITORY_REFRESH,
            Self::Commit => copy::TOOLBAR_COMMIT,
            Self::Branch => copy::MANAGE_BRANCHES,
            Self::Settings => copy::REPOSITORY_SETTINGS,
        }
    }

    pub fn shortcut_id(self) -> Option<&'static str> {
        match self {
            Self::Refresh => Some(shortcuts::REFRESH_REPOSITORY_ID),
            Self::Commit => Some(shortcuts::COMMIT_STAGED_ID),
            Self::Branch | Self::Settings => None,
        }
    }

    pub fn enabled(self, readiness: ToolbarReadiness) -> bool {
        match self {
            Self::Refresh => readiness.ready,
            Self::Commit | Self::Branch => readiness.idle(),
            Self::Settings => readiness.ready,
        }
    }

    pub fn labelled(self, compact: bool) -> bool {
        match self {
            Self::Refresh => !compact,
            Self::Commit | Self::Branch => true,
            Self::Settings => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarMenu {
    Branch,
    Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolbarReadiness {
    pub ready: bool,
    pub running: Option<CommandKind>,
}

impl ToolbarReadiness {
    pub fn idle(self) -> bool {
        self.ready && self.running.is_none()
    }
}

impl ToolbarMenu {
    pub fn enabled(self, readiness: ToolbarReadiness) -> bool {
        match self {
            Self::Branch => readiness.ready,
            Self::Network => readiness.idle(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitcherMenu {
    Repository,
    Branch,
    Remotes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuChoice {
    Operation(OperationAction),
    Management(ManagementAction),
    Command(CommandAction),
    CompareWithCurrent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Toggle(ToolbarMenu),
    Dismiss,
    Pick(MenuChoice),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub slug: String,
    pub label: String,
    pub choice: MenuChoice,
    pub destructive: bool,
}

impl MenuItem {
    fn new(slug: &str, label: &str, choice: MenuChoice) -> Self {
        Self { slug: slug.to_owned(), label: label.to_owned(), choice, destructive: false }
    }
}

impl ToolbarMenu {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Branch => element_ids::SLUG_BRANCH_MENU,
            Self::Network => element_ids::SLUG_NETWORK_MENU,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Branch => copy::BRANCH_MENU,
            Self::Network => copy::NETWORK_MENU,
        }
    }

    pub fn items(self) -> Vec<MenuItem> {
        let branches = MenuChoice::Management(ManagementAction::Open(ManagementTab::Branches));
        match self {
            Self::Branch => vec![
                MenuItem::new(element_ids::SLUG_MENU_NEW_BRANCH, copy::MENU_NEW_BRANCH, branches),
                MenuItem::new(
                    element_ids::OPERATION_INTEGRATE_SLUG,
                    copy::OPS_INTEGRATE,
                    MenuChoice::Operation(OperationAction::Integrate),
                ),
                MenuItem::new(
                    element_ids::OPERATION_MERGE_SLUG,
                    copy::OPS_MERGE,
                    MenuChoice::Operation(OperationAction::Merge),
                ),
                MenuItem::new(
                    element_ids::OPERATION_CHERRY_PICK_SLUG,
                    copy::OPS_CHERRY_PICK,
                    MenuChoice::Operation(OperationAction::CherryPick),
                ),
                MenuItem::new(
                    element_ids::OPERATION_REBASE_SLUG,
                    copy::MENU_REBASE_INTERACTIVE,
                    MenuChoice::Operation(OperationAction::Rebase),
                ),
                MenuItem::new(
                    element_ids::SLUG_MENU_COMPARE,
                    copy::MENU_COMPARE_WITH_CURRENT,
                    MenuChoice::CompareWithCurrent,
                ),
                MenuItem {
                    destructive: true,
                    ..MenuItem::new(
                        element_ids::SLUG_MENU_DELETE_BRANCH,
                        copy::MENU_DELETE_BRANCH,
                        branches,
                    )
                },
            ],
            Self::Network => {
                let runs = [CommandKind::Pull, CommandKind::Push].map(|kind| {
                    MenuItem::new(
                        &element_ids::menu_run_slug(kind.slug()),
                        kind.label(),
                        MenuChoice::Command(CommandAction::Run(kind)),
                    )
                });
                let options = CommandKind::ALL.map(|kind| {
                    MenuItem::new(
                        &element_ids::menu_options_slug(kind.slug()),
                        &copy::command_options_of(kind.label()),
                        MenuChoice::Command(CommandAction::Options(kind)),
                    )
                });
                runs.into_iter().chain(options).collect()
            }
        }
    }
}

pub fn remote_host_label(path: &Path) -> Result<Option<String>> {
    let text = path.to_str().ok_or_else(|| Error::RepositoryUriInvalid {
        input: path.to_string_lossy().into_owned(),
        reason: REASON_PATH_NOT_UTF8,
    })?;
    Ok(match parse_repository_endpoint(text)? {
        RepositoryEndpoint::Remote { host, port, path } => {
            Some(copy::remote_host(&host, port, &path))
        }
        RepositoryEndpoint::Local { .. } => None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryShortcut {
    Run(CommandKind),
    Commit,
    Stage,
    Unstage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandAction {
    Run(CommandKind),
    CancelPull,
    Options(CommandKind),
    CycleRemote,
    TogglePrune,
    ToggleTags,
    CyclePolicy,
    Submit,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandRefusal {
    Busy,
    OptionsUnavailable,
    NoBranch(CommandKind),
    NoRemote,
}

impl CommandRefusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::Busy => copy::COMMAND_BUSY,
            Self::OptionsUnavailable => copy::COMMAND_OPTIONS_UNAVAILABLE,
            Self::NoBranch(CommandKind::Pull) => copy::COMMAND_NO_BRANCH_PULL,
            Self::NoBranch(_) => copy::COMMAND_NO_BRANCH_PUSH,
            Self::NoRemote => copy::COMMAND_NO_REMOTE,
        }
    }
}

pub fn default_remote_name<'a>(
    remotes: &'a [RemoteEntry],
    remembered: Option<&str>,
) -> Option<&'a str> {
    let named = |name: &str| remotes.iter().find(|remote| remote.name == name);
    if let Some(remembered) = remembered.and_then(named) {
        return Some(&remembered.name);
    }
    if let Some(origin) = named(DEFAULT_REMOTE) {
        return Some(&origin.name);
    }
    match remotes {
        [only] => Some(&only.name),
        _ => None,
    }
}

fn next_remote(remotes: &[RemoteEntry], current: Option<&str>) -> Option<String> {
    let position = remotes.iter().position(|remote| Some(remote.name.as_str()) == current);
    let next = match position {
        Some(index) => remotes.get((index + 1) % remotes.len()),
        None => remotes.first(),
    };
    next.map(|remote| remote.name.clone())
}

fn next_policy(current: PullPolicy) -> PullPolicy {
    match current {
        PullPolicy::FastForwardOnly => PullPolicy::Merge,
        PullPolicy::Merge => PullPolicy::Rebase,
        PullPolicy::Rebase => PullPolicy::FastForwardOnly,
    }
}

pub fn policy_label(policy: PullPolicy) -> &'static str {
    match policy {
        PullPolicy::FastForwardOnly => copy::POLICY_FAST_FORWARD_ONLY,
        PullPolicy::Merge => copy::POLICY_MERGE,
        PullPolicy::Rebase => copy::POLICY_REBASE,
    }
}

pub fn command_unavailable(error: &Error) -> Option<RepositoryUnavailableReason> {
    unavailable_reason(error)
        .filter(|reason| !matches!(reason, RepositoryUnavailableReason::InvalidRepository))
}

fn valid_oid(value: &str) -> bool {
    matches!(value.len(), SHA1_HEX_LENGTH | SHA256_HEX_LENGTH)
        && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn invalid_outcome() -> Error {
    Error::Validation { reason: copy::COMMAND_OUTCOME_INVALID.to_owned() }
}

fn require(condition: bool) -> Result<()> {
    if condition { Ok(()) } else { Err(invalid_outcome()) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandReport {
    pub tone: MessageSeverity,
    pub summary: String,
    pub details: Vec<String>,
}

impl CommandReport {
    fn info(summary: String) -> Self {
        Self { tone: MessageSeverity::Info, summary, details: Vec::new() }
    }

    fn warning(summary: String) -> Self {
        Self { tone: MessageSeverity::Warning, summary, details: Vec::new() }
    }
}

#[derive(Debug, Clone)]
pub struct CommandPlan {
    pub kind: CommandKind,
    pub operation: TransportOperation,
    remote: Option<String>,
    branch: Option<String>,
    remotes: Vec<String>,
    policy: Option<PullPolicy>,
}

impl CommandPlan {
    pub fn report(&self, result: TransportResult) -> Result<CommandReport> {
        match (self.kind, result) {
            (CommandKind::Fetch, TransportResult::Fetch(outcome)) => self.fetch_report(outcome),
            (CommandKind::Pull, TransportResult::Pull(outcome)) => self.pull_report(&outcome),
            (CommandKind::Push, TransportResult::Push(outcome)) => self.push_report(outcome),
            _ => Err(invalid_outcome()),
        }
    }

    fn fetch_report(&self, outcome: FetchOutcome) -> Result<CommandReport> {
        require(self.remote.as_deref() == Some(outcome.remote_name.as_str()))?;
        require(outcome.updates.iter().all(|update| {
            !update.ref_name.is_empty() && valid_oid(&update.old_oid) && valid_oid(&update.new_oid)
        }))?;
        Ok(CommandReport::info(copy::fetch_done(&outcome.remote_name, outcome.updates.len())))
    }

    fn push_report(&self, outcome: PushOutcome) -> Result<CommandReport> {
        require(self.remote.as_deref() == Some(outcome.remote_name.as_str()))?;
        require(self.branch.as_deref() == Some(outcome.branch_name.as_str()))?;
        require(valid_oid(&outcome.local_oid) && valid_oid(&outcome.remote_oid))?;
        require(outcome.advertised_remote_oid.as_deref().is_none_or(valid_oid))?;
        let warnings = push_warning_lines(&outcome.warnings);
        let tone =
            if warnings.is_empty() { MessageSeverity::Info } else { MessageSeverity::Warning };
        Ok(CommandReport {
            tone,
            summary: copy::push_done(&outcome.branch_name, &outcome.remote_name),
            details: warnings,
        })
    }
}

fn pull_detail_lines(outcome: &PullOutcome) -> Vec<String> {
    [
        outcome.upstream_ref.as_deref().map(copy::pull_upstream),
        outcome.previous_oid.as_deref().map(copy::pull_previous),
        outcome.target_oid.as_deref().map(copy::pull_target),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn push_warning_lines(warnings: &[PushWarning]) -> Vec<String> {
    warnings
        .iter()
        .map(|warning| match warning {
            PushWarning::TrackingRefStale => copy::PUSH_TRACKING_REF_STALE.to_owned(),
            PushWarning::IgnoredHook { path } => copy::push_ignored_hook(path),
        })
        .collect()
}

fn refusal_line(reason: PullRefusalReason) -> &'static str {
    match reason {
        PullRefusalReason::MissingUpstream => copy::REFUSAL_MISSING_UPSTREAM,
        PullRefusalReason::DetachedHead => copy::REFUSAL_DETACHED_HEAD,
        PullRefusalReason::DirtyWorktree => copy::REFUSAL_DIRTY_WORKTREE,
        PullRefusalReason::OperationInProgress => copy::REFUSAL_OPERATION_IN_PROGRESS,
        PullRefusalReason::Diverged => copy::REFUSAL_DIVERGED,
        PullRefusalReason::HeadChanged => copy::REFUSAL_HEAD_CHANGED,
        PullRefusalReason::UnrelatedHistories => copy::REFUSAL_UNRELATED_HISTORIES,
    }
}

fn status_fits_policy(status: PullStatus, policy: PullPolicy) -> bool {
    match status {
        PullStatus::UpToDate
        | PullStatus::FastForwarded
        | PullStatus::Paused
        | PullStatus::Refused
        | PullStatus::Cancelled => true,
        PullStatus::Merged => policy == PullPolicy::Merge,
        PullStatus::Rebased => policy == PullPolicy::Rebase,
    }
}

impl CommandPlan {
    fn require_pull_identity(&self, outcome: &PullOutcome) -> Result<()> {
        let branch_matches = |name: &str| self.branch.as_deref() == Some(name);
        let remote_listed = |name: &str| self.remotes.iter().any(|remote| remote == name);
        require(outcome.branch_name.as_deref().is_none_or(branch_matches))?;
        require(outcome.remote_name.as_deref().is_none_or(remote_listed))?;
        require(
            outcome.status == PullStatus::Refused
                || (outcome.branch_name.is_some() && outcome.remote_name.is_some()),
        )
    }

    fn pull_report(&self, outcome: &PullOutcome) -> Result<CommandReport> {
        let policy = self.policy.ok_or_else(invalid_outcome)?;
        require(status_fits_policy(outcome.status, policy))?;
        self.require_pull_identity(outcome)?;
        require((outcome.status == PullStatus::Refused) == outcome.refusal_reason.is_some())?;
        let report = match (outcome.status, outcome.refusal_reason) {
            (PullStatus::UpToDate, _) => CommandReport::info(copy::PULL_UP_TO_DATE.to_owned()),
            (PullStatus::FastForwarded, _) => {
                CommandReport::info(copy::pull_done(copy::POLICY_FAST_FORWARD_ONLY))
            }
            (PullStatus::Merged, _) => CommandReport::info(copy::pull_done(copy::POLICY_MERGE)),
            (PullStatus::Rebased, _) => CommandReport::info(copy::pull_done(copy::POLICY_REBASE)),
            (PullStatus::Paused, _) => CommandReport::warning(copy::PULL_PAUSED.to_owned()),
            (PullStatus::Cancelled, _) => CommandReport::warning(copy::PULL_CANCELLED.to_owned()),
            (PullStatus::Refused, Some(reason)) => {
                CommandReport::warning(copy::pull_refusal(refusal_line(reason)))
            }
            (PullStatus::Refused, None) => return Err(invalid_outcome()),
        };
        Ok(CommandReport { details: pull_detail_lines(outcome), ..report })
    }
}

#[derive(Debug, Default)]
pub struct CommandsModel {
    options: Option<RepositoryCommandOptions>,
    draft: RepositoryCommandOptions,
    open: Option<CommandKind>,
    running: Option<CommandKind>,
    pull_job: Option<u64>,
}

impl CommandsModel {
    pub fn set_options(&mut self, options: RepositoryCommandOptions) {
        self.options = Some(options);
    }

    pub fn options(&self) -> Option<&RepositoryCommandOptions> {
        self.options.as_ref()
    }

    pub fn draft(&self) -> &RepositoryCommandOptions {
        &self.draft
    }

    pub fn open(&self) -> Option<CommandKind> {
        self.open
    }

    pub fn running(&self) -> Option<CommandKind> {
        self.running
    }

    pub fn pull_job(&self) -> Option<u64> {
        self.pull_job
    }

    pub fn set_pull_job(&mut self, job: Option<u64>) {
        self.pull_job = job;
    }

    pub fn finish(&mut self) {
        self.running = None;
        self.pull_job = None;
    }

    pub fn close(&mut self) {
        self.open = None;
    }

    pub fn toggle(&mut self, kind: CommandKind) -> Planned<()> {
        if self.open == Some(kind) {
            self.open = None;
            return Ok(());
        }
        let options = self.options.clone().ok_or(CommandRefusal::OptionsUnavailable)?;
        self.draft = options;
        self.open = Some(kind);
        Ok(())
    }

    pub fn cycle_remote(&mut self, remotes: &[RemoteEntry]) {
        match self.open {
            Some(CommandKind::Fetch) => {
                let current = self.draft.fetch_remote.as_deref();
                self.draft.fetch_remote =
                    next_remote(remotes, default_remote_name(remotes, current));
            }
            Some(CommandKind::Push) => {
                let current = self.draft.push_remote.as_deref();
                self.draft.push_remote =
                    next_remote(remotes, default_remote_name(remotes, current));
            }
            Some(CommandKind::Pull) | None => {}
        }
    }

    pub fn toggle_prune(&mut self) {
        self.draft.fetch_prune = !self.draft.fetch_prune;
    }

    pub fn toggle_tags(&mut self) {
        self.draft.fetch_tags = !self.draft.fetch_tags;
    }

    pub fn cycle_policy(&mut self) {
        self.draft.pull_policy = next_policy(self.draft.pull_policy);
    }

    pub fn submit(
        &mut self,
        remotes: &[RemoteEntry],
        branch: Option<&str>,
    ) -> Option<Planned<(RepositoryCommandOptions, CommandPlan)>> {
        let kind = self.open?;
        let draft = self.draft.clone();
        Some(self.plan_with(kind, &draft, remotes, branch).map(|plan| {
            self.options = Some(draft.clone());
            self.open = None;
            (draft, plan)
        }))
    }

    pub fn fetch_remotes(&mut self, names: &[String]) -> Planned<Vec<CommandPlan>> {
        if self.running.is_some() {
            return Err(CommandRefusal::Busy);
        }
        if names.is_empty() {
            return Err(CommandRefusal::NoRemote);
        }
        self.running = Some(CommandKind::Fetch);
        Ok(names
            .iter()
            .map(|name| fetch_plan(name.clone(), SIDEBAR_FETCH_PRUNE, SIDEBAR_FETCH_TAGS))
            .collect())
    }

    pub fn run(
        &mut self,
        kind: CommandKind,
        remotes: &[RemoteEntry],
        branch: Option<&str>,
    ) -> Planned<CommandPlan> {
        let options = self.options.clone().ok_or(CommandRefusal::OptionsUnavailable)?;
        self.plan_with(kind, &options, remotes, branch)
    }

    fn plan_with(
        &mut self,
        kind: CommandKind,
        options: &RepositoryCommandOptions,
        remotes: &[RemoteEntry],
        branch: Option<&str>,
    ) -> Planned<CommandPlan> {
        if self.running.is_some() {
            return Err(CommandRefusal::Busy);
        }
        let plan = build_plan(kind, options, remotes, branch)?;
        self.running = Some(kind);
        Ok(plan)
    }
}

fn fetch_plan(remote_name: String, prune: bool, download_tags: bool) -> CommandPlan {
    CommandPlan {
        kind: CommandKind::Fetch,
        operation: TransportOperation::Fetch {
            request: FetchRequest {
                remote_name: remote_name.clone(),
                refspecs: Vec::new(),
                prune,
                download_tags,
            },
        },
        remote: Some(remote_name),
        branch: None,
        remotes: Vec::new(),
        policy: None,
    }
}

pub fn pull_job_id(background_job: u64) -> JobId {
    JobId { query_key: format!("{PULL_JOB_QUERY_PREFIX}{background_job}"), sequence: JOB_SEQUENCE }
}

fn build_plan(
    kind: CommandKind,
    options: &RepositoryCommandOptions,
    remotes: &[RemoteEntry],
    branch: Option<&str>,
) -> Planned<CommandPlan> {
    let remote = |remembered: &Option<String>| {
        default_remote_name(remotes, remembered.as_deref())
            .map(str::to_owned)
            .ok_or(CommandRefusal::NoRemote)
    };
    match kind {
        CommandKind::Fetch => {
            Ok(fetch_plan(remote(&options.fetch_remote)?, options.fetch_prune, options.fetch_tags))
        }
        CommandKind::Pull => {
            branch.ok_or(CommandRefusal::NoBranch(kind))?;
            Ok(CommandPlan {
                kind,
                operation: TransportOperation::Pull {
                    request: PullRequest { policy: options.pull_policy },
                },
                remote: None,
                branch: branch.map(str::to_owned),
                remotes: remotes.iter().map(|remote| remote.name.clone()).collect(),
                policy: Some(options.pull_policy),
            })
        }
        CommandKind::Push => {
            let branch_name = branch.ok_or(CommandRefusal::NoBranch(kind))?.to_owned();
            let remote_name = remote(&options.push_remote)?;
            Ok(CommandPlan {
                kind,
                operation: TransportOperation::Push {
                    request: PushRequest {
                        remote_name: remote_name.clone(),
                        branch_name: branch_name.clone(),
                        force: false,
                    },
                },
                remote: Some(remote_name),
                branch: Some(branch_name),
                remotes: Vec::new(),
                policy: None,
            })
        }
    }
}
