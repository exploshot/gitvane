use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use gpui::SharedString;
use shared_errors::{
    AgentRunError, AgentRunOutputInvalidCause, AgentStreamRejection, AgentToolingRejection, Error,
    ModelKeyRefusal, Result,
};
use shared_types::account_registry::AccountId;
use shared_types::agent_history::{
    AgentArtifact, AgentArtifactChunk, AgentHistoryWorktreeAvailability, AgentRunDetail,
    AgentRunQueueWait,
};
use shared_types::agent_run_changes::{AgentRunChangeSet, AgentRunChanges};
use shared_types::agent_run_metrics::{AgentRunMetrics, RunProgress, RunTokenUsage};
use shared_types::agent_runtime::{
    AgentRunReplay, IsolationClass, MAX_AGENT_RUN_TEXT_BYTES, WorktreeDisposition,
};
use shared_types::agent_tooling::WaitingToolCall;
use shared_types::flow::FlowExecution;
use shared_types::local_agent_review::LocalAgentReviewReport;
use shared_types::microvm::EgressDenyReason;
use shared_types::model_pool_history::ModelPoolObservability;
use shared_types::repository_insights::{AgentTypeRunStats, RepositoryAgentRunStats};
use shared_types::text_safety::{bounded_line, bounded_passage};
use shared_types::{
    AgentRun, AgentRunId, AgentRunOutput, AgentRunPage, AgentWorktreeLease, RepositoryAgentChoice,
    RunFailure, RunKind, RunState, RunStepKind, RunStepState,
};
use workspace_runtime::agent_author::{
    AuthorArtifactUnavailableReason, AuthorPublishOutcome, AuthorPublishRefusal,
};
use workspace_runtime::agent_runs::{
    AgentRunOverview, AgentRunRepository, AgentRunsUnavailableReason, CLI_STDERR_ARTIFACT_KIND,
    GUEST_OUTPUT_CAUSE_ARTIFACT_KIND, GUEST_SERIAL_ARTIFACT_KIND, RELAY_TRANSPORT_ARTIFACT_KIND,
    RUN_OUTPUT_ARTIFACT_KIND, RunOutputRead, TERMINAL_USE_ARTIFACT_KIND,
    repository_unavailable_reason, vm_terminal_availability,
};
use workspace_runtime::local_agent_review::{
    UntrustedReport, UntrustedSuggestion, read_review_report,
};
use workspace_runtime::{ReadableKind, ReadableLine, final_agent_reply, readable_output};

use super::agent_activity::{ActivityRow, AgentWork, activity_rows};
use super::agent_changes::{ChangesTarget, changes_target};
use super::agent_start_question::StartAnswer;
use super::agent_task_draft::{BranchSlot, FlowPick, TaskField, TaskKind};
use super::flow_runs::{MILLIS_PER_SECOND, elapsed_label, run_started_label};
use super::insights::group_thousands;
use super::rebase::short_oid;
use super::times::SECONDS_PER_DAY;
use crate::atoms::BadgeTone;
use crate::copy;
use crate::element_ids;
use crate::messages::{MessageSeverity, escape_control};
use crate::model::{AgentFolder, LogFold, ModelSignIn};
use crate::theme;
use shared_types::agent_bus::BusConversationEntry;
use shared_types::agent_tooling::ToolCallRecord;

pub const CONSOLE_MAX_LINES: usize = 2000;
pub(super) const SHORT_RUN_ID_CHARS: usize = 8;
const VERDICT_SEPARATOR: &str = ": ";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AgentsScope {
    #[default]
    AllRepositories,
    Repository,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AgentsMode {
    #[default]
    Runs,
    Flows,
}

impl AgentsMode {
    pub const EVERY: [Self; 2] = [Self::Runs, Self::Flows];

    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Runs => copy::COMMON_RUNS,
            Self::Flows => copy::COMMON_FLOWS,
        }
    }

    pub fn needs_runs(self) -> bool {
        self != Self::Flows
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentWindow {
    Details,
    Log,
    Refused,
    Messages,
    Setup,
    Usage,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
    pub enum RunGroup {
        NeedsYou => (copy::AGENT_RUN_GROUP_NEEDS_YOU.as_str(),),
        Active => (copy::COMMON_RUNNING.as_str(),),
        Queued => (copy::COMMON_QUEUED.as_str(),),
        Finished => (copy::COMMON_FINISHED.as_str(),),
    }
    title: &'static str = 0;
}

impl RunGroup {
    pub const LISTED: [Self; 3] = [Self::NeedsYou, Self::Active, Self::Finished];

    pub fn listed(self) -> Self {
        match self {
            Self::Queued => Self::Active,
            group => group,
        }
    }

    pub fn of(state: RunState) -> Self {
        match state {
            RunState::WaitingForAccount
            | RunState::Paused
            | RunState::Failed
            | RunState::RecoveryBlocked => Self::NeedsYou,
            RunState::Preparing | RunState::Running | RunState::Pausing | RunState::Cancelling => {
                Self::Active
            }
            RunState::Queued => Self::Queued,
            RunState::Idle | RunState::Completed | RunState::Cancelled => Self::Finished,
        }
    }
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RunControl {
        Pause => (copy::COMMON_PAUSE.as_str(), copy::JOB_PAUSING_AGENT_RUN, "pause"),
        Resume => (copy::COMMON_RESUME.as_str(), copy::JOB_RESUMING_AGENT_RUN, "resume"),
        CheckInbox => (
            copy::AGENT_RUN_CONTROL_CHECK_INBOX.as_str(),
            copy::JOB_CHECKING_AGENT_RUN_INBOX,
            "check-inbox",
        ),
        Finish => (copy::AGENT_RUN_CONTROL_FINISH.as_str(), copy::JOB_FINISHING_AGENT_RUN, element_ids::AGENT_RUN_FINISH_SLUG),
        Cancel => (copy::COMMON_CANCEL_RUN.as_str(), copy::JOB_CANCELLING_AGENT_RUN, "cancel"),
        RunAgain => (
            copy::AGENT_RUN_CONTROL_RUN_AGAIN.as_str(),
            copy::JOB_STARTING_AGENT_RUN,
            "run-again",
        ),
        Publish => (copy::AGENT_RUN_CONTROL_PUBLISH.as_str(), copy::JOB_PUBLISHING_AGENT_RUN, "publish"),
    }
    label: &'static str = 0;
    job_label: ::texts::Text = 1;
    slug: &'static str = 2;
}

impl RunControl {
    pub fn destructive(self) -> bool {
        matches!(self, Self::Cancel)
    }
}

pub fn run_controls(state: RunState, kind: RunKind) -> Vec<RunControl> {
    match state {
        RunState::Running => vec![RunControl::Pause, RunControl::Cancel],
        RunState::Paused => vec![RunControl::Resume, RunControl::Cancel],
        RunState::Idle if kind == RunKind::Author => {
            vec![RunControl::Publish, RunControl::Finish, RunControl::CheckInbox]
        }
        RunState::Idle => vec![RunControl::Finish, RunControl::CheckInbox],
        RunState::Queued
        | RunState::WaitingForAccount
        | RunState::Preparing
        | RunState::Pausing
        | RunState::RecoveryBlocked => vec![RunControl::Cancel],
        RunState::Completed if kind == RunKind::Author => {
            vec![RunControl::Publish, RunControl::RunAgain]
        }
        RunState::Failed | RunState::Cancelled if kind == RunKind::Author => {
            vec![RunControl::RunAgain]
        }
        RunState::Cancelling | RunState::Completed | RunState::Failed | RunState::Cancelled => {
            Vec::new()
        }
    }
}

pub fn run_state_label(state: RunState) -> ::texts::Text {
    match state {
        RunState::Queued => copy::COMMON_QUEUED,
        RunState::WaitingForAccount => copy::AGENT_RUN_STATE_WAITING_FOR_ACCOUNT,
        RunState::Preparing => copy::COMMON_PREPARING,
        RunState::Running => copy::COMMON_RUNNING,
        RunState::Pausing => copy::AGENT_RUN_STATE_PAUSING,
        RunState::Paused => copy::AGENT_RUN_STATE_PAUSED,
        RunState::Cancelling => copy::AGENT_RUN_STATE_CANCELLING,
        RunState::Idle | RunState::Completed => copy::COMMON_COMPLETED,
        RunState::Failed => copy::COMMON_FAILED,
        RunState::Cancelled => copy::COMMON_CANCELLED,
        RunState::RecoveryBlocked => copy::AGENT_RUN_STATE_RECOVERY_BLOCKED,
    }
}

pub fn run_state_tone(state: RunState) -> BadgeTone {
    match state {
        RunState::Queued | RunState::Cancelled => BadgeTone::Neutral,
        RunState::Preparing => BadgeTone::Info,
        RunState::Running => BadgeTone::Accent,
        RunState::Idle | RunState::Completed => BadgeTone::Success,
        RunState::WaitingForAccount
        | RunState::Pausing
        | RunState::Paused
        | RunState::Cancelling => BadgeTone::Warning,
        RunState::Failed | RunState::RecoveryBlocked => BadgeTone::Danger,
    }
}

pub fn run_kind_label(kind: RunKind) -> ::texts::Text {
    match kind {
        RunKind::LocalTask => copy::AGENT_RUN_KIND_LOCAL_TASK,
        RunKind::Author => copy::COMMON_AUTHOR,
        RunKind::Reviewer => copy::COMMON_REVIEWER,
        RunKind::Conflict => copy::COMMON_CONFLICT,
        RunKind::UserLayerBuild => copy::AGENT_RUN_KIND_USER_LAYER_BUILD,
        RunKind::AccountSignIn => copy::AGENT_RUN_KIND_ACCOUNT_SIGN_IN,
    }
}

pub fn step_kind_label(kind: RunStepKind) -> ::texts::Text {
    match kind {
        RunStepKind::Admission => copy::AGENT_RUN_STEP_ADMISSION,
        RunStepKind::WorktreeCreate => copy::AGENT_RUN_STEP_WORKTREE_CREATE,
        RunStepKind::RunnerStart => copy::AGENT_RUN_STEP_RUNNER_START,
        RunStepKind::Execution => copy::AGENT_RUN_STEP_EXECUTION,
        RunStepKind::EgressDenied => copy::AGENT_RUN_STEP_EGRESS_DENIED,
        RunStepKind::GuestExit => copy::AGENT_RUN_STEP_GUEST_EXIT,
        RunStepKind::OutputArtifact => copy::AGENT_RUN_STEP_OUTPUT_ARTIFACT,
        RunStepKind::Pause => copy::COMMON_PAUSE,
        RunStepKind::Stop => copy::COMMON_STOP,
        RunStepKind::Reconcile => copy::AGENT_RUN_STEP_RECONCILE,
        RunStepKind::WorktreeCleanup => copy::AGENT_RUN_STEP_WORKTREE_CLEANUP,
    }
}

fn worktree_availability_label(availability: AgentHistoryWorktreeAvailability) -> ::texts::Text {
    match availability {
        AgentHistoryWorktreeAvailability::None => copy::AGENT_RUN_WORKTREE_NONE,
        AgentHistoryWorktreeAvailability::Available => copy::COMMON_AVAILABLE,
        AgentHistoryWorktreeAvailability::Removed => copy::COMMON_REMOVED,
        AgentHistoryWorktreeAvailability::Missing => copy::COMMON_MISSING,
        AgentHistoryWorktreeAvailability::Unavailable => copy::COMMON_UNAVAILABLE,
    }
}

pub(super) fn internal_phase(kind: RunStepKind) -> bool {
    matches!(kind, RunStepKind::GuestExit | RunStepKind::Reconcile)
}

fn ended(state: RunState) -> bool {
    matches!(
        state,
        RunState::Completed | RunState::Failed | RunState::Cancelled | RunState::RecoveryBlocked
    )
}

pub fn stoppable(state: RunState) -> bool {
    !matches!(state, RunState::Completed | RunState::Cancelled)
}

fn diagnostic_text(diagnostic: &str) -> Option<String> {
    let report = diagnostic
        .find('{')
        .and_then(|start| serde_json::from_str::<serde_json::Value>(&diagnostic[start..]).ok());
    let named = report.as_ref().and_then(|report| {
        let error = report
            .get("short_error")
            .or_else(|| report.get("error")?.get("message"))
            .or_else(|| report.get("message"))?;
        error.as_str()?.lines().next()
    });
    named.or(Some(diagnostic)).map(str::to_owned)
}

pub fn cli_exit_reason(failure: &RunFailure) -> Option<String> {
    let RunFailure::AgentCliExited { diagnostic, stderr_tail, .. } = failure else {
        return None;
    };
    let text =
        diagnostic.as_ref().and_then(|found| diagnostic_text(found.as_str())).or_else(|| {
            let tail = stderr_tail.as_ref()?.as_str();
            tail.lines().rfind(|line| !line.trim().is_empty()).map(str::to_owned)
        })?;
    let reason = bounded_line(&copy::hide_home(&text), theme::AGENT_REASON_MAX_CHARS);
    (!reason.is_empty()).then_some(reason)
}

pub fn output_note(error: &Error) -> Option<&'static str> {
    let reason = match error {
        Error::AgentRun { reason } => reason,
        Error::RepositoryNotInSession { .. } => return Some(copy::AGENT_RUNS_NO_OUTPUT.as_str()),
        _ => return None,
    };
    match reason {
        AgentRunError::NoOutput { .. } | AgentRunError::RunFailed { .. } => {
            Some(copy::AGENT_RUNS_NO_OUTPUT.as_str())
        }
        AgentRunError::OutputInvalid { .. } | AgentRunError::OutputTerminalMissing { .. } => {
            Some(copy::AGENT_RUNS_OUTPUT_REJECTED.as_str())
        }
        AgentRunError::ArtifactReferenceRequired { .. } => {
            Some(copy::AGENT_RUNS_OUTPUT_IN_FILES.as_str())
        }
        _ => None,
    }
}

const FINAL_OUTPUT_SUFFIX: &str = "-final";

fn output_attempt(kind: &str) -> Option<u64> {
    let rest = kind.strip_prefix(RUN_OUTPUT_ARTIFACT_KIND)?.strip_prefix('-')?;
    rest.split('-').next()?.parse().ok()
}

pub fn artifact_name(kind: &str) -> String {
    artifact_rank(kind)
        .and_then(|rank| ARTIFACT_NAMES.get(rank))
        .map_or_else(|| escape_control(kind), |(_, name)| (*name).to_owned())
}

fn artifact_rank(kind: &str) -> Option<usize> {
    ARTIFACT_NAMES.iter().position(|(base, _)| {
        kind.strip_prefix(base).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

const RUN_OUTPUT_RANK: usize = 0;

const ARTIFACT_NAMES: [(&str, ::texts::Text); 6] = [
    (RUN_OUTPUT_ARTIFACT_KIND, copy::AGENT_FILE_OUTPUT),
    (GUEST_SERIAL_ARTIFACT_KIND, copy::AGENT_FILE_MACHINE_CONSOLE),
    (CLI_STDERR_ARTIFACT_KIND, copy::AGENT_FILE_ERRORS),
    (RELAY_TRANSPORT_ARTIFACT_KIND, copy::AGENT_FILE_CONNECTION),
    (GUEST_OUTPUT_CAUSE_ARTIFACT_KIND, copy::AGENT_FILE_REJECTION),
    (TERMINAL_USE_ARTIFACT_KIND, copy::AGENT_FILE_TERMINAL),
];

fn built_in_tool_refused(cause: &AgentRunOutputInvalidCause) -> bool {
    matches!(
        cause,
        AgentRunOutputInvalidCause::CliRecordRejected {
            rejection: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::BuiltInTool
            },
            ..
        }
    )
}

fn stop_unseen(run: &AgentRun) -> bool {
    matches!(run.failure, Some(RunFailure::AppClosed | RunFailure::AppClosedLeftoversEnded))
}

fn cleanup_moved_end(detail: &AgentRunDetail) -> bool {
    detail
        .steps
        .iter()
        .find(|step| step.kind == RunStepKind::WorktreeCleanup)
        .is_some_and(|cleanup| cleanup.started_at_ms <= detail.run.updated_at_ms)
}

pub fn failure_line(failure: &RunFailure) -> String {
    let label = match failure {
        RunFailure::Admission => copy::AGENT_RUN_FAILURE_ADMISSION,
        RunFailure::ModelRequired | RunFailure::ModelUnavailable => {
            copy::AGENT_RUN_FAILURE_MODEL_UNAVAILABLE
        }
        RunFailure::SubscriptionRefreshFailed => copy::AGENT_RUN_FAILURE_SIGN_IN_EXPIRED,
        RunFailure::ModelAccountRefused { refusal } => return texts::errors::shown_reason(refusal),
        RunFailure::ModelRejected => copy::AGENT_RUN_FAILURE_MODEL_REJECTED,
        RunFailure::KeyAccountAnswerRequired => copy::AGENT_RUN_FAILURE_KEY_ACCOUNT_ANSWER_REQUIRED,
        RunFailure::ToolDenied | RunFailure::ToolStaleGrant => copy::AGENT_RUN_FAILURE_TOOL_DENIED,
        RunFailure::ToolTimedOut | RunFailure::ToolCancelled | RunFailure::ToolLimitExceeded => {
            copy::AGENT_RUN_FAILURE_TOOL_STOPPED
        }
        RunFailure::ToolResultRejected
        | RunFailure::ToolPathRejected
        | RunFailure::ToolProtocolRejected
        | RunFailure::ToolStreamRejected => copy::AGENT_RUN_FAILURE_TOOL_REJECTED,
        RunFailure::ToolServerActivationRejected | RunFailure::ToolServerLaunchRejected => {
            copy::AGENT_RUN_FAILURE_TOOL_SERVER
        }
        RunFailure::InvalidRequest | RunFailure::InvalidRequestAt(_) => {
            copy::COMMON_INVALID_REQUEST
        }
        RunFailure::Validation { reason } => {
            return copy::agent_runs_failure_with_detail(
                copy::AGENT_RUN_FAILURE_VALIDATION.as_str(),
                &escape_control(&texts::sentences::shown_failure(reason)),
            );
        }
        RunFailure::OutputUnread => copy::AGENT_RUN_FAILURE_OUTPUT_UNREAD,
        RunFailure::OutputInvalid { cause } if built_in_tool_refused(cause) => {
            copy::AGENT_RUN_FAILURE_BUILT_IN_TOOL
        }
        RunFailure::OutputInvalid { .. } => copy::AGENT_RUN_FAILURE_OUTPUT_INVALID,
        RunFailure::EnvironmentConfigurationInvalid
        | RunFailure::EnvironmentConfigurationVersion => {
            copy::AGENT_RUN_FAILURE_ENVIRONMENT_CONFIGURATION
        }
        RunFailure::EnvironmentSetupUnsupported
        | RunFailure::EnvironmentSetupFailed
        | RunFailure::EnvironmentSetupTimedOut
        | RunFailure::EnvironmentNetworkUnavailable => copy::AGENT_RUN_FAILURE_ENVIRONMENT_SETUP,
        RunFailure::EnvironmentRepositoryUnavailable
        | RunFailure::EnvironmentLayerUnavailable
        | RunFailure::EnvironmentRestoreUnavailable
        | RunFailure::EnvironmentOverlayUnavailable => copy::AGENT_RUN_FAILURE_ENVIRONMENT_LAYER,
        RunFailure::IsolationUnavailable => copy::AGENT_RUN_FAILURE_ISOLATION_UNAVAILABLE,
        RunFailure::ForkConfirmationRequired => copy::AGENT_RUN_FAILURE_FORK_CONFIRMATION,
        RunFailure::LeaseOccupied => copy::AGENT_RUN_FAILURE_LEASE_OCCUPIED,
        RunFailure::LeaseFenced => copy::AGENT_RUN_FAILURE_LEASE_FENCED,
        RunFailure::WorktreeChanged => copy::AGENT_RUN_FAILURE_WORKTREE_CHANGED,
        RunFailure::SourceUnavailable => copy::AGENT_RUN_FAILURE_SOURCE_UNAVAILABLE,
        RunFailure::ParentFlowEnded => copy::AGENT_RUN_FAILURE_PARENT_FLOW_ENDED,
        RunFailure::SessionUnavailable => copy::AGENT_RUN_FAILURE_SESSION_UNAVAILABLE,
        RunFailure::InboxDeliveryFailed
        | RunFailure::InboxRelayUnavailable
        | RunFailure::InboxRelayExited { .. }
        | RunFailure::InboxProtocolRejected => copy::AGENT_RUN_FAILURE_INBOX,
        RunFailure::AgentCliExited { code, .. } => return copy::agent_runs_cli_exit(*code),
        RunFailure::UserLayerBaseIncompatible => copy::AGENT_RUN_FAILURE_USER_LAYER,
        RunFailure::StagedBundleMismatch { .. } => copy::AGENT_RUN_FAILURE_BUNDLE_MISMATCH,
        RunFailure::RunnerHostRejected { cause } => {
            return escape_control(&texts::outcomes::host_failure(cause));
        }
        RunFailure::RunnerLost
        | RunFailure::RunnerStageFailed { .. }
        | RunFailure::RunnerFailed => copy::AGENT_RUN_FAILURE_RUNNER,
        RunFailure::AppClosed => copy::AGENT_RUN_FAILURE_APP_CLOSED,
        RunFailure::AppClosedLeftoversEnded => copy::AGENT_RUN_FAILURE_LEFTOVERS_ENDED,
        RunFailure::RunnerExitCode { code } => return copy::agent_runs_runner_exit(*code),
        RunFailure::EgressSocketStalled => copy::AGENT_RUN_FAILURE_EGRESS_STALLED,
        RunFailure::LimitAttemptsExhausted => copy::AGENT_RUN_FAILURE_ATTEMPTS_EXHAUSTED,
        RunFailure::StopUnconfirmed => copy::AGENT_RUN_FAILURE_STOP_UNCONFIRMED,
        RunFailure::Persistence => copy::AGENT_RUN_FAILURE_PERSISTENCE,
    };
    label.to_owned()
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ConsoleTab {
        #[default]
        Output => (copy::AGENT_FILE_OUTPUT.as_str(), "output"),
        RawOutput => (copy::AGENT_RUN_TAB_RAW.as_str(), "raw-output"),
        Artifacts => (copy::AGENT_PAGE_FILES.as_str(), "artifacts"),
        Egress => (copy::AGENT_RUN_TAB_EGRESS.as_str(), "egress"),
    }
    label: &'static str = 0;
    slug: &'static str = 1;
}

#[derive(Debug, Clone, Default)]
pub struct LineBuffer {
    lines: VecDeque<SharedString>,
    dropped: usize,
}

impl LineBuffer {
    pub fn push_text(&mut self, text: &str) {
        self.lines.extend(text.lines().map(|line| SharedString::from(escape_control(line))));
        while self.lines.len() > CONSOLE_MAX_LINES {
            self.lines.pop_front();
            self.dropped += 1;
        }
    }

    pub fn lines(&self) -> &VecDeque<SharedString> {
        &self.lines
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }

    fn clear(&mut self) {
        self.lines.clear();
        self.dropped = 0;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogContent {
    pub lines: Vec<SharedString>,
    pub dropped: usize,
    pub empty: ::texts::Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactCursor {
    pub artifact_id: String,
    pub agent_output: bool,
    pub next_offset: u64,
    pub eof: bool,
}

#[derive(Debug, Clone)]
pub struct ConsoleState {
    pub tab: ConsoleTab,
    pub follow: bool,
    pub output: LineBuffer,
    pub readable: LineBuffer,
    pub commands: Vec<ReadableLine>,
    pub output_read: bool,
    pub artifact_text: LineBuffer,
    artifact_source: String,
    pub output_loaded_for: Option<AgentRunId>,
    pub artifact: Option<ArtifactCursor>,
}

impl Default for ConsoleState {
    fn default() -> Self {
        Self {
            tab: ConsoleTab::default(),
            follow: true,
            output: LineBuffer::default(),
            readable: LineBuffer::default(),
            commands: Vec::new(),
            output_read: false,
            artifact_text: LineBuffer::default(),
            artifact_source: String::new(),
            output_loaded_for: None,
            artifact: None,
        }
    }
}

impl ConsoleState {
    fn reset_content(&mut self) {
        self.output.clear();
        self.readable.clear();
        self.commands.clear();
        self.output_read = false;
        self.clear_artifact_text();
        self.output_loaded_for = None;
        self.artifact = None;
    }

    fn clear_artifact_text(&mut self) {
        self.artifact_text.clear();
        self.artifact_source.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    Nothing,
    Run(AgentRunId),
    Missing(AgentRunId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunAnswer {
    Report(UntrustedReport),
    Text(String),
}

fn run_answer(reviewer: bool, output: &str) -> Option<RunAnswer> {
    let reply = final_agent_reply(output).ok().filter(|reply| !reply.trim().is_empty())?;
    let report = reviewer.then(|| read_review_report(&reply).ok()).flatten();
    Some(match report {
        Some(report) => RunAnswer::Report(report),
        None => RunAnswer::Text(bounded_passage(&reply, MAX_AGENT_RUN_TEXT_BYTES)),
    })
}

pub fn review_answers(verdict: &str) -> Vec<RunAnswer> {
    let reports: Option<Vec<RunAnswer>> = verdict
        .split_once(VERDICT_SEPARATOR)
        .and_then(|(_, reports)| reports.lines().map(reviewed_report).collect());
    match reports.filter(|reports| !reports.is_empty()) {
        Some(reports) => reports,
        None => vec![RunAnswer::Text(bounded_passage(verdict, MAX_AGENT_RUN_TEXT_BYTES))],
    }
}

fn reviewed_report(line: &str) -> Option<RunAnswer> {
    let report: LocalAgentReviewReport = serde_json::from_str(line).ok()?;
    let suggestions = report.suggestions.into_iter().map(|suggestion| UntrustedSuggestion {
        file_path: suggestion.file_path,
        side: suggestion.side,
        line: suggestion.line,
        body: suggestion.body,
        replacement: suggestion.replacement,
    });
    Some(RunAnswer::Report(UntrustedReport {
        dependency_audit: report.dependency_audit,
        api_audit: report.api_audit,
        suggestions: suggestions.collect(),
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayOutcome {
    Refresh(Vec<AgentRunId>),
    Reload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentRunAction {
    SetMode(AgentsMode),
    OpenTicket(String),
    SetTaskFlowMenu(bool),
    PickTaskFlow(Option<FlowPick>),
    Select(AgentRunId),
    ToggleGroup(RunGroup),
    Control(AgentRunId, RunControl),
    ConfirmControl,
    DismissConfirm,
    SetTab(ConsoleTab),
    CopyLog,
    ToggleLogWrap,
    FoldLog(LogFold),
    OpenWindow(AgentWindow),
    CloseWindow,
    OpenFlowRun,
    OpenChecks,
    AddSignIn,
    ToggleFollow,
    OpenArtifact(String),
    LoadMoreArtifact,
    LoadMoreHistory,
    OpenWorktree,
    OpenChanges,
    ReadChangesAgain,
    OpenTerminal,
    WatchOutput,
    TakeOver,
    NewTask,
    SetRepositoryPicker(bool),
    PickTaskRepository(usize),
    EditTask(TaskField, String),
    SetTaskKind(TaskKind),
    SubmitTask,
    CloseTask,
    ClearTaskBase,
    RetryTicketDescription,
    SetTaskBranchMenu(BranchSlot, bool),
    PickTaskBranch(BranchSlot, String),
    AnswerToolCall { call_id: String, approve: bool },
    SetTaskAccountMenu(bool),
    PickTaskAccount(Option<AccountId>),
    PickStartAnswer(StartAnswer),
    ConfirmStartAnswer,
    CancelStartQuestion,
    OpenAgentsDocs,
    OpenAgentAccessQuestion,
    ApproveEnvironment,
}

fn egress_reason_label(reason: EgressDenyReason) -> ::texts::Text {
    match reason {
        EgressDenyReason::HostNotAllowed | EgressDenyReason::KnownHostBlocked => {
            copy::AGENT_RUN_EGRESS_HOST_NOT_ALLOWED
        }
        EgressDenyReason::HostApprovalRequired => copy::AGENT_RUN_EGRESS_HOST_APPROVAL_REQUIRED,
        EgressDenyReason::FlowLimit => copy::AGENT_RUN_EGRESS_FLOW_LIMIT,
        EgressDenyReason::SocketStalled => copy::AGENT_RUN_EGRESS_SOCKET_STALLED,
        EgressDenyReason::ResolutionTimedOut => copy::AGENT_RUN_EGRESS_RESOLUTION_TIMED_OUT,
        EgressDenyReason::AddressForbidden => copy::AGENT_RUN_EGRESS_ADDRESS_FORBIDDEN,
        EgressDenyReason::InvalidRequest => copy::COMMON_INVALID_REQUEST,
        EgressDenyReason::RequestTooLarge => copy::AGENT_RUN_EGRESS_REQUEST_TOO_LARGE,
        EgressDenyReason::IdentityUnverified => copy::AGENT_RUN_EGRESS_IDENTITY_UNVERIFIED,
        EgressDenyReason::RedirectNotAllowed => copy::AGENT_RUN_EGRESS_REDIRECT_NOT_ALLOWED,
        EgressDenyReason::ResolutionChanged => copy::AGENT_RUN_EGRESS_RESOLUTION_CHANGED,
        EgressDenyReason::CredentialUnavailable => copy::AGENT_RUN_EGRESS_CREDENTIAL_UNAVAILABLE,
        EgressDenyReason::PathNotAllowed => copy::AGENT_RUN_EGRESS_PATH_NOT_ALLOWED,
        EgressDenyReason::ForeignCredential => copy::AGENT_RUN_EGRESS_FOREIGN_CREDENTIAL,
        EgressDenyReason::TransportFailed => copy::AGENT_RUN_EGRESS_TRANSPORT_FAILED,
    }
}

fn keep_loaded(fresh: &mut AgentRunDetail, held: AgentRunDetail) {
    let last_step = fresh.steps.last().map(|step| step.sequence);
    let steps = held.steps.into_iter().filter(|step| Some(step.sequence) > last_step);
    fresh.steps.extend(steps.take_while(|step| step.state != RunStepState::Started));
    let last_step = fresh.steps.last().map(|step| step.sequence);
    fresh.next_step_sequence = fresh.next_step_sequence.and(last_step);
    let last_artifact = fresh.artifacts.last().map(|artifact| artifact.id.clone());
    fresh.artifacts.extend(
        held.artifacts.into_iter().filter(|artifact| Some(&artifact.id) > last_artifact.as_ref()),
    );
    let last_artifact = fresh.artifacts.last().map(|artifact| artifact.id.clone());
    fresh.next_artifact_id = fresh.next_artifact_id.take().and(last_artifact);
}

pub type ControlRequest = (AgentRunId, u64, RunControl);
pub type HistoryRequest = (AgentRunId, Option<u64>, Option<String>);

const FIRST_REVISION: u64 = 1;

pub fn publish_notice(outcome: &AuthorPublishOutcome) -> (MessageSeverity, String) {
    let text = match outcome {
        AuthorPublishOutcome::Published { record } => {
            let text = match record.revision {
                FIRST_REVISION => copy::AGENT_RUNS_PUBLISHED,
                _ => copy::AGENT_RUNS_REVISED,
            };
            return (MessageSeverity::Info, text.to_owned());
        }
        AuthorPublishOutcome::ProjectionPending { .. } => copy::AGENT_RUNS_PUBLISH_PENDING,
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::Uncommitted { files },
        } => {
            let files: Vec<String> = files.iter().map(|file| escape_control(file)).collect();
            return (MessageSeverity::Warning, copy::agent_runs_publish_uncommitted(&files));
        }
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::IgnoredOnly { files },
        } => {
            let files: Vec<String> = files.iter().map(|file| escape_control(file)).collect();
            return (MessageSeverity::Warning, copy::agent_runs_publish_ignored(&files));
        }
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::SignInToken,
        } => copy::AGENT_RUNS_PUBLISH_SIGN_IN_TOKEN,
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::NestedRepository,
        } => copy::AGENT_RUNS_PUBLISH_NESTED_REPOSITORY,
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::Unreadable,
        } => copy::AGENT_RUNS_PUBLISH_UNREADABLE,
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::NoChanges,
        } => copy::AGENT_RUNS_PUBLISH_NO_CHANGES,
        AuthorPublishOutcome::Unavailable { .. } => copy::AGENT_RUNS_PUBLISH_UNAVAILABLE,
        AuthorPublishOutcome::Refused { reason } => match reason {
            AuthorPublishRefusal::Busy => copy::AGENT_RUNS_PUBLISH_BUSY,
            AuthorPublishRefusal::Changed => copy::AGENT_RUNS_PUBLISH_CHANGED,
            AuthorPublishRefusal::AlreadyExists => copy::AGENT_RUNS_PUBLISH_EXISTS,
            AuthorPublishRefusal::Merged => copy::AGENT_RUNS_PUBLISH_MERGED,
            AuthorPublishRefusal::Missing => copy::AGENT_RUNS_PUBLISH_MISSING,
            AuthorPublishRefusal::Corrupt => copy::AGENT_RUNS_PUBLISH_CORRUPT,
            AuthorPublishRefusal::RevisionExhausted => copy::AGENT_RUNS_PUBLISH_EXHAUSTED,
            AuthorPublishRefusal::EarlierIdentity => copy::AGENT_RUNS_PUBLISH_EARLIER,
        },
    };
    (MessageSeverity::Warning, text.to_owned())
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    pub progress: RunProgress,
    pub id: AgentRunId,
    pub title: String,
    pub repository: String,
    pub state_label: &'static str,
    pub tone: BadgeTone,
    pub needs_you: bool,
    pub newly_completed: bool,
    pub waiting_calls: usize,
    pub age: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceLoad {
    Loading,
    Failed,
    Loaded,
}

#[derive(Debug, Clone)]
pub struct AgentRunsModel {
    query: String,
    visible: RefCell<Vec<(RunGroup, Vec<usize>)>>,
    visible_fresh: Cell<bool>,
    window: Option<AgentWindow>,
    flow: Option<(AgentRunId, FlowExecution)>,
    model_pool: Option<(AgentRunId, ModelPoolObservability)>,
    full_sign_in: Option<ModelSignIn>,
    changes: Option<(AgentRunId, AgentRunChanges)>,
    output_tail: Option<(AgentRunId, Vec<ReadableLine>)>,
    answer: Option<(AgentRunId, Option<RunAnswer>)>,
    first_result: Option<(AgentRunId, Option<RunAnswer>)>,
    unread_inbox: Option<AgentRunId>,
    pub mode: AgentsMode,
    scope: AgentsScope,
    home: Option<String>,
    chosen: HashMap<String, AgentRunId>,
    repositories: Vec<AgentRunRepository>,
    earlier_runs: HashMap<AgentRunId, AgentRunId>,
    runs: Vec<AgentRun>,
    selected: Option<AgentRunId>,
    newly_flagged: Option<AgentRunId>,
    pinned: Option<AgentRunId>,
    detail: Option<AgentRunDetail>,
    last_sequence: u64,
    reload_cursor: Option<u64>,
    folded: HashSet<RunGroup>,
    console: ConsoleState,
    confirm: Option<(AgentRunId, RunControl)>,
    waiting_calls: Vec<WaitingToolCall>,
    leases: Vec<AgentWorktreeLease>,
    stats: Vec<RepositoryAgentRunStats>,
    metrics: HashMap<AgentRunId, (u64, AgentRunMetrics)>,
    metrics_ticket: u64,
    loaded: bool,
    unavailable: Option<AgentRunsUnavailableReason>,
    repository_choice: Option<RepositoryAgentChoice>,
    repository_choice_load: ChoiceLoad,
}

impl Default for AgentRunsModel {
    fn default() -> Self {
        Self {
            query: String::new(),
            visible: RefCell::default(),
            visible_fresh: Cell::new(false),
            window: None,
            flow: None,
            model_pool: None,
            full_sign_in: None,
            changes: None,
            output_tail: None,
            answer: None,
            first_result: None,
            unread_inbox: None,
            mode: AgentsMode::default(),
            scope: AgentsScope::default(),
            home: None,
            chosen: HashMap::new(),
            repositories: Vec::new(),
            earlier_runs: HashMap::new(),
            runs: Vec::new(),
            selected: None,
            newly_flagged: None,
            pinned: None,
            detail: None,
            last_sequence: 0,
            reload_cursor: None,
            folded: HashSet::new(),
            console: ConsoleState::default(),
            confirm: None,
            waiting_calls: Vec::new(),
            leases: Vec::new(),
            stats: Vec::new(),
            metrics: HashMap::new(),
            metrics_ticket: 0,
            loaded: false,
            unavailable: None,
            repository_choice: None,
            repository_choice_load: ChoiceLoad::Loading,
        }
    }
}

fn flagged(run: &AgentRun) -> bool {
    run.failure.is_some() || RunGroup::of(run.state) == RunGroup::NeedsYou
}

pub fn tool_call_deadline(call: &WaitingToolCall, now_seconds: i64) -> String {
    let left = (call.deadline_ms / MILLIS_PER_SECOND).saturating_sub(now_seconds).max(0);
    copy::agent_tool_call_deadline(elapsed_label(left))
}

fn short_id(run_id: AgentRunId) -> String {
    run_id.to_hex().chars().take(SHORT_RUN_ID_CHARS).collect()
}

pub fn run_title(run: &AgentRun) -> String {
    named_run_title(run.display_name.as_deref(), run.kind, run.run_id)
}

pub(super) fn named_run_title(name: Option<&str>, kind: RunKind, run_id: AgentRunId) -> String {
    match name {
        Some(name) => escape_control(name),
        None => {
            let label = match kind {
                RunKind::Reviewer => copy::COMMON_REVIEW,
                RunKind::AccountSignIn => return run_kind_label(kind).to_owned(),
                RunKind::LocalTask
                | RunKind::Author
                | RunKind::Conflict
                | RunKind::UserLayerBuild => run_kind_label(kind),
            };
            copy::agent_runs_short_title(label.as_str(), &short_id(run_id))
        }
    }
}

fn state_reason(run: &AgentRun) -> String {
    run.failure.as_ref().map_or_else(|| run_state_label(run.state).to_owned(), failure_line)
}

fn matches_query(run: &AgentRun, needle: &str) -> bool {
    needle.is_empty()
        || [
            Some(run_title(run)),
            Some(run_kind_label(run.kind).to_owned()),
            Some(run.repository_id.to_string()),
            run.worktree_path.as_ref().map(ToString::to_string),
        ]
        .into_iter()
        .flatten()
        .any(|field| field.to_lowercase().contains(needle))
}

pub(super) fn sum_reported(values: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    values.flatten().reduce(u64::saturating_add)
}

pub(super) fn cost_label<'a>(
    cost: Option<u64>,
    rows: impl IntoIterator<Item = &'a AgentTypeRunStats>,
) -> Option<String> {
    let mut rows = rows.into_iter().filter(|row| row.run_count > 0).peekable();
    let included =
        rows.peek().is_some() && rows.all(|row| row.subscription_run_count == row.run_count);
    match cost {
        Some(micros) => Some(copy::agent_runs_cost_usd(micros)),
        None => included.then(|| copy::COMMON_SUBSCRIPTION.to_owned()),
    }
}

pub(super) fn usage_totals(rows: &[AgentTypeRunStats]) -> (Option<u64>, Option<u64>) {
    (
        sum_reported(rows.iter().flat_map(|kind| [kind.input_tokens, kind.output_tokens])),
        sum_reported(rows.iter().map(|kind| kind.cost_micros_usd)),
    )
}

impl AgentRunsModel {
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn unavailable(&self) -> bool {
        self.unavailable_reason().is_some()
    }

    pub fn unavailable_reason(&self) -> Option<AgentRunsUnavailableReason> {
        self.unavailable.filter(|_| self.scope == AgentsScope::Repository)
    }

    pub fn set_repository(&mut self, repository: Option<&Path>) {
        self.unavailable = repository_unavailable_reason(repository);
        self.home = self
            .repositories
            .iter()
            .find(|known| repository.is_some() && known.folder.as_deref() == repository)
            .map(|known| known.id.clone());
        self.leases.clear();
        self.repository_choice = None;
        self.repository_choice_load = ChoiceLoad::Loading;
        self.window = None;
        self.visible_fresh.set(false);
        self.keep_selection_shown();
    }

    pub fn scope(&self) -> AgentsScope {
        self.scope
    }

    pub fn set_scope(&mut self, scope: AgentsScope) {
        if self.scope == scope {
            return;
        }
        self.scope = scope;
        self.window = None;
        self.confirm = None;
        self.visible_fresh.set(false);
        self.keep_selection_shown();
    }

    fn keep_selection_shown(&mut self) {
        if self.selected_run().is_none_or(|run| self.in_scope(run)) {
            return;
        }
        self.selected = None;
        self.pinned = None;
        self.detail = None;
        self.console.reset_content();
        self.select_first();
    }

    fn select_first(&mut self) {
        let chosen = self.home.as_ref().and_then(|home| self.chosen.get(home)).copied();
        let chosen =
            chosen.filter(|run_id| self.run(*run_id).is_some_and(|run| self.in_scope(run)));
        let first = chosen.or_else(|| {
            self.visible_groups()
                .into_iter()
                .find(|(group, _)| !self.is_folded(*group))
                .and_then(|(_, runs)| runs.first().map(|run| run.run_id))
        });
        if let Some(first) = first {
            self.select(first);
        }
    }

    fn at_home(&self, run: &AgentRun) -> bool {
        self.repositories.is_empty() || self.home.as_ref() == Some(&run.repository_id)
    }

    pub fn in_scope(&self, run: &AgentRun) -> bool {
        self.scope == AgentsScope::AllRepositories || self.home.as_ref() == Some(&run.repository_id)
    }

    pub fn scope_is_empty(&self) -> bool {
        !self.runs.iter().any(|run| self.in_scope(run))
    }

    pub fn apply_overview(&mut self, overview: AgentRunOverview) {
        self.home = overview.home;
        self.repositories = overview.repositories;
        self.apply_runs(overview.runs);
    }

    fn repository_of(&self, run: &AgentRun) -> Option<&AgentRunRepository> {
        self.repositories.iter().find(|known| known.id == run.repository_id)
    }

    pub fn folder_of(&self, run_id: AgentRunId) -> Option<PathBuf> {
        self.repository_of(self.run(run_id)?)?.folder.clone()
    }

    pub fn folder_missing(&self, run: &AgentRun) -> bool {
        self.repository_of(run).is_some_and(|known| known.folder.is_none())
    }

    pub fn repository_label(&self, run: &AgentRun) -> Option<String> {
        (self.scope != AgentsScope::Repository).then(|| self.repository_name(run))
    }

    pub fn repository_path(&self, run: &AgentRun) -> String {
        match self.folder_of(run.run_id) {
            Some(folder) => escape_control(&folder.display().to_string()),
            None => escape_control(&run.repository_id),
        }
    }

    fn repository_name(&self, run: &AgentRun) -> String {
        let common = Path::new(&run.repository_id);
        match shared_types::folder_of_git_directory(common).file_name() {
            Some(name) => escape_control(&name.to_string_lossy()),
            None => escape_control(&run.repository_id),
        }
    }

    pub fn needs_you_count(&self) -> usize {
        self.runs.iter().filter(|run| self.group_of(run) == RunGroup::NeedsYou).count()
    }

    pub fn home_needs_you_count(&self) -> usize {
        let home = self.home.as_ref();
        self.runs
            .iter()
            .filter(|run| home == Some(&run.repository_id))
            .filter(|run| self.group_of(run) == RunGroup::NeedsYou)
            .count()
    }

    pub fn home_running_count(&self) -> usize {
        self.runs
            .iter()
            .filter(|run| self.at_home(run) && RunGroup::of(run.state) == RunGroup::Active)
            .count()
    }

    pub fn live_repositories(&self) -> Vec<PathBuf> {
        let mut ids: Vec<&str> = self
            .runs
            .iter()
            .filter(|run| {
                RunGroup::of(run.state) == RunGroup::Active
                    || self.calls_of(run.run_id).next().is_some()
            })
            .map(|run| run.repository_id.as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter().map(PathBuf::from).collect()
    }

    pub fn run_folders_of_repositories(&self) -> Vec<String> {
        self.repositories
            .iter()
            .filter_map(|known| known.folder.as_deref().and_then(Path::to_str))
            .map(str::to_owned)
            .collect()
    }

    pub fn controls_of(&self, run: &AgentRun) -> Vec<RunControl> {
        let mut controls = run_controls(run.state, run.kind);
        if self.folder_missing(run) {
            controls.retain(|control| matches!(control, RunControl::Cancel | RunControl::Finish));
        }
        if self.unread_inbox != Some(run.run_id) {
            controls.retain(|control| *control != RunControl::CheckInbox);
        }
        controls
    }

    pub fn set_repository_choice(&mut self, choice: Option<RepositoryAgentChoice>) -> bool {
        let changed = !self.repository_choice_loaded() || self.repository_choice != choice;
        self.repository_choice = choice;
        self.repository_choice_load = ChoiceLoad::Loaded;
        changed
    }

    pub fn repository_choice_requested(&mut self) {
        if self.repository_choice_load == ChoiceLoad::Failed {
            self.repository_choice_load = ChoiceLoad::Loading;
        }
    }

    pub fn repository_choice_failed(&mut self) {
        if self.repository_choice_load == ChoiceLoad::Loading {
            self.repository_choice_load = ChoiceLoad::Failed;
        }
    }

    pub fn repository_choice_load(&self) -> ChoiceLoad {
        self.repository_choice_load
    }

    pub fn repository_choice(&self) -> Option<RepositoryAgentChoice> {
        self.repository_choice
    }

    pub fn repository_choice_loaded(&self) -> bool {
        self.repository_choice_load == ChoiceLoad::Loaded
    }

    pub fn repository_choice_unset(&self, run: &AgentRun) -> bool {
        let waiting =
            |choice| workspace_runtime::agent_runs::is_queued_waiting_for_choice(run.state, choice);
        match self.repository_of(run) {
            Some(known) if self.home.as_ref() != Some(&known.id) => {
                known.folder.is_some() && waiting(known.choice)
            }
            Some(_) | None => self.repository_choice_loaded() && waiting(self.repository_choice),
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.visible_fresh.set(false);
    }

    pub fn activity<'a>(
        &self,
        calls: impl IntoIterator<Item = &'a ToolCallRecord>,
        messages: impl IntoIterator<Item = &'a BusConversationEntry>,
    ) -> Vec<ActivityRow> {
        let changes = self.change_set();
        let commits = changes.map_or(&[][..], |set| set.commits.as_slice());
        let files = changes.map_or(&[][..], |set| set.files.as_slice());
        let total_files = changes.map_or(0, |set| set.total_files);
        let commands = &self.console.commands;
        let worked = AgentWork { commits, files, total_files, commands };
        let rows =
            self.selected_detail().map(|detail| activity_rows(detail, calls, messages, &worked));
        rows.into_iter().flatten().collect()
    }

    pub fn window(&self) -> Option<AgentWindow> {
        self.window
    }

    pub fn open_window(&mut self, window: AgentWindow) {
        self.window = Some(window);
    }

    pub fn close_window(&mut self) {
        self.window = None;
    }

    pub fn apply_flow(&mut self, run_id: AgentRunId, execution: Option<FlowExecution>) {
        if self.selected == Some(run_id)
            && let Some(execution) = execution
        {
            self.flow = Some((run_id, execution));
        }
    }

    pub fn flow_link(&self) -> Option<&FlowExecution> {
        self.flow
            .as_ref()
            .filter(|(run_id, _)| self.selected == Some(*run_id))
            .map(|(_, link)| link)
    }

    pub fn state_tail(&self) -> Option<(String, BadgeTone)> {
        let run = self.selected_run()?;
        match run.state {
            RunState::Cancelled => Some((copy::AGENT_RUN_TAIL_STOPPED.into(), BadgeTone::Neutral)),
            RunState::Queued if self.repository_choice_unset(run) => {
                Some((copy::AGENT_ACCESS_WAITING_FOR_CHOICE.into(), BadgeTone::Warning))
            }
            RunState::Queued | RunState::WaitingForAccount => {
                let line = match self.selected_detail().and_then(|detail| detail.queue_wait) {
                    Some(AgentRunQueueWait::RepositoryBusy) => copy::AGENT_RUN_TAIL_REPOSITORY_BUSY,
                    Some(AgentRunQueueWait::SignInsInUse) => copy::AGENT_RUN_TAIL_SIGN_INS_IN_USE,
                    Some(AgentRunQueueWait::ForkConfirmation) => {
                        copy::AGENT_RUN_TAIL_FORK_CONFIRMATION
                    }
                    Some(AgentRunQueueWait::Capacity) | None => copy::AGENT_RUN_TAIL_WAITING,
                };
                Some((line.into(), BadgeTone::Neutral))
            }
            RunState::Failed | RunState::RecoveryBlocked => {
                Some((state_reason(run), BadgeTone::Danger))
            }
            RunState::Paused => Some((state_reason(run), BadgeTone::Warning)),
            _ => None,
        }
    }

    pub fn attention(&self) -> Option<(String, Option<String>)> {
        let run = self.selected_run()?;
        if run.state == RunState::Queued && self.repository_choice_unset(run) {
            return Some((copy::AGENT_ACCESS_WAITING_FOR_CHOICE.to_owned(), None));
        }
        let noticed = self.newly_flagged == Some(run.run_id)
            || run.failure == Some(RunFailure::SubscriptionRefreshFailed);
        (flagged(run) && noticed).then(|| {
            let summary =
                copy::agent_run_event(&run_title(run), run_state_label(run.state).as_str());
            (summary, run.failure.as_ref().map(failure_line))
        })
    }

    pub fn refused_sign_in_run(&self) -> Option<AgentRunId> {
        self.selected_run()
            .filter(|run| run.failure == Some(RunFailure::SubscriptionRefreshFailed))
            .map(|run| run.run_id)
    }

    pub fn queued_in_machine(&self) -> Vec<AgentRunId> {
        self.runs
            .iter()
            .filter(|run| {
                self.queued_for_machine(run)
                    && !matches!(run.kind, RunKind::UserLayerBuild | RunKind::AccountSignIn)
            })
            .map(|run| run.run_id)
            .collect()
    }

    fn queued_for_machine(&self, run: &AgentRun) -> bool {
        run.state == RunState::Queued
            && run.required_isolation == IsolationClass::MicroVm
            && !self.repository_choice_unset(run)
    }

    pub fn waits_at_limit(&self) -> bool {
        self.runs.iter().any(|run| {
            run.state == RunState::WaitingForAccount
                && run.required_isolation == IsolationClass::MicroVm
        })
    }

    pub fn full_sign_in(&self) -> Option<&ModelSignIn> {
        self.full_sign_in.as_ref()
    }

    pub fn waits_for_sign_in(&self, run: &AgentRun) -> bool {
        self.full_sign_in.is_some() && self.queued_for_machine(run)
    }

    pub fn apply_full_sign_in(&mut self, request: Option<ModelSignIn>) -> bool {
        let changed = self.full_sign_in != request;
        self.full_sign_in = request;
        changed
    }

    pub fn output_wanted(&self) -> Option<AgentRunId> {
        let run = self.selected_run()?;
        let wanted = match run.state {
            RunState::Idle => self.answer.as_ref().is_none_or(|held| held.0 != run.run_id),
            state => ended(state) && self.console.output_loaded_for != Some(run.run_id),
        };
        wanted.then_some(run.run_id)
    }

    pub fn output_pending(&self) -> bool {
        self.selected_run().is_some_and(|run| !ended(run.state))
    }

    pub fn answer_pending(&self) -> bool {
        self.selected_run().is_some_and(|run| {
            matches!(run.state, RunState::Completed | RunState::Idle)
                && !self.folder_missing(run)
                && self.answer.as_ref().is_none_or(|held| held.0 != run.run_id)
        })
    }

    pub fn settle_output(&mut self, run_id: AgentRunId) {
        if self.is_selected(run_id) && self.answer.as_ref().is_none_or(|held| held.0 != run_id) {
            self.answer = Some((run_id, None));
        }
    }

    pub fn apply_output_note(&mut self, run_id: AgentRunId, note: &str) {
        if self.is_selected(run_id) {
            self.show_output(note, false);
            self.console.output_loaded_for = Some(run_id);
            self.answer = Some((run_id, None));
        }
    }

    fn show_output(&mut self, text: &str, output_read: bool) {
        let console = &mut self.console;
        console.output.clear();
        console.output.push_text(text);
        console.readable.clear();
        console.commands.clear();
        for line in readable_output(text) {
            console.readable.push_text(&line.text);
            if matches!(line.kind, ReadableKind::Command { .. }) {
                console.commands.push(line);
            }
        }
        let older = console.commands.len().saturating_sub(theme::AGENT_ACTIVITY_MAX_ENTRIES);
        console.commands.drain(..older);
        console.output_read = output_read;
    }

    pub fn phase_lines(&self) -> Vec<String> {
        self.selected_detail()
            .into_iter()
            .flat_map(|detail| &detail.steps)
            .filter(|step| internal_phase(step.kind) && step.state == RunStepState::Failed)
            .map(|step| copy::agent_activity_step_failed(step_kind_label(step.kind).as_str()))
            .collect()
    }

    pub fn refusal_reason(&self) -> Option<String> {
        let failure = self.selected_run()?.failure.as_ref()?;
        match failure {
            RunFailure::OutputInvalid { cause } if !built_in_tool_refused(cause) => Some(
                bounded_line(&escape_control(&cause.to_string()), theme::AGENT_REASON_MAX_CHARS),
            ),
            failure => cli_exit_reason(failure),
        }
    }

    pub fn artifacts(&self) -> &[AgentArtifact] {
        self.selected_detail().map_or(&[][..], |detail| detail.artifacts.as_slice())
    }

    pub fn egress_lines(&self) -> Vec<String> {
        let Some(detail) = self.selected_detail() else {
            return Vec::new();
        };
        let denied = detail.egress_denials.iter().map(|denial| {
            copy::agent_runs_egress_denial(
                &escape_control(&denial.host),
                denial.port,
                egress_reason_label(denial.reason).as_str(),
                denial.count,
            )
        });
        let allowed = detail.egress_allowed.iter().map(|allowed| {
            copy::agent_runs_egress_allowed(
                &escape_control(&allowed.host),
                allowed.status,
                allowed.elapsed_ms,
            )
        });
        let overflow = [detail.egress_denial_overflow, detail.egress_allowed_overflow]
            .into_iter()
            .filter(|count| *count > 0)
            .map(copy::agent_runs_egress_overflow);
        denied.chain(allowed).chain(overflow).collect()
    }

    pub(super) fn selected_detail(&self) -> Option<&AgentRunDetail> {
        self.detail.as_ref().filter(|detail| self.selected == Some(detail.run.run_id))
    }

    pub fn apply_model_pool(&mut self, run_id: AgentRunId, pool: ModelPoolObservability) {
        self.model_pool = Some((run_id, pool));
    }

    pub fn selected_model_pool(&self) -> Option<&ModelPoolObservability> {
        self.model_pool
            .as_ref()
            .filter(|(run_id, _)| self.selected == Some(*run_id))
            .map(|(_, pool)| pool)
    }

    pub fn ticket_runs<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a AgentRun> {
        self.runs
            .iter()
            .filter(move |run| run.ticket_ref.as_deref() == Some(key) && self.at_home(run))
    }

    pub fn runs(&self) -> &[AgentRun] {
        &self.runs
    }

    pub fn folders(&self) -> impl Iterator<Item = AgentFolder> {
        self.runs.iter().filter_map(|run| {
            Some(AgentFolder {
                path: PathBuf::from(run.worktree_path.as_deref()?),
                isolation: run.required_isolation,
                working: RunGroup::of(run.state) == RunGroup::Active,
            })
        })
    }

    pub fn last_sequence(&self) -> u64 {
        self.last_sequence
    }

    pub fn console(&self) -> &ConsoleState {
        &self.console
    }

    pub fn is_folded(&self, group: RunGroup) -> bool {
        self.folded.contains(&group)
    }

    pub fn selection(&self) -> Selection {
        match self.selected {
            None => Selection::Nothing,
            Some(run_id) if self.run(run_id).is_some() => Selection::Run(run_id),
            Some(run_id) => Selection::Missing(run_id),
        }
    }

    pub fn selected_run(&self) -> Option<&AgentRun> {
        self.selected.and_then(|run_id| self.run(run_id))
    }

    pub fn run(&self, run_id: AgentRunId) -> Option<&AgentRun> {
        self.runs.iter().find(|run| run.run_id == run_id)
    }

    fn sort(&mut self) {
        self.visible_fresh.set(false);
        self.runs.sort_by(|left, right| {
            right
                .updated_at_ms
                .cmp(&left.updated_at_ms)
                .then_with(|| left.run_id.cmp(&right.run_id))
        });
    }

    pub fn apply_run(&mut self, run: AgentRun) {
        if let Some(detail) = self.detail.as_mut().filter(|detail| detail.run.run_id == run.run_id)
            && run.revision >= detail.run.revision
        {
            detail.run = run.clone();
        }
        let before = self.watched();
        match self.runs.iter_mut().find(|known| known.run_id == run.run_id) {
            Some(known) if run.revision >= known.revision => *known = run,
            Some(_) => {}
            None => self.runs.push(run),
        }
        self.sort();
        self.notice_change(before);
    }

    fn watched(&self) -> Option<(AgentRunId, RunState, Option<RunFailure>)> {
        self.selected_run().map(|run| (run.run_id, run.state, run.failure.clone()))
    }

    fn notice_change(&mut self, before: Option<(AgentRunId, RunState, Option<RunFailure>)>) {
        if let (Some((known, state, failure)), Some(run)) = (before, self.selected_run())
            && known == run.run_id
            && (state, &failure) != (run.state, &run.failure)
        {
            self.newly_flagged = flagged(run).then_some(known);
        }
    }

    pub fn apply_page(&mut self, page: AgentRunPage) {
        self.apply_runs(page.into_parts().0);
    }

    fn apply_runs(&mut self, runs: Vec<AgentRun>) {
        let before = self.watched();
        self.runs = runs;
        let kept = self
            .detail
            .as_ref()
            .map(|detail| detail.run.clone())
            .filter(|run| self.pinned == Some(run.run_id) && self.run(run.run_id).is_none());
        self.runs.extend(kept);
        self.sort();
        self.notice_change(before);
        self.loaded = true;
        let listed = self.selected_run().is_some_and(|run| self.in_scope(run));
        let awaited = self.selected.is_some() && self.selected == self.pinned;
        if !listed && !awaited {
            self.select_first();
        }
        if let Some(cursor) = self.reload_cursor.take() {
            self.last_sequence = self.last_sequence.max(cursor);
        }
    }

    pub fn next_metrics_ticket(&mut self) -> u64 {
        self.metrics_ticket += 1;
        self.metrics_ticket
    }

    pub fn apply_metrics(&mut self, ticket: u64, metrics: Vec<(AgentRunId, AgentRunMetrics)>) {
        let listed: HashSet<AgentRunId> = metrics.iter().map(|(run_id, _)| *run_id).collect();
        self.metrics.retain(|run_id, _| listed.contains(run_id));
        self.merge_metrics(ticket, metrics);
    }

    pub fn merge_metrics(&mut self, ticket: u64, metrics: Vec<(AgentRunId, AgentRunMetrics)>) {
        for (run_id, value) in metrics {
            if self.metrics.get(&run_id).is_none_or(|(held, _)| *held <= ticket) {
                self.metrics.insert(run_id, (ticket, value));
            }
        }
    }

    fn progress_of(&self, run_id: AgentRunId) -> RunProgress {
        self.metrics.get(&run_id).map_or(RunProgress::Unknown, |(_, metrics)| metrics.progress)
    }

    pub fn row_progress(&self, run: &AgentRun) -> RunProgress {
        if self.group_of(run) == RunGroup::Active {
            self.progress_of(run.run_id)
        } else {
            RunProgress::Unknown
        }
    }

    fn tokens_of(&self, run_id: AgentRunId) -> RunTokenUsage {
        self.metrics.get(&run_id).map_or(RunTokenUsage::NotReported, |(_, metrics)| metrics.tokens)
    }

    pub fn apply_detail(&mut self, mut detail: AgentRunDetail) {
        if self.selected != Some(detail.run.run_id) {
            return;
        }
        self.metrics.insert(detail.run.run_id, (self.metrics_ticket, detail.metrics));
        self.apply_run(detail.run.clone());
        if let Some(held) = self.detail.take().filter(|held| held.run.run_id == detail.run.run_id) {
            keep_loaded(&mut detail, held);
        }
        self.detail = Some(detail);
    }

    pub fn apply_replay(&mut self, replay: &AgentRunReplay) -> ReplayOutcome {
        if replay.gap_after_sequence.is_some() {
            self.reload_cursor = Some(replay.next_sequence);
            return ReplayOutcome::Reload;
        }
        let mut changed = Vec::new();
        for event in &replay.events {
            let Some(known) = self.run(event.run_id) else {
                self.reload_cursor = Some(replay.next_sequence);
                return ReplayOutcome::Reload;
            };
            if event.revision > known.revision {
                let mut run = known.clone();
                run.state = event.state;
                run.revision = event.revision;
                run.failure = event.failure.clone();
                self.apply_run(run);
                if !changed.contains(&event.run_id) {
                    changed.push(event.run_id);
                }
            }
        }
        self.last_sequence = self.last_sequence.max(replay.next_sequence);
        ReplayOutcome::Refresh(changed)
    }

    pub fn select(&mut self, run_id: AgentRunId) {
        if self.selected != Some(run_id) {
            self.detail = None;
            self.console.reset_content();
            self.answer = None;
            self.confirm = None;
            self.newly_flagged = None;
        }
        self.selected = Some(run_id);
        if let Some(repository) = self.run(run_id).map(|run| run.repository_id.clone()) {
            self.chosen.insert(repository, run_id);
        }
    }

    pub fn pin(&mut self, run_id: AgentRunId) {
        self.pinned = Some(run_id);
        self.select(run_id);
    }

    pub fn toggle_group(&mut self, group: RunGroup) {
        if !self.folded.remove(&group) {
            self.folded.insert(group);
        }
    }

    pub fn set_tab(&mut self, tab: ConsoleTab) {
        self.console.tab = tab;
    }

    pub fn log_content(&self) -> LogContent {
        let console = &self.console;
        let buffer = match console.tab {
            ConsoleTab::Output => &console.readable,
            ConsoleTab::RawOutput => &console.output,
            ConsoleTab::Artifacts => &console.artifact_text,
            ConsoleTab::Egress => {
                return LogContent {
                    lines: self.egress_lines().into_iter().map(SharedString::from).collect(),
                    dropped: 0,
                    empty: copy::AGENT_RUNS_EGRESS_EMPTY,
                };
            }
        };
        let mut lines: Vec<SharedString> = buffer.lines().iter().cloned().collect();
        if console.tab == ConsoleTab::Output {
            lines.extend(self.phase_lines().into_iter().map(SharedString::from));
            lines.extend(self.state_tail().map(|(text, _)| SharedString::from(text)));
        }
        let empty = if console.tab != ConsoleTab::Artifacts && self.output_pending() {
            copy::AGENT_RUNS_OUTPUT_PENDING
        } else {
            copy::AGENT_RUNS_NO_OUTPUT
        };
        LogContent { lines, dropped: buffer.dropped(), empty }
    }

    pub fn log_files(&self) -> Vec<&AgentArtifact> {
        let current = self.selected_run().map(|run| run.attempt.value());
        let superseded = |kind: &str| {
            let last = format!("{kind}{FINAL_OUTPUT_SUFFIX}");
            self.artifacts().iter().any(|other| other.kind == last)
        };
        let mut files: Vec<&AgentArtifact> = self
            .artifacts()
            .iter()
            .filter(|file| {
                let shown_first = self.console.output_read
                    && artifact_rank(&file.kind) == Some(RUN_OUTPUT_RANK)
                    && output_attempt(&file.kind).is_none_or(|attempt| Some(attempt) == current);
                !shown_first && !superseded(&file.kind)
            })
            .collect();
        files.sort_by_key(|file| {
            let rank = artifact_rank(&file.kind);
            (rank.is_none(), rank)
        });
        files
    }

    pub fn log_file_label(&self, file: &AgentArtifact) -> String {
        let attempts: HashSet<u64> =
            self.artifacts().iter().filter_map(|other| output_attempt(&other.kind)).collect();
        match output_attempt(&file.kind) {
            Some(attempt) if attempts.len() > 1 => copy::agent_runs_log_attempt(attempt),
            _ => copy::agent_runs_log_file(&artifact_name(&file.kind), file.size_bytes),
        }
    }

    pub fn history_notices(&self) -> Vec<String> {
        let Some(detail) = self.selected_detail() else {
            return Vec::new();
        };
        let steps =
            detail.next_step_sequence.map(|_| copy::agent_runs_partial_steps(detail.steps.len()));
        let artifacts = detail
            .next_artifact_id
            .as_ref()
            .map(|_| copy::agent_runs_partial_artifacts(detail.artifacts.len()));
        steps.into_iter().chain(artifacts).collect()
    }

    pub fn history_request(&self) -> Option<HistoryRequest> {
        let detail = self.selected_detail()?;
        (detail.next_step_sequence.is_some() || detail.next_artifact_id.is_some()).then(|| {
            (
                detail.run.run_id,
                detail.steps.last().map(|step| step.sequence),
                detail.artifacts.last().map(|artifact| artifact.id.clone()),
            )
        })
    }

    pub fn apply_history(&mut self, request: &HistoryRequest, page: AgentRunDetail) {
        if self.history_request().as_ref() != Some(request) {
            return;
        }
        let Some(held) = self.detail.as_mut() else {
            return;
        };
        held.steps.extend(page.steps);
        held.artifacts.extend(page.artifacts);
        held.next_step_sequence = page.next_step_sequence;
        held.next_artifact_id = page.next_artifact_id;
    }

    pub fn note_rerun(&mut self, run_id: AgentRunId, earlier: AgentRunId) {
        let closed = self.runs.iter().any(|run| run.run_id == earlier && stop_unseen(run));
        if closed {
            self.earlier_runs.insert(run_id, earlier);
        }
    }

    pub fn earlier_run(&self) -> Option<AgentRunId> {
        let earlier = self.earlier_runs.get(&self.selected?).copied()?;
        let kept = self.runs.iter().any(|run| {
            run.run_id == earlier
                && run.worktree_path.as_deref().is_some_and(|path| Path::new(path).exists())
                && !matches!(
                    run.disposition,
                    WorktreeDisposition::None | WorktreeDisposition::Removed
                )
        });
        kept.then_some(earlier)
    }

    pub fn openable_worktree(&self) -> Option<PathBuf> {
        let detail = self.selected_detail()?;
        (detail.worktree_availability == AgentHistoryWorktreeAvailability::Available)
            .then(|| detail.run.worktree_path.as_ref().map(PathBuf::from))
            .flatten()
    }

    pub fn terminal_place(&self) -> Option<(PathBuf, String)> {
        let run = &self.selected_detail()?.run;
        let host = run.required_isolation == IsolationClass::Host;
        host.then(|| self.openable_worktree()).flatten().map(|folder| (folder, run_title(run)))
    }

    pub fn machine_terminal(&self) -> Option<(AgentRunId, String)> {
        let run = &self.selected_detail()?.run;
        vm_terminal_availability(run.state, run.actual_isolation)
            .ok()
            .map(|()| (run.run_id, run_title(run)))
    }

    pub fn watchable(&self) -> Option<(AgentRunId, String)> {
        let run = &self.selected_detail()?.run;
        (run.state == RunState::Running).then(|| (run.run_id, run_title(run)))
    }

    pub fn takeover(&self) -> Option<(AgentRunId, u64, PathBuf, String)> {
        let run = &self.selected_detail()?.run;
        let (folder, name) = self.terminal_place()?;
        matches!(run.state, RunState::Running | RunState::Paused)
            .then(|| (run.run_id, run.revision, folder, name))
    }

    pub fn user_layer_line(&self) -> Option<(String, String)> {
        self.selected_detail()?.user_layer.as_ref().map(|layer| {
            let line = copy::agent_runs_user_layer(escape_control(&layer.name));
            (line, copy::agent_runs_artifact_digest(escape_control(&layer.sha256)))
        })
    }

    pub fn row_detail(&self, run: &AgentRun) -> String {
        match self.calls_of(run.run_id).next() {
            Some(call) => copy::agent_run_waits_for(call.tool.wire_name()),
            None if RunGroup::of(run.state) == RunGroup::NeedsYou => state_reason(run),
            None => run_kind_label(run.kind).to_owned(),
        }
    }

    pub fn group_of(&self, run: &AgentRun) -> RunGroup {
        if self.calls_of(run.run_id).next().is_some() {
            RunGroup::NeedsYou
        } else {
            RunGroup::of(run.state)
        }
    }

    pub fn running_count(&self) -> usize {
        self.runs.iter().filter(|run| RunGroup::of(run.state) == RunGroup::Active).count()
    }

    pub fn host_running(&self) -> bool {
        self.runs.iter().any(|run| {
            self.at_home(run)
                && run.actual_isolation == Some(IsolationClass::Host)
                && RunGroup::of(run.state) == RunGroup::Active
        })
    }

    pub fn waiting_calls(&self) -> &[WaitingToolCall] {
        &self.waiting_calls
    }

    pub fn calls_of(&self, run_id: AgentRunId) -> impl Iterator<Item = &WaitingToolCall> {
        self.waiting_calls.iter().filter(move |call| call.run_id == run_id)
    }

    pub fn apply_waiting_calls(&mut self, mut calls: Vec<WaitingToolCall>) -> bool {
        calls.retain(|call| self.run(call.run_id).is_some());
        let changed = self.waiting_calls != calls;
        self.waiting_calls = calls;
        self.visible_fresh.set(self.visible_fresh.get() && !changed);
        changed
    }

    pub fn take_waiting_call(&mut self, call_id: &str) -> Option<WaitingToolCall> {
        let index = self.waiting_calls.iter().position(|call| call.call_id == call_id)?;
        self.visible_fresh.set(false);
        Some(self.waiting_calls.remove(index))
    }

    pub fn toggle_follow(&mut self) {
        self.console.follow = !self.console.follow;
    }

    fn control_request(&self, run_id: AgentRunId, control: RunControl) -> Option<ControlRequest> {
        let run = self.run(run_id)?;
        self.controls_of(run).contains(&control).then_some((run_id, run.revision, control))
    }

    pub fn request(&mut self, run_id: AgentRunId, control: RunControl) -> Option<ControlRequest> {
        let request = self.control_request(run_id, control)?;
        if control.destructive() {
            self.confirm = Some((run_id, control));
            return None;
        }
        Some(request)
    }

    pub fn confirm(&mut self) -> Option<ControlRequest> {
        let (run_id, control) = self.confirm.take()?;
        self.control_request(run_id, control)
    }

    pub fn cancel_confirm(&mut self) {
        self.confirm = None;
    }

    pub fn ask_replace(&mut self, run_id: AgentRunId) {
        self.confirm = Some((run_id, RunControl::Publish));
    }

    pub fn pending_confirmation(&self) -> Option<(String, RunControl)> {
        let (run_id, control) = self.confirm?;
        self.run(run_id).map(|run| (run_title(run), control))
    }

    pub fn apply_leases(&mut self, leases: Vec<AgentWorktreeLease>) {
        self.leases = leases;
    }

    pub fn scoped_stats(&self) -> impl Iterator<Item = &RepositoryAgentRunStats> {
        self.stats.iter().filter(|stats| {
            self.scope == AgentsScope::AllRepositories
                || self.home.as_ref() == Some(&stats.repository_id)
        })
    }

    pub fn apply_stats(&mut self, stats: Vec<RepositoryAgentRunStats>) {
        self.stats = stats;
    }

    fn is_selected(&self, run_id: AgentRunId) -> bool {
        self.selected == Some(run_id)
    }

    pub fn apply_changes(&mut self, run_id: AgentRunId, changes: AgentRunChanges) {
        if !self.is_selected(run_id) {
            return;
        }
        self.changes = Some((run_id, changes));
    }

    pub fn selected_changes(&self) -> Option<&AgentRunChanges> {
        let held = self.changes.as_ref().filter(|held| Some(held.0) == self.selected);
        held.map(|held| &held.1)
    }

    pub fn change_set(&self) -> Option<&AgentRunChangeSet> {
        match self.selected_changes()? {
            AgentRunChanges::Available { changes } => Some(changes),
            AgentRunChanges::NoLongerAvailable { .. } | AgentRunChanges::NotReadInTime => None,
        }
    }

    pub fn changes_target(&self) -> Option<ChangesTarget> {
        changes_target(self.change_set()?, self.openable_worktree())
    }

    pub fn live_output_run(&self) -> Option<AgentRunId> {
        let run = self.selected_run()?;
        matches!(
            run.state,
            RunState::Preparing | RunState::Running | RunState::Pausing | RunState::Cancelling
        )
        .then_some(run.run_id)
    }

    pub fn output_tail(&self) -> &[ReadableLine] {
        let held = self.output_tail.as_ref().filter(|held| Some(held.0) == self.selected);
        held.map_or(&[][..], |held| held.1.as_slice())
    }

    pub fn answer(&self) -> Option<&RunAnswer> {
        self.held_answer(&self.first_result).or_else(|| self.held_answer(&self.answer))
    }

    pub fn later_answer(&self) -> Option<&RunAnswer> {
        let first = self.held_answer(&self.first_result)?;
        self.held_answer(&self.answer).filter(|later| *later != first)
    }

    fn held_answer<'a>(
        &self,
        held: &'a Option<(AgentRunId, Option<RunAnswer>)>,
    ) -> Option<&'a RunAnswer> {
        let held = held.as_ref().filter(|held| Some(held.0) == self.selected);
        held.and_then(|held| held.1.as_ref())
    }

    pub fn request_first_result(&mut self) -> Option<(AgentRunId, String)> {
        let detail = self.selected_detail()?;
        let run = &detail.run;
        let settled = matches!(run.state, RunState::Idle | RunState::Completed);
        if !settled || self.first_result.as_ref().is_some_and(|held| held.0 == run.run_id) {
            return None;
        }
        let first = detail
            .steps
            .iter()
            .find(|step| step.kind == RunStepKind::GuestExit && step.run_state == RunState::Idle)?;
        let attempt = first.attempt.value();
        if attempt >= run.attempt.value() {
            return None;
        }
        let artifact = detail.artifacts.iter().rfind(|file| {
            artifact_rank(&file.kind) == Some(RUN_OUTPUT_RANK)
                && output_attempt(&file.kind) == Some(attempt)
        })?;
        let request = (run.run_id, artifact.id.clone());
        self.first_result = Some((run.run_id, None));
        Some(request)
    }

    pub fn release_first_result(&mut self, run_id: AgentRunId) {
        self.first_result.take_if(|held| held.0 == run_id && held.1.is_none());
    }

    pub fn apply_first_result(&mut self, run_id: AgentRunId, text: &str) {
        let reviewer = self.run(run_id).is_some_and(|run| run.kind == RunKind::Reviewer);
        self.first_result = Some((run_id, run_answer(reviewer, text)));
    }

    pub fn apply_unread_inbox(&mut self, run_id: AgentRunId, unread: bool) {
        self.unread_inbox = unread.then_some(run_id);
    }

    fn keep_output_tail(&mut self, run_id: AgentRunId, text: &str) {
        let mut lines = readable_output(text);
        lines.drain(..lines.len().saturating_sub(theme::AGENT_PAGE_EXCERPT_LINES));
        self.output_tail = Some((run_id, lines));
    }

    pub fn apply_current_output(&mut self, run_id: AgentRunId, read: &RunOutputRead) {
        match read {
            RunOutputRead::Finished(output) => self.apply_output(run_id, output),
            RunOutputRead::Working(Some(log))
                if self.is_selected(run_id) && self.live_output_run() == Some(run_id) =>
            {
                self.console.output_loaded_for = None;
                self.answer = None;
                self.keep_output_tail(run_id, &log.text);
                self.show_output(&log.text, true);
            }
            RunOutputRead::Working(_) => {}
        }
    }

    pub fn apply_output(&mut self, run_id: AgentRunId, output: &AgentRunOutput) {
        self.apply_output_text(run_id, output.text().as_str());
    }

    pub fn apply_output_text(&mut self, run_id: AgentRunId, text: &str) {
        if !self.is_selected(run_id) {
            return;
        }
        if self.selected_run().is_some_and(|run| run.state != RunState::Idle) {
            self.console.output_loaded_for = Some(run_id);
        }
        self.show_output(text, !text.is_empty());
        let reviewer = self.selected_run().is_some_and(|run| run.kind == RunKind::Reviewer);
        self.answer = Some((run_id, run_answer(reviewer, text)));
    }

    pub fn begin_artifact(&mut self, artifact_id: String) {
        let agent_output = self.artifacts().iter().any(|file| {
            file.id == artifact_id && artifact_rank(&file.kind) == Some(RUN_OUTPUT_RANK)
        });
        self.console.tab = ConsoleTab::Artifacts;
        self.console.clear_artifact_text();
        self.console.artifact =
            Some(ArtifactCursor { artifact_id, agent_output, next_offset: 0, eof: false });
    }

    pub fn next_artifact_request(&self) -> Option<(String, u64)> {
        self.console
            .artifact
            .as_ref()
            .filter(|cursor| !cursor.eof)
            .map(|cursor| (cursor.artifact_id.clone(), cursor.next_offset))
    }

    pub fn apply_artifact_chunk(&mut self, chunk: &AgentArtifactChunk) -> Result<()> {
        let stale = || Error::Validation { reason: copy::AGENT_RUNS_ARTIFACT_STALE.to_owned() };
        let cursor = self.console.artifact.as_mut().ok_or_else(stale)?;
        if cursor.artifact_id != chunk.artifact_id || cursor.next_offset != chunk.offset {
            return Err(stale());
        }
        let text = std::str::from_utf8(&chunk.bytes).map_err(|_| Error::Validation {
            reason: copy::AGENT_RUNS_ARTIFACT_NOT_TEXT.to_owned(),
        })?;
        let length = u64::try_from(chunk.bytes.len()).map_err(|_| stale())?;
        cursor.next_offset = cursor.next_offset.saturating_add(length);
        cursor.eof = chunk.eof;
        if !cursor.agent_output {
            self.console.artifact_text.push_text(text);
            return Ok(());
        }
        self.console.artifact_source.push_str(text);
        self.console.artifact_text.clear();
        for line in readable_output(&self.console.artifact_source) {
            self.console.artifact_text.push_text(&line.text);
        }
        Ok(())
    }

    pub fn rows(&self, now_seconds: i64) -> Vec<RunRow> {
        self.grouped("")
            .into_iter()
            .flat_map(|(_, runs)| runs)
            .filter(|run| run.kind != RunKind::UserLayerBuild)
            .map(|run| RunRow {
                progress: self.row_progress(run),
                id: run.run_id,
                title: run_title(run),
                repository: self.repository_name(run),
                state_label: run_state_label(run.state).as_str(),
                tone: run_state_tone(run.state),
                needs_you: self.group_of(run) == RunGroup::NeedsYou,
                newly_completed: matches!(run.state, RunState::Idle | RunState::Completed)
                    && now_seconds.saturating_sub(run.updated_at_ms / MILLIS_PER_SECOND)
                        < SECONDS_PER_DAY,
                waiting_calls: self.calls_of(run.run_id).count(),
                age: run_started_label(run.updated_at_ms, now_seconds),
            })
            .collect()
    }

    pub fn visible_groups(&self) -> Vec<(RunGroup, Vec<&AgentRun>)> {
        if !self.visible_fresh.get() {
            let needle = self.needle();
            *self.visible.borrow_mut() = RunGroup::LISTED
                .into_iter()
                .map(|group| {
                    let indices = (0..self.runs.len())
                        .filter(|index| {
                            let run = &self.runs[*index];
                            self.in_scope(run)
                                && self.group_of(run).listed() == group
                                && matches_query(run, &needle)
                        })
                        .collect::<Vec<_>>();
                    (group, indices)
                })
                .filter(|(_, indices)| !indices.is_empty())
                .collect();
            self.visible_fresh.set(true);
        }
        self.visible
            .borrow()
            .iter()
            .map(|(group, indices)| {
                (*group, indices.iter().filter_map(|index| self.runs.get(*index)).collect())
            })
            .collect()
    }

    fn needle(&self) -> String {
        self.query.trim().to_lowercase()
    }

    fn grouped(&self, needle: &str) -> Vec<(RunGroup, Vec<&AgentRun>)> {
        RunGroup::LISTED
            .into_iter()
            .map(|group| {
                let runs = self.runs.iter().filter(|run| {
                    self.group_of(run).listed() == group && matches_query(run, needle)
                });
                (group, runs.collect::<Vec<_>>())
            })
            .filter(|(_, runs)| !runs.is_empty())
            .collect()
    }

    pub fn failure_reason(&self) -> Option<String> {
        let run = self.selected_run()?;
        let failure = run.failure.as_ref()?;
        let reason = failure_line(failure);
        let spent = matches!(
            failure,
            RunFailure::ModelAccountRefused { refusal: ModelKeyRefusal::SpendingLimit }
        );
        Some(match self.tokens_total(run.run_id).filter(|_| spent) {
            Some(tokens) => copy::agent_runs_spent(&reason, copy::agent_runs_tokens(tokens)),
            None => reason,
        })
    }

    pub fn tokens_total(&self, run_id: AgentRunId) -> Option<u64> {
        match self.tokens_of(run_id) {
            RunTokenUsage::Reported { input_tokens, output_tokens, .. } => {
                sum_reported([input_tokens, output_tokens].into_iter())
            }
            RunTokenUsage::NotReported => None,
        }
    }

    pub fn duration_label(&self, now_seconds: i64) -> Option<String> {
        let run = self.selected_run()?;
        if stop_unseen(run) && self.selected_detail().is_some_and(cleanup_moved_end) {
            return None;
        }
        let end = match RunGroup::of(run.state) {
            RunGroup::Finished | RunGroup::NeedsYou => run.updated_at_ms / MILLIS_PER_SECOND,
            RunGroup::Active | RunGroup::Queued => now_seconds,
        };
        Some(elapsed_label(end.saturating_sub(run.created_at_ms / MILLIS_PER_SECOND).max(0)))
    }

    pub fn facts(&self, now_seconds: i64) -> Vec<(&'static str, String)> {
        let Some(run) = self.selected_run() else {
            return Vec::new();
        };
        let expected = matches!(
            run.state,
            RunState::Queued | RunState::WaitingForAccount | RunState::Preparing
        );
        let isolation = run.actual_isolation.or(expected.then_some(run.required_isolation));
        let (input, output) = match self.tokens_of(run.run_id) {
            RunTokenUsage::Reported { input_tokens, output_tokens, .. } => {
                (input_tokens, output_tokens)
            }
            RunTokenUsage::NotReported => (None, None),
        };
        [
            isolation.map(|class| {
                (copy::AGENT_RUN_FACT_ISOLATION.as_str(), copy::agent_run_runs_in(class).to_owned())
            }),
            self.duration_label(now_seconds).map(|time| (copy::COMMON_TIME_ZEIT.as_str(), time)),
            Some((
                copy::COMMON_STARTED.as_str(),
                run_started_label(run.created_at_ms, now_seconds),
            )),
            input.map(|count| (copy::AGENT_RUN_FACT_TOKENS_IN.as_str(), group_thousands(count))),
            output.map(|count| (copy::AGENT_RUN_FACT_TOKENS_OUT.as_str(), group_thousands(count))),
            self.change_set().map(|set| {
                (copy::AGENT_CHANGES_STARTED_FROM.as_str(), short_oid(&set.start_commit))
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn worktree_path(&self) -> Option<String> {
        self.selected_run()?.worktree_path.as_deref().map(escape_control)
    }

    pub fn artifact_attempt(&self, artifact: &AgentArtifact) -> Option<u64> {
        let sequence = artifact.step_sequence?;
        let steps = &self.selected_detail()?.steps;
        steps.iter().find(|step| step.sequence == sequence).map(|step| step.attempt.value())
    }

    pub fn detail_facts(&self) -> Vec<(&'static str, String)> {
        let Some(run) = self.selected_run() else {
            return Vec::new();
        };
        let availability = self
            .selected_detail()
            .map(|detail| worktree_availability_label(detail.worktree_availability));
        let worktree = run.worktree_path.as_deref().map(|path| match availability {
            Some(label) => copy::agent_runs_worktree_fact(&escape_control(path), label.as_str()),
            None => escape_control(path),
        });
        let lease = self
            .leases
            .iter()
            .find(|lease| Some(&lease.worktree_path) == run.worktree_path.as_ref())
            .map(|lease| {
                copy::agent_runs_lease_holder(
                    &escape_control(&lease.owner),
                    &escape_control(&lease.task_id),
                )
            });
        let flow = self.flow_link().map(|execution| {
            let definition = &execution.definition;
            escape_control(&copy::flow_name(&definition.id, &definition.name))
        });
        let conflict = self
            .selected_detail()
            .and_then(|detail| detail.repository_conflict_run_id)
            .map(short_id);
        let earlier =
            self.earlier_run().map(|earlier| copy::agent_runs_earlier_changes(&short_id(earlier)));
        [
            Some((copy::AGENT_RUN_FACT_ID.as_str(), run.run_id.to_hex())),
            Some((copy::AGENT_RUN_FACT_REPOSITORY, self.repository_name(run))),
            worktree.map(|value| (copy::AGENT_RUN_FACT_WORKTREE, value)),
            flow.map(|value| (copy::AGENT_RUN_FACT_FLOW, value)),
            run.provider
                .as_deref()
                .map(|provider| (copy::COMMON_PROVIDER.as_str(), escape_control(provider))),
            lease.map(|value| (copy::AGENT_RUN_FACT_LEASE.as_str(), value)),
            Some((copy::AGENT_RUN_FACT_ATTEMPT.as_str(), run.attempt.value().to_string())),
            conflict.map(|value| (copy::AGENT_RUN_FACT_CONFLICT.as_str(), value)),
            earlier.map(|value| (copy::AGENT_RUN_FACT_EARLIER.as_str(), value)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn refused_addresses(&self) -> Vec<(String, &'static str, u64)> {
        self.selected_detail()
            .into_iter()
            .flat_map(|detail| &detail.egress_denials)
            .map(|denial| {
                let host = escape_control(&denial.host);
                let host = match denial.port {
                    Some(port) => copy::agent_run_address(&host, port),
                    None => host,
                };
                (host, egress_reason_label(denial.reason).as_str(), denial.count)
            })
            .collect()
    }

    pub fn active_count(&self) -> usize {
        self.runs.iter().filter(|run| stoppable(run.state)).count()
    }

    pub fn active_ids(&self) -> HashSet<AgentRunId> {
        self.runs.iter().filter(|run| stoppable(run.state)).map(|run| run.run_id).collect()
    }
}
