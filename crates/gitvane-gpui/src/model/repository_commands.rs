use super::WriteAction;
pub use gitvane_core::review_checkout::default_remote_name;
use std::path::PathBuf;

use shared_errors::{Error, PUSH_NAME_MISMATCH_CODE, Result};
use shared_types::{
    CommitMoveDirection, FetchOutcome, FetchRequest, PullOutcome, PullPolicy, PullRefusalReason,
    PullRequest, PullStatus, PushOutcome, PushRefspecRequest, PushWarning, RemoteEntry,
    RepositoryCommandOptions, RepositoryUnavailableReason, branch_push_ref,
};
use workspace_runtime::transport::{TransportOperation, TransportResult};

use super::operations::OperationAction;
use super::rebase::short_oid;
use gpui::SharedString;

use super::MergeShortcutKind;
use crate::copy;
use crate::element_ids;
use crate::messages::MessageSeverity;
use crate::model::unavailable_reason;
use crate::shortcuts;
use crate::theme;

type Planned<T> = std::result::Result<T, CommandRefusal>;

const SHA1_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;
const SIDEBAR_FETCH_PRUNE: bool = true;
const SIDEBAR_FETCH_TAGS: bool = true;

#[derive(Debug, Clone, Copy)]
pub struct ToolbarSpace {
    width_px: f32,
    stopped: bool,
}

impl ToolbarSpace {
    pub fn new(width_px: f32, stopped: bool) -> Self {
        Self { width_px, stopped }
    }

    pub fn compact(self) -> bool {
        let reserve = if self.stopped { theme::TOOLBAR_TABS_STATE_RESERVE_PX } else { 0.0 };
        self.width_px < theme::TOOLBAR_COMPACT_BELOW_PX + reserve
    }

    pub fn action_text(self) -> bool {
        self.fits(theme::TOOLBAR_COMPACT_ACTION_TEXT_FROM_PX, theme::TOOLBAR_ACTION_TEXT_FROM_PX)
    }

    pub fn command_text(self) -> bool {
        self.fits(theme::TOOLBAR_COMPACT_COMMAND_TEXT_FROM_PX, theme::TOOLBAR_COMMAND_TEXT_FROM_PX)
    }

    fn fits(self, compact_from_px: f32, full_from_px: f32) -> bool {
        let reserve = if self.stopped { theme::TOOLBAR_STATE_RESERVE_PX } else { 0.0 };
        let from_px = if self.compact() { compact_from_px } else { full_from_px };
        self.width_px >= from_px + reserve
    }

    pub fn switcher_floor(self) -> (f32, usize) {
        if self.command_text() {
            (theme::SWITCHER_MIN_WIDTH_PX, theme::SWITCHER_SHRINK_FROM_CHARS)
        } else {
            (theme::SWITCHER_TIGHT_MIN_WIDTH_PX, theme::SWITCHER_TIGHT_SHRINK_FROM_CHARS)
        }
    }
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CommandKind {
        Fetch => ("fetch", shortcuts::FETCH_REPOSITORY_ID, copy::COMMON_FETCH.as_str(), copy::JOB_FETCHING),
        Pull => ("pull", shortcuts::PULL_REPOSITORY_ID, copy::COMMON_PULL.as_str(), copy::JOB_PULLING),
        Push => ("push", shortcuts::PUSH_REPOSITORY_ID, copy::COMMON_PUSH.as_str(), copy::JOB_PUSHING),
    }
    slug: &'static str = 0;
    shortcut_id: &'static str = 1;
    label: &'static str = 2;
    job: ::texts::Text = 3;
}

impl CommandKind {
    pub const ALL: [Self; 3] = [Self::Fetch, Self::Pull, Self::Push];

    pub fn write_action(self) -> Option<WriteAction> {
        (self == Self::Pull).then_some(WriteAction::Pull)
    }

    pub fn cancelled(self) -> ::texts::Text {
        match self {
            Self::Pull => copy::PULL_CANCELLED,
            Self::Fetch => copy::FETCH_CANCELLED,
            Self::Push => copy::PUSH_CANCELLED,
        }
    }

    pub fn cancel_failed(self) -> ::texts::Text {
        match self {
            Self::Pull => copy::PULL_CANCEL_FAILED,
            Self::Fetch => copy::FETCH_CANCEL_FAILED,
            Self::Push => copy::PUSH_CANCEL_FAILED,
        }
    }

    pub fn failure(self, error: &Error) -> ::texts::Text {
        match (self, error) {
            (Self::Push, Error::PushHookRejected { .. }) => copy::PUSH_HOOK_REJECTED,
            (Self::Fetch, _) => copy::FETCH_FAILED,
            (Self::Pull, _) => copy::PULL_FAILED,
            (Self::Push, _) => copy::PUSH_FAILED,
        }
    }
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ToolbarAction {
        Refresh => (
            "refresh",
            copy::COMMON_REFRESH.as_str(),
            Some(shortcuts::REFRESH_REPOSITORY_ID),
        ),
        Commit => (
            "commit",
            copy::TOOLBAR_COMMIT.as_str(),
            Some(shortcuts::COMMIT_STAGED_ID),
        ),
        Branch => ("branches", copy::MANAGE_BRANCHES.as_str(), None),
        Settings => ("settings", copy::COMMON_SETTINGS.as_str(), None),
    }
    slug: &'static str = 0;
    label: &'static str = 1;
    shortcut_id: Option<&'static str> = 2;
}

impl ToolbarAction {
    pub const ALL: [Self; 4] = [Self::Refresh, Self::Commit, Self::Branch, Self::Settings];

    pub fn write_action(self) -> Option<WriteAction> {
        match self {
            Self::Commit => Some(WriteAction::Commit),
            Self::Branch => Some(WriteAction::Branch),
            Self::Refresh | Self::Settings => None,
        }
    }

    pub fn enabled(self, readiness: ToolbarReadiness) -> bool {
        match self {
            Self::Refresh | Self::Settings => readiness.ready,
            Self::Commit | Self::Branch => readiness.idle(),
        }
    }

    pub fn labelled(self, space: ToolbarSpace) -> bool {
        match self {
            Self::Refresh => !space.compact() && space.action_text(),
            Self::Commit | Self::Branch => space.action_text(),
            Self::Settings => false,
        }
    }
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ToolbarMenu {
        Branch => ("branch-menu", copy::BRANCH_MENU.as_str()),
        Network => ("overflow", copy::NETWORK_MENU.as_str()),
    }
    slug: &'static str = 0;
    label: &'static str = 1;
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
    Command(CommandAction),
    BranchForm,
    CompareWithCurrent,
}

impl MenuChoice {
    pub fn write_action(self) -> Option<WriteAction> {
        match self {
            Self::BranchForm => Some(WriteAction::Branch),
            Self::Operation(OperationAction::Rebase) => Some(WriteAction::Rewrite),
            Self::Operation(_) => Some(WriteAction::Rebase),
            Self::Command(CommandAction::Run(kind) | CommandAction::Options(kind)) => {
                kind.write_action()
            }
            Self::Command(_) | Self::CompareWithCurrent => None,
        }
    }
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
    pub fn items(self) -> Vec<MenuItem> {
        match self {
            Self::Branch => vec![
                MenuItem::new(
                    element_ids::SLUG_MENU_NEW_BRANCH,
                    copy::MENU_NEW_BRANCH.as_str(),
                    MenuChoice::BranchForm,
                ),
                MenuItem::new(
                    element_ids::OPERATION_INTEGRATE_SLUG,
                    copy::OPS_INTEGRATE.as_str(),
                    MenuChoice::Operation(OperationAction::Integrate),
                ),
                MenuItem::new(
                    element_ids::OPERATION_MERGE_SLUG,
                    copy::COMMON_MERGE.as_str(),
                    MenuChoice::Operation(OperationAction::Merge),
                ),
                MenuItem::new(
                    element_ids::OPERATION_MERGE_FAST_FORWARD_ONLY_SLUG,
                    copy::COMMON_FAST_FORWARD_ONLY.as_str(),
                    MenuChoice::Operation(OperationAction::MergeFastForwardOnly),
                ),
                MenuItem::new(
                    element_ids::OPERATION_CHERRY_PICK_SLUG,
                    copy::OPS_CHERRY_PICK.as_str(),
                    MenuChoice::Operation(OperationAction::CherryPick),
                ),
                MenuItem::new(
                    element_ids::OPERATION_REBASE_SLUG,
                    copy::MENU_REBASE_INTERACTIVE.as_str(),
                    MenuChoice::Operation(OperationAction::Rebase),
                ),
                MenuItem::new(
                    element_ids::SLUG_MENU_COMPARE,
                    copy::MENU_COMPARE_WITH_CURRENT.as_str(),
                    MenuChoice::CompareWithCurrent,
                ),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryShortcut {
    FocusSearch,
    ToggleBlame,
    Run(CommandKind),
    Commit,
    Stage,
    Unstage,
    MoveCommit(CommitMoveDirection),
    DiffHunk { forward: bool },
    PullRequestMerge(MergeShortcutKind),
}

impl RepositoryShortcut {
    pub fn write_action(self) -> Option<WriteAction> {
        match self {
            Self::Commit => Some(WriteAction::Commit),
            Self::Stage | Self::Unstage => Some(WriteAction::Stage),
            Self::MoveCommit(_) => Some(WriteAction::Rewrite),
            Self::Run(kind) => kind.write_action(),
            Self::FocusSearch
            | Self::ToggleBlame
            | Self::DiffHunk { .. }
            | Self::PullRequestMerge(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandAction {
    Run(CommandKind),
    CancelPull,
    Unshallow,
    Options(CommandKind),
    TogglePrune,
    ToggleTags,
    ToggleNoVerify,
    PushAs(PushName),
    SetPolicy(PullPolicy),
    Submit,
    Close,
    Retry,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CommandRefusal {
        Busy => (copy::COMMAND_BUSY,),
        OptionsUnavailable => (copy::COMMAND_OPTIONS_UNAVAILABLE,),
        NoBranch(kind: CommandKind) => (match kind {
            CommandKind::Pull => copy::COMMAND_NO_BRANCH_PULL,
            _ => copy::COMMAND_NO_BRANCH_PUSH,
        },),
        NoRemote => (copy::COMMAND_NO_REMOTE,),
    }
    line: ::texts::Text = 0;
}

pub const PULL_POLICIES: [PullPolicy; 3] =
    [PullPolicy::FastForwardOnly, PullPolicy::Merge, PullPolicy::Rebase];

pub fn policy_label(policy: PullPolicy) -> ::texts::Text {
    match policy {
        PullPolicy::FastForwardOnly => copy::COMMON_FAST_FORWARD_ONLY,
        PullPolicy::Merge => copy::POLICY_MERGE,
        PullPolicy::Rebase => copy::POLICY_REBASE,
    }
}

pub fn policy_hint(policy: PullPolicy) -> ::texts::Text {
    match policy {
        PullPolicy::FastForwardOnly => copy::POLICY_FAST_FORWARD_ONLY_HINT,
        PullPolicy::Merge => copy::POLICY_MERGE_HINT,
        PullPolicy::Rebase => copy::PULL_REBASE_HINT,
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
    pub fetched: bool,
}

impl CommandReport {
    fn info(summary: String) -> Self {
        Self { tone: MessageSeverity::Info, summary, details: Vec::new(), fetched: false }
    }

    fn warning(summary: String) -> Self {
        Self { tone: MessageSeverity::Warning, summary, details: Vec::new(), fetched: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushName {
    Upstream,
    New,
}

#[derive(Debug, Clone)]
pub struct PushQuestion {
    pub remote: String,
    pub upstream: String,
    pub local: String,
    pub path: PathBuf,
    pub plan: CommandPlan,
}

impl PushQuestion {
    pub fn destination(&self, name: PushName) -> &str {
        match name {
            PushName::Upstream => &self.upstream,
            PushName::New => &self.local,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PushAim {
    Exact,
    Follow,
    Shown(Option<(String, String)>),
}

#[derive(Debug, Clone)]
pub struct CommandPlan {
    pub kind: CommandKind,
    pub operation: TransportOperation,
    remote: Option<String>,
    branch: Option<String>,
    remotes: Vec<String>,
    policy: Option<PullPolicy>,
    aim: PushAim,
}

impl CommandPlan {
    pub fn skips_hooks(&self) -> bool {
        matches!(&self.operation, TransportOperation::PushRefspec { request } if request.no_verify)
    }

    pub fn follows_target(&self) -> bool {
        self.aim != PushAim::Exact
    }

    pub fn aim(&mut self, target: PushRefspecRequest) -> bool {
        let source = target.source_branch.strip_prefix(copy::GIT_LOCAL_BRANCH_PREFIX);
        let seen = match &self.aim {
            PushAim::Shown(shown) => shown.as_ref().is_some_and(|(remote, destination)| {
                *remote == target.remote_name && *destination == target.destination_branch
            }),
            PushAim::Exact | PushAim::Follow => true,
        };
        let TransportOperation::PushRefspec { request } = &mut self.operation else {
            return false;
        };
        if source != self.branch.as_deref() || !seen {
            return false;
        }
        request.remote_name.clone_from(&target.remote_name);
        request.destination_branch = target.destination_branch;
        self.remote = Some(target.remote_name);
        self.aim = PushAim::Exact;
        true
    }

    pub fn cancellable(&self) -> bool {
        self.kind == CommandKind::Pull
            || matches!(self.operation, TransportOperation::Unshallow { .. })
    }

    pub fn overwrite(&self, report: &shared_types::RejectedPush, protected: bool) -> Option<Self> {
        let shared_types::RemoteCommitLoss::Known { commits, lost_total, .. } = &report.comparison
        else {
            return None;
        };
        if lost_unlisted(commits, *lost_total)
            || protected
            || !valid_oid(&report.local_oid)
            || report.is_default_branch != Some(false)
        {
            return None;
        }
        let oid = report.remote_oid.as_ref().filter(|oid| valid_oid(oid))?;
        let mut plan = self.clone();
        let TransportOperation::PushRefspec { request } = &mut plan.operation else {
            return None;
        };
        request.expected_remote_oid = Some(oid.clone());
        request.expected_local_oid = Some(report.local_oid.clone());
        Some(plan)
    }

    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    pub fn remote(&self) -> Option<&str> {
        self.remote.as_deref()
    }

    pub fn report(&self, result: TransportResult) -> Result<CommandReport> {
        match (self.kind, result) {
            (CommandKind::Fetch, TransportResult::Fetch(outcome)) => self.fetch_report(outcome),
            (CommandKind::Pull, TransportResult::Pull(outcome)) => self.pull_report(&outcome),
            (CommandKind::Push, TransportResult::PushRefspec(outcome)) => self.push_report(outcome),
            _ => Err(invalid_outcome()),
        }
    }

    fn fetch_report(&self, outcome: FetchOutcome) -> Result<CommandReport> {
        require(self.remote.as_deref() == Some(outcome.remote_name.as_str()))?;
        require(outcome.updates.iter().all(|update| {
            !update.ref_name.is_empty() && valid_oid(&update.old_oid) && valid_oid(&update.new_oid)
        }))?;
        let report =
            CommandReport::info(copy::fetch_done(&outcome.remote_name, outcome.updates.len()));
        let details = Vec::from_iter(not_in_git(&outcome.not_in_git));
        let tone = if details.is_empty() { report.tone } else { MessageSeverity::Warning };
        Ok(CommandReport { tone, details, fetched: true, ..report })
    }

    fn push_report(&self, outcome: PushOutcome) -> Result<CommandReport> {
        require(self.remote.as_deref() == Some(outcome.remote_name.as_str()))?;
        let TransportOperation::PushRefspec { request } = &self.operation else {
            return Err(invalid_outcome());
        };
        let destination = request.destination_branch.as_str();
        let pushed = outcome.branch_name.as_str();
        require(
            destination == pushed
                || destination.strip_prefix(copy::GIT_LOCAL_BRANCH_PREFIX) == Some(pushed),
        )?;
        require(valid_oid(&outcome.local_oid) && valid_oid(&outcome.remote_oid))?;
        require(outcome.advertised_remote_oid.as_deref().is_none_or(valid_oid))?;
        let warnings = push_warning_lines(&outcome.warnings);
        let tone =
            if warnings.is_empty() { MessageSeverity::Info } else { MessageSeverity::Warning };
        Ok(CommandReport {
            tone,
            summary: copy::push_done(&outcome.branch_name, &outcome.remote_name),
            details: warnings,
            fetched: false,
        })
    }
}

fn pull_detail_lines(outcome: &PullOutcome) -> Vec<String> {
    [
        outcome.local_changes.as_ref().map(copy::local_changes_detail),
        outcome.upstream_ref.as_deref().map(copy::pull_upstream),
        outcome.previous_oid.as_deref().map(|oid| copy::pull_previous(&short_oid(oid))),
        outcome.target_oid.as_deref().map(|oid| copy::pull_target(&short_oid(oid))),
        not_in_git(&outcome.not_in_git),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn not_in_git(branches: &[String]) -> Option<String> {
    (!branches.is_empty()).then(|| texts::copy::jujutsu_not_in_git(branches.join(", ")))
}

pub fn push_warning_lines(warnings: &[PushWarning]) -> Vec<String> {
    warnings
        .iter()
        .map(|warning| match warning {
            PushWarning::TrackingRefStale => copy::PUSH_TRACKING_REF_STALE.to_owned(),
            PushWarning::BranchesNotInGit { branches } => {
                texts::copy::jujutsu_not_in_git(branches.join(", "))
            }
            PushWarning::IgnoredHook { path } => copy::push_ignored_hook(path),
            PushWarning::LocksUnchecked { host, reason } => {
                texts::outcomes::locks_unchecked(host.as_deref(), reason)
            }
        })
        .collect()
}

fn refusal_line(reason: PullRefusalReason) -> ::texts::Text {
    match reason {
        PullRefusalReason::MissingUpstream => copy::REFUSAL_MISSING_UPSTREAM,
        PullRefusalReason::UpstreamGone => copy::REFUSAL_UPSTREAM_GONE,
        PullRefusalReason::DetachedHead => copy::REFUSAL_DETACHED_HEAD,
        PullRefusalReason::DirtyWorktree => copy::REFUSAL_DIRTY_WORKTREE,
        PullRefusalReason::OperationInProgress => copy::REFUSAL_OPERATION_IN_PROGRESS,
        PullRefusalReason::Diverged => copy::REFUSAL_DIVERGED,
        PullRefusalReason::HeadChanged => copy::REFUSAL_HEAD_CHANGED,
        PullRefusalReason::RemoteChanged => copy::REJECTED_PUSH_REMOTE_CHANGED,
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
            matches!(outcome.status, PullStatus::Refused | PullStatus::Cancelled)
                || (outcome.branch_name.is_some() && outcome.remote_name.is_some()),
        )
    }

    fn pull_report(&self, outcome: &PullOutcome) -> Result<CommandReport> {
        let policy = self.policy.ok_or_else(invalid_outcome)?;
        require(
            matches!(&self.operation, TransportOperation::Pull { request } | TransportOperation::PullWithChanges { request, .. } if request.target.is_some())
                || status_fits_policy(outcome.status, policy),
        )?;
        self.require_pull_identity(outcome)?;
        require((outcome.status == PullStatus::Refused) == outcome.refusal_reason.is_some())?;
        let report = match (outcome.status, outcome.refusal_reason) {
            (PullStatus::UpToDate, _) => CommandReport::info(copy::PULL_UP_TO_DATE.to_owned()),
            (PullStatus::FastForwarded, _) => {
                CommandReport::info(copy::pull_done(copy::COMMON_FAST_FORWARD_ONLY))
            }
            (PullStatus::Merged, _) => CommandReport::info(copy::pull_done(copy::POLICY_MERGE)),
            (PullStatus::Rebased, _) => match &outcome.rebase {
                Some(rebase) if rebase.conflicted_commit_count > 0 => {
                    CommandReport::warning(copy::jujutsu_conflicts(rebase.conflicted_commit_count))
                }
                _ => CommandReport::info(copy::pull_done(copy::POLICY_REBASE)),
            },
            (PullStatus::Paused, _) => CommandReport::warning(copy::PULL_PAUSED.to_owned()),
            (PullStatus::Cancelled, _) => CommandReport::warning(copy::PULL_CANCELLED.to_owned()),
            (PullStatus::Refused, Some(reason)) => {
                CommandReport::warning(copy::pull_refusal(refusal_line(reason)))
            }
            (PullStatus::Refused, None) => return Err(invalid_outcome()),
        };
        let fetched = outcome.target_oid.is_some();
        let stash_kept = outcome
            .local_changes
            .as_ref()
            .is_some_and(shared_types::SwitchReturnOutcome::keeps_stash);
        let warns = stash_kept || !outcome.not_in_git.is_empty();
        let tone = if warns { MessageSeverity::Warning } else { report.tone };
        Ok(CommandReport { tone, details: pull_detail_lines(outcome), fetched, ..report })
    }
}

#[derive(Debug, Default)]
pub struct CommandsModel {
    options: Option<RepositoryCommandOptions>,
    draft: RepositoryCommandOptions,
    open: Option<CommandKind>,
    running: Option<CommandKind>,
    pub pull_job: Option<u64>,
    pull_outcome: Option<(String, Vec<SharedString>)>,
    push_no_verify: bool,
    push_remote_picked: bool,
    push_target: Option<Result<PushRefspecRequest>>,
    push_question: Option<PushQuestion>,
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

    pub fn set_push_target(&mut self, target: Result<PushRefspecRequest>) {
        self.push_target = Some(target);
    }

    fn target_of(&self, branch: Option<&str>) -> Option<&PushRefspecRequest> {
        self.push_target.as_ref()?.as_ref().ok().filter(|target| {
            target.source_branch.strip_prefix(copy::GIT_LOCAL_BRANCH_PREFIX) == branch
        })
    }

    pub fn shown_push(
        &self,
        remotes: &[RemoteEntry],
        branch: Option<&str>,
    ) -> Option<(String, String)> {
        match self.target_of(branch).filter(|_| !self.push_remote_picked) {
            Some(target) => Some((target.remote_name.clone(), target.destination_branch.clone())),
            None => default_remote_name(remotes, self.draft.push_remote.as_deref())
                .zip(branch)
                .map(|(remote, branch)| (remote.to_owned(), branch.to_owned())),
        }
    }

    pub fn push_hint(&self, branch: Option<&str>) -> Option<String> {
        match self.push_target.as_ref()? {
            Ok(_) => self
                .target_of(branch)
                .map(|target| copy::remote_ref(&target.remote_name, &target.destination_branch)),
            Err(error) if error.code() == PUSH_NAME_MISMATCH_CODE => {
                Some(copy::PUSH_ASKS_NAME.to_owned())
            }
            Err(error) => Some(error.to_string()),
        }
    }

    pub fn push_question(&self) -> Option<&PushQuestion> {
        self.push_question.as_ref()
    }

    pub fn reopen_push(&mut self, no_verify: bool) -> Planned<()> {
        self.open = None;
        self.toggle(CommandKind::Push)?;
        self.push_no_verify = no_verify;
        Ok(())
    }

    pub fn ask_push_name(&mut self, question: PushQuestion) -> Planned<()> {
        self.reopen_push(question.plan.skips_hooks())?;
        self.draft.push_remote = Some(question.remote.clone());
        self.push_question = Some(question);
        Ok(())
    }

    pub fn answer_push_name(&mut self, name: PushName) -> Option<Planned<(PathBuf, CommandPlan)>> {
        let question = self.push_question.clone()?;
        if self.running.is_some() {
            return Some(Err(CommandRefusal::Busy));
        }
        let destination = branch_push_ref(question.destination(name));
        let mut plan = question.plan;
        if let TransportOperation::PushRefspec { request } = &mut plan.operation {
            request.remote_name.clone_from(&question.remote);
            request.destination_branch = destination;
            request.no_verify = self.push_no_verify;
        }
        plan.remote = Some(question.remote);
        plan.aim = PushAim::Exact;
        self.running = Some(plan.kind);
        self.close();
        Some(Ok((question.path, plan)))
    }

    pub fn push_remote<'a>(&'a self, remotes: &'a [RemoteEntry]) -> Option<&'a str> {
        let remembered = self.options.as_ref().and_then(|options| options.push_remote.as_deref());
        default_remote_name(remotes, remembered)
    }

    pub fn push_no_verify(&self) -> bool {
        self.push_no_verify
    }

    pub fn open(&self) -> Option<CommandKind> {
        self.open
    }

    pub fn running(&self) -> Option<CommandKind> {
        self.running
    }

    pub fn pull_outcome_for(&self, branch: Option<&str>) -> &[SharedString] {
        match (&self.pull_outcome, branch) {
            (Some((recorded, lines)), Some(current)) if recorded == current => lines,
            _ => &[],
        }
    }

    pub fn record_pull_outcome(&mut self, branch: Option<&str>, report: &CommandReport) {
        self.pull_outcome = match (branch, report.tone) {
            (Some(branch), MessageSeverity::Info) => Some((
                branch.to_owned(),
                report.details.iter().cloned().map(SharedString::from).collect(),
            )),
            _ => None,
        };
    }

    pub fn clear_pull_outcome(&mut self) {
        self.pull_outcome = None;
    }

    pub fn overwrite(
        &mut self,
        plan: &CommandPlan,
        report: &shared_types::RejectedPush,
        protected: bool,
    ) -> Option<CommandPlan> {
        if self.running.is_some() {
            return None;
        }
        let plan = plan.overwrite(report, protected)?;
        self.running = Some(plan.kind);
        Some(plan)
    }

    pub fn finish(&mut self) {
        self.running = None;
        self.pull_job = None;
    }

    pub fn close(&mut self) {
        self.open = None;
        self.push_no_verify = false;
        self.push_question = None;
    }

    pub fn toggle(&mut self, kind: CommandKind) -> Planned<()> {
        self.push_no_verify = false;
        self.push_remote_picked = false;
        self.push_question = None;
        if self.open == Some(kind) {
            self.open = None;
            return Ok(());
        }
        let options = self.options.clone().ok_or(CommandRefusal::OptionsUnavailable)?;
        self.draft = options;
        self.open = Some(kind);
        Ok(())
    }

    pub fn choose_remote(&mut self, remotes: &[RemoteEntry], name: &str) -> Planned<()> {
        let name =
            remotes.iter().find(|remote| remote.name == name).ok_or(CommandRefusal::NoRemote)?;
        let name = name.name.clone();
        match self.open {
            Some(CommandKind::Fetch) => self.draft.fetch_remote = Some(name),
            Some(CommandKind::Push) => {
                self.draft.push_remote = Some(name);
                self.push_remote_picked = true;
                self.push_question = None;
            }
            Some(CommandKind::Pull) | None => {}
        }
        Ok(())
    }

    pub fn toggle_prune(&mut self) {
        self.draft.fetch_prune = !self.draft.fetch_prune;
    }

    pub fn toggle_no_verify(&mut self) {
        self.push_no_verify = !self.push_no_verify;
    }

    pub fn toggle_tags(&mut self) {
        self.draft.fetch_tags = !self.draft.fetch_tags;
    }

    pub fn set_policy(&mut self, policy: PullPolicy) {
        self.draft.pull_policy = policy;
    }

    pub fn submit(
        &mut self,
        remotes: &[RemoteEntry],
        branch: Option<&str>,
    ) -> Option<Planned<(RepositoryCommandOptions, CommandPlan)>> {
        let kind = self.open?;
        let draft = self.draft.clone();
        let no_verify = self.push_no_verify;
        let aim = if kind == CommandKind::Push && !self.push_remote_picked {
            PushAim::Shown(self.shown_push(remotes, branch))
        } else {
            PushAim::Exact
        };
        Some(self.plan_with(kind, &draft, no_verify, remotes, branch, aim).map(|plan| {
            self.options = Some(draft.clone());
            self.open = None;
            self.push_no_verify = false;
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
        let aim = if kind == CommandKind::Push { PushAim::Follow } else { PushAim::Exact };
        self.plan_with(kind, &options, false, remotes, branch, aim)
    }

    pub fn unshallow(
        &mut self,
        remotes: &[RemoteEntry],
        branch: Option<&str>,
    ) -> Planned<CommandPlan> {
        let mut plan = self.run(CommandKind::Fetch, remotes, branch)?;
        if let TransportOperation::Fetch { request } = plan.operation {
            plan.operation = TransportOperation::Unshallow { request };
        }
        Ok(plan)
    }

    pub fn push_to(
        &mut self,
        remote_name: &str,
        remotes: &[RemoteEntry],
        branch: &str,
    ) -> Planned<CommandPlan> {
        let mut options = self.options.clone().ok_or(CommandRefusal::OptionsUnavailable)?;
        options.push_remote = Some(remote_name.to_owned());
        let aim = PushAim::Exact;
        self.plan_with(CommandKind::Push, &options, false, remotes, Some(branch), aim)
    }

    fn plan_with(
        &mut self,
        kind: CommandKind,
        options: &RepositoryCommandOptions,
        no_verify: bool,
        remotes: &[RemoteEntry],
        branch: Option<&str>,
        aim: PushAim,
    ) -> Planned<CommandPlan> {
        if self.running.is_some() {
            return Err(CommandRefusal::Busy);
        }
        let plan = build_plan(kind, options, no_verify, remotes, branch, aim)?;
        self.running = Some(kind);
        if kind == CommandKind::Pull {
            self.clear_pull_outcome();
        }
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
        aim: PushAim::Exact,
    }
}

fn build_plan(
    kind: CommandKind,
    options: &RepositoryCommandOptions,
    no_verify: bool,
    remotes: &[RemoteEntry],
    branch: Option<&str>,
    aim: PushAim,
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
                    request: PullRequest {
                        target: None,
                        expected_branch: branch.map(str::to_owned),
                        policy: options.pull_policy,
                    },
                },
                remote: None,
                branch: branch.map(str::to_owned),
                remotes: remotes.iter().map(|remote| remote.name.clone()).collect(),
                policy: Some(options.pull_policy),
                aim: PushAim::Exact,
            })
        }
        CommandKind::Push => {
            let branch_name = branch.ok_or(CommandRefusal::NoBranch(kind))?.to_owned();
            let remembered = options.push_remote.as_deref();
            let remote_name = default_remote_name(remotes, remembered)
                .or(remotes.first().filter(|_| aim != PushAim::Exact).map(|any| any.name.as_str()))
                .ok_or(CommandRefusal::NoRemote)?
                .to_owned();
            let push_ref = branch_push_ref(&branch_name);
            Ok(CommandPlan {
                kind,
                operation: TransportOperation::PushRefspec {
                    request: PushRefspecRequest {
                        expected_address_digest: None,
                        skip_lfs_push: false,
                        expected_local_oid: None,
                        remote_name: remote_name.clone(),
                        source_branch: push_ref.clone(),
                        destination_branch: push_ref,
                        expected_remote_oid: None,
                        no_verify,
                        lfs_allowed: Vec::new(),
                    },
                },
                remote: Some(remote_name),
                branch: Some(branch_name),
                remotes: Vec::new(),
                policy: None,
                aim,
            })
        }
    }
}

pub fn lost_unlisted(commits: &[shared_types::RemoteOnlyCommit], lost_total: usize) -> bool {
    let listed = commits.iter().filter(|commit| commit.would_be_lost).count();
    listed != lost_total.min(engine_git::PUSH_LOSS_EXPANDED_LIMIT)
}
