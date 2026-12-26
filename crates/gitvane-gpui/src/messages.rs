use std::collections::{BTreeMap, HashSet};
use std::fmt::Display;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use crate::runtime::keychain_still_waiting;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, ClipboardItem, Context, Entity, FocusHandle, Global,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use providers::feedback::FEEDBACK_PROVIDER;
use shared_errors::{
    AgentRunError, CredentialStoreUnavailableReason, Error, InvalidRequestSite,
    PreviewSourceUnavailableReason, RemoteProtocolRefusal, SSH_HOST_KEY_OPERATION, StderrTail,
};
use shared_types::companion::{CompanionActionRecord, CompanionOutcome};
use tokio::sync::broadcast;

use crate::atoms::{ScrollRegion, press_if, text_action};
use crate::copy;
use crate::element_ids::{
    TOAST_ACTION_ID, TOAST_BESIDE_ACTION_ID, TOAST_HOST_ID, TOAST_SCROLL_ID, toast_action_selector,
};
use crate::jobs::{BackgroundJobs, is_endpoint_unsupported, is_superseded};
use crate::model::{
    SyntaxFailure, WorktreeFailure, companion_action_line, middle_ellipsis, take_syntax_failures,
};
use crate::molecules::{ToastCardProps, ToastKind, toast_card, toast_overflow};
use crate::theme;

const CLIPBOARD_GROUP: &str = "clipboard";
const TOAST_GROUP: &str = "toast";
pub const KEYCHAIN_GROUP: &str = "keychain";
pub const MESSAGES_TARGET: &str = "gitvane::messages";
pub const PR_SWEEP_GROUP: &str = "pull-request-sweep";

pub fn report_syntax_failures(messages: &Entity<MessageCentre>, cx: &mut App) {
    for failure in take_syntax_failures() {
        let (summary, language) = match failure {
            SyntaxFailure::UnresolvedLanguage(language) => {
                (copy::SYNTAX_UNRESOLVED_LANGUAGE, language)
            }
            SyntaxFailure::Oversize(language) => (copy::SYNTAX_OVERSIZE, language),
            SyntaxFailure::UnbuildableTheme => {
                (copy::SYNTAX_THEME_UNBUILDABLE, copy::SYNTAX_THEME_SUBJECT)
            }
        };
        messages.update(cx, |messages, cx| messages.push(summary, Some(language.to_owned()), cx));
    }
}

struct DiagramReports {
    messages: Entity<MessageCentre>,
    reported: HashSet<u64>,
}

impl Global for DiagramReports {}

pub fn install_diagram_reports(messages: Entity<MessageCentre>, cx: &mut App) {
    cx.set_global(DiagramReports { messages, reported: HashSet::new() });
}

pub fn report_diagram_failure(source: &str, notice: String, cx: &mut App) {
    if !cx.has_global::<DiagramReports>() {
        return;
    }
    let reports = cx.global_mut::<DiagramReports>();
    let digest = BuildHasherDefault::<DefaultHasher>::default().hash_one(source);
    if !reports.reported.insert(digest) {
        return;
    }
    let messages = reports.messages.clone();
    cx.defer(move |cx| messages.update(cx, |messages, cx| messages.push(notice, None, cx)));
}

fn pull_request_start_detail(error: &Error) -> Option<String> {
    match error {
        Error::Dispatch { source, .. } => pull_request_start_detail(source),
        Error::PullRequestStart { reason } => Some(copy::pr_start_refusal(*reason)),
        Error::RepositoryProviderNotLinked => Some(copy::PR_START_NOT_LINKED.to_owned()),
        _ => None,
    }
}

pub fn failure_detail(error: &Error) -> String {
    if let Some(detail) = pull_request_start_detail(error) {
        return detail;
    }
    match error {
        Error::FeedbackDeliveryUncertain { detail } | Error::Git { detail, .. } => {
            return detail.clone();
        }
        Error::Provider { provider, detail } if provider == FEEDBACK_PROVIDER => {
            return detail.clone();
        }
        Error::GitExit { exit_code, stderr, .. } => {
            return copy::git_exit_reason(*exit_code, &StderrTail::from_stderr(stderr.as_bytes()));
        }
        Error::PreviewSourceUnavailable {
            path,
            reason: PreviewSourceUnavailableReason::PermissionDenied,
        } => return copy::permission_denied_at(&path.display()),
        _ => {}
    }
    if let Some(detail) = crate::model::provider_failure_detail(
        error,
        crate::model::times::epoch_seconds(SystemTime::now()),
    ) {
        return detail;
    }
    if let Error::CredentialStoreUnavailable { reason } = error {
        copy::credential_note(*reason).to_owned()
    } else if is_endpoint_unsupported(error) {
        copy::REMOTE_REPOSITORY_UNSUPPORTED.to_owned()
    } else if matches!(
        error,
        Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::FlowOwnedRerun }
        }
    ) {
        copy::AGENT_RUNS_RERUN_FLOW_OWNED.to_owned()
    } else if let Error::SwitchMutationRefused { reason, .. } = error {
        copy::switch_refusal_detail(reason)
    } else {
        error.to_string()
    }
}

pub fn failure_note(error: &Error) -> Option<String> {
    Some(match root_cause(error) {
        Error::RemoteClone { reason } => copy::clone_refusal(reason).to_owned(),
        Error::BranchIntegration { reason } => copy::integration_refusal(reason),
        Error::Validation { reason } if copy::SHOWN_REASONS.contains(&reason.as_str()) => {
            reason.clone()
        }
        Error::Validation { .. } => copy::REASON_IN_DETAILS.to_owned(),
        Error::Commit { detail, .. } => copy::output_note(copy::COMMIT_STOPPED, &last_line(detail)),
        Error::Signing { detail } => copy::output_note(copy::SIGNING_STOPPED, &last_line(detail)),
        Error::PushHookRejected { stderr, .. }
        | Error::ReferenceTransactionHookRejected { stderr } => {
            copy::output_note(copy::HOOK_REFUSED, &last_line(stderr))
        }
        Error::RemoteTransport { reason } => copy::transport_note(reason),
        Error::RemoteProtocol { reason: RemoteProtocolRefusal::UnsupportedVersion } => {
            copy::REMOTE_VERSION_DIFFERS.to_owned()
        }
        Error::RemoteProtocol { reason } => copy::remote_failed(&reason.to_string()),
        Error::AutomaticFetchRefused { reason, .. } => sentence(reason),
        Error::StashMutationRefused { reason, .. } => sentence(reason),
        Error::BranchFastForwardRefused { branch_name, detail }
        | Error::BranchMutationRefused { branch_name, detail } => {
            if copy::SHOWN_REASONS.contains(&detail.as_str()) {
                copy::branch_refusal(branch_name, detail)
            } else {
                copy::branch_unchanged(branch_name)
            }
        }
        Error::Conflict { path, detail } => {
            copy::conflict_note(&path.display().to_string(), &last_line(detail))
        }
        Error::PullRequestStart { reason } => copy::pr_start_refusal(*reason),
        Error::SwitchMutationRefused { reason, .. } => copy::switch_refusal_detail(reason),
        other => return operation_note(other).or_else(|| provider_note(other)),
    })
}

fn operation_note(error: &Error) -> Option<String> {
    Some(match error {
        Error::Undo { reason } => worded(copy::undo_words(reason), reason),
        Error::Discard { reason } => worded(copy::discard_words(reason), reason),
        Error::Bisect { reason } => worded(copy::bisect_words(reason), reason),
        Error::MergeRecovery { reason } => worded(copy::merge_recovery_words(reason), reason),
        Error::SettingsEdit { reason, .. } => worded(copy::settings_words(reason), reason),
        Error::Flow { reason } => worded(copy::flow_words(reason), reason),
        Error::Multiplan { reason } => worded(copy::multiplan_words(reason), reason),
        Error::AgentRun { reason } => worded(copy::agent_run_words(reason), reason),
        Error::ConflictAgentRefused { reason } => {
            worded(copy::conflict_agent_words(reason), reason)
        }
        Error::DependencyInsights { reason } => worded(copy::dependency_words(reason), reason),
        Error::BranchHygiene { reason } => worded(copy::branch_hygiene_words(reason), reason),
        Error::RepositoryLeaseFenced { reason } => worded(copy::lease_words(reason), reason),
        Error::ReviewAnchor { reason } => worded(copy::review_anchor_words(reason), reason),
        Error::ReviewCapture { reason } => worded(copy::review_capture_words(reason), reason),
        Error::LocalReviewRefused { reason } => worded(copy::local_review_words(reason), reason),
        Error::SavedPrView { reason } => worded(copy::saved_view_words(reason), reason),
        Error::AccountRegistry { reason } => worded(copy::account_words(reason), reason),
        Error::Explain { reason } => worded(copy::explain_words(reason), reason),
        Error::AiHelp { reason } => sentence(reason),
        Error::CommitSuggestion { reason } => sentence(reason),
        Error::ModelKeyRefused { reason } => sentence(reason),
        Error::AgentHistory { reason } => sentence(reason),
        Error::AgentTooling { reason } => sentence(reason),
        Error::AgentBus { reason } => sentence(reason),
        Error::AgentRunHostUnavailable { reason } => sentence(reason),
        Error::BranchRemoval { reason } => sentence(reason),
        Error::BranchUpstreamRefused { reason, .. } => sentence(reason),
        Error::SubmoduleRemovalRefused { reason, .. } => sentence(reason),
        Error::SubtreeMutationRefused { reason, .. } => sentence(reason),
        Error::SubtreeTrailerMalformed { reason, .. } => sentence(reason),
        Error::SubmoduleUrlUnusable { reason, .. } => sentence(reason),
        Error::RevertFileRefused { reason, .. } => sentence(reason),
        Error::Stack { reason } => sentence(reason),
        Error::Companion { reason } => sentence(reason),
        Error::TeamDocument { reason }
        | Error::TeamDocumentRef { reason, .. }
        | Error::TeamDocumentDevice { reason, .. } => sentence(reason),
        Error::AutomaticReview { reason } => sentence(reason),
        Error::Notification { reason } => sentence(reason),
        Error::RepositoryConfiguration { reason } => sentence(reason),
        Error::ReviewOrderRules { reason, .. } => sentence(reason),
        Error::ReviewRepository { reason } => sentence(reason),
        Error::SuggestionApply { reason } => sentence(reason),
        Error::CheckoutFilterUnavailable { reason, .. } => sentence(reason),
        Error::LfsDownload { reason, .. } => sentence(reason),
        Error::CredentialFile { reason }
        | Error::FeedbackAttachmentInvalid { reason }
        | Error::FeedbackAttachmentLimit { reason }
        | Error::FeedbackLogUnavailable { reason }
        | Error::FeedbackSnapshotFailed { reason }
        | Error::FileInspectionRefused { reason, .. }
        | Error::WorkingFileUnsupported { reason, .. } => sentence(reason),
        Error::ResetRefused { branch_name, .. } => copy::not_done(&copy::reset_of(branch_name)),
        Error::BranchRenameRefused { branch_name, .. } => {
            copy::not_done(&copy::rename_of(branch_name))
        }
        Error::BundleRefused { file, .. } => copy::not_done(&copy::bundle_of(file)),
        Error::PatchRejected { .. } => copy::not_done(copy::PATCH_NOT_APPLIED),
        Error::PatchPathRefused { path, .. } => copy::not_done(&copy::patch_of(path)),
        Error::WorktreeLockRefused { worktree_path, .. } => {
            copy::not_done(&copy::lock_of(worktree_path))
        }
        Error::RevertRefused { commit_oid, .. } => copy::not_done(&copy::revert_of(commit_oid)),
        Error::HistoryEditRefused { commit_oid, .. } => {
            copy::not_done(&copy::history_edit_of(commit_oid))
        }
        Error::HistoryPurgeRefused { .. } => copy::not_done(copy::HISTORY_PURGE),
        Error::MergeCleanupValidation { path, .. }
        | Error::MergeCleanupRecovery { path, .. }
        | Error::MergeCleanupQuarantinedEntry { path, .. }
        | Error::MergeCleanupEntryChanged { path } => {
            copy::cleanup_stopped(&path.display().to_string())
        }
        Error::SettingsFile { path, .. } => {
            copy::settings_file_invalid(&path.display().to_string())
        }
        Error::MicroVmRefused { .. } => copy::SANDBOX_NOT_STARTED.to_owned(),
        Error::MicroVmFailed { .. } => copy::SANDBOX_FAILED.to_owned(),
        Error::MicroVmTeardown { .. } => copy::SANDBOX_LEFT_RUNNING.to_owned(),
        Error::Store { .. } => copy::LOCAL_DATA_FAILED.to_owned(),
        Error::Repo { .. }
        | Error::Staging { .. }
        | Error::Worktree { .. }
        | Error::Diff { .. }
        | Error::Rebase { .. }
        | Error::Agent { .. }
        | Error::WorkingFile { .. } => copy::REASON_IN_DETAILS.to_owned(),
        _ => return None,
    })
}

fn provider_note(error: &Error) -> Option<String> {
    Some(match error {
        Error::Provider { provider, .. } if provider == FEEDBACK_PROVIDER => return None,
        Error::Provider { .. }
        | Error::ProviderResponse { .. }
        | Error::ProviderResponseField { .. }
        | Error::ProviderPermissionDenied { .. }
        | Error::RateLimited { .. } => {
            return crate::model::provider_failure_detail(
                error,
                crate::model::times::epoch_seconds(SystemTime::now()),
            );
        }
        Error::ProviderRefused { .. } => copy::PROVIDER_REFUSED.to_owned(),
        Error::ProviderAccountNotConnected => copy::PROVIDER_ACCOUNT_MISSING.to_owned(),
        Error::OAuthCallbackUnmatched => copy::SIGN_IN_UNMATCHED.to_owned(),
        Error::OAuthSessionStart { .. } => copy::SIGN_IN_NOT_STARTED.to_owned(),
        Error::ProviderPageRepeated
        | Error::ProviderResponseOversized { .. }
        | Error::DiffRangeMalformed => copy::PROVIDER_DATA_UNUSABLE.to_owned(),
        Error::StackCandidateStale => copy::STACK_MOVED.to_owned(),
        Error::ReviewHeadChanged { .. } => copy::REVIEW_MOVED.to_owned(),
        Error::ProviderReconnectRequired { provider } => copy::provider_sign_in_again(provider),
        Error::ProviderNativeStackMissing { provider } => copy::provider_stack_gone(provider),
        Error::GitVaneRelayRejected { status_code, .. } => copy::relay_refused(*status_code),
        Error::PushRejected { .. } => copy::PUSH_REJECTED_BY_REMOTE.to_owned(),
        Error::ReviewPartiallySubmitted { source } => wrapped(copy::REVIEW_PARTLY_SENT, source),
        Error::PullRequestCreatedLinkFailed { source, .. } => {
            wrapped(copy::PLAN_LINK_MISSING, source)
        }
        Error::ReviewDraftCleanupIncomplete { source, .. } => {
            wrapped(copy::DRAFT_LEFT_BEHIND, source)
        }
        Error::AiHelpModel { source, .. } => return failure_note(source),
        Error::PrimaryCleanup { primary, .. } => return failure_note(primary),
        Error::PushNonFastForward { .. }
        | Error::PushOverwriteRefused { .. }
        | Error::RemoteBranchDeleteRefused { .. }
        | Error::RemoteBranchUnavailable { .. }
        | Error::CheckoutRefused { .. }
        | Error::WorktreeBranchCheckedOut { .. }
        | Error::Authentication { .. }
        | Error::Transport { .. }
        | Error::ModelProviderLoginUnavailable
        | Error::ModelProviderLoginFailed
        | Error::GitVaneClockWrong
        | Error::ModelProviderLoginBusy
        | Error::ModelProviderLoginCancelled
        | Error::ModelProviderLoginBrowserUnavailable
        | Error::OpenAiKeysDisabled
        | Error::ModelKeyInvalid
        | Error::ModelKeyMissing
        | Error::ModelKeyRemovalFailed
        | Error::SubscriptionRefreshBusy
        | Error::SubscriptionRefreshInterrupted
        | Error::GitVaneAccountBusy
        | Error::GitVaneAccountAlreadyConnected
        | Error::GitVaneAccountUnconfigured
        | Error::GitVaneAccountNotConnected
        | Error::GitVaneEnrollmentDenied
        | Error::GitVaneEnrollmentExpired
        | Error::GitVaneEndpointKeyInUse
        | Error::PreviewDraftStale
        | Error::PreviewProposalStale
        | Error::JiraQueuePending
        | Error::JiraQueueChanged
        | Error::JiraQueueFull
        | Error::JiraUnavailable
        | Error::JiraSignInRequired
        | Error::JiraIssueLimitInvalid
        | Error::JiraAccountChanged
        | Error::JiraCommentUnconfirmed
        | Error::JiraResultsTooLarge
        | Error::HistorySnapshotExpired
        | Error::HistoryIndexTimeout
        | Error::HistoryPurgePlanChanged
        | Error::RepositoryScopeBusy
        | Error::RemotePeerClosed
        | Error::StoreWriteConflict { .. }
        | Error::StaleHunkSelection
        | Error::RebaseInProgress
        | Error::RebaseRangeEmpty
        | Error::RepositoryNotInSession { .. }
        | Error::RepositoryMetadataChanged { .. }
        | Error::ProviderJobLogUnavailable
        | Error::ReviewAnalysisCancelled
        | Error::AgentRunHostOutdated { .. }
        | Error::AgentRunHostStop { .. }
        | Error::WorktreeOccupiedByAgent { .. }
        | Error::RebaseRangeContainsMerge { .. }
        | Error::PullConflict { .. }
        | Error::MissingCredential { .. }
        | Error::CredentialHelper { .. }
        | Error::AccountRefused { .. }
        | Error::RevisionNotFound { .. }
        | Error::RevisionFileNotFound { .. }
        | Error::RevisionInvalid { .. }
        | Error::RevisionAmbiguous { .. }
        | Error::RevisionNotCommit { .. }
        | Error::RemoteBranchDiverged { .. }
        | Error::HunkIdStale { .. }
        | Error::WorkingFileStale { .. }
        | Error::CloneFolderMissing { .. }
        | Error::TagExists { .. }
        | Error::RefOldValueMismatch { .. }
        | Error::RepositoryNotFound { .. }
        | Error::RepositoryAlreadyExists { .. }
        | Error::RepositoryPathUnavailable { .. }
        | Error::GitDirectoryAccessRefused { .. }
        | Error::NonRegularFileAccessRefused { .. }
        | Error::ExecutableFileAccessRefused { .. }
        | Error::WorkdirFileReplaced { .. }
        | Error::ProviderClockSkew { .. }
        | Error::ProviderAccountInUse { .. }
        | Error::ProviderVersionBelowMinimum { .. }
        | Error::ProviderRepositoryIdentityChanged { .. }
        | Error::ProviderAccountMismatch { .. }
        | Error::YouTrackRateLimited { .. }
        | Error::TrackerWriteUnsupported { .. }
        | Error::TrackerCommentTooLarge { .. }
        | Error::SnapshotPinned { .. }
        | Error::SnapshotOpen { .. } => sentence(error),
        Error::Terminal { reason } => sentence(reason),
        Error::RelayWatch { reason } => sentence(reason),
        Error::RelaySpace { reason } => sentence(reason),
        Error::PasswordManager { reason } => sentence(reason),
        Error::HistoryIndexRetry { reason } => sentence(reason),
        _ => return None,
    })
}

fn wrapped(sentence: &str, source: &Error) -> String {
    match failure_note(source) {
        Some(note) => format!("{sentence} {note}"),
        None => sentence.to_owned(),
    }
}

fn worded(own: Option<&str>, reason: &dyn Display) -> String {
    match own {
        Some(words) => words.to_owned(),
        None => sentence(reason),
    }
}

fn sentence(reason: &(impl Display + ?Sized)) -> String {
    let text = plain_line(&reason.to_string(), theme::MESSAGE_NOTE_CHARS);
    let end = if text.ends_with(['.', '?']) { "" } else { "." };
    let mut rest = text.chars();
    match rest.next() {
        Some(first) => format!("{}{}{end}", first.to_uppercase(), rest.as_str()),
        None => text,
    }
}

fn plain_line(line: &str, max_chars: usize) -> String {
    let words: Vec<_> = line.split_whitespace().map(without_folders).collect();
    middle_ellipsis(&words.join(" "), max_chars)
}

fn last_line(output: &str) -> String {
    let meaningful = output.lines().rev().find(|line| line.chars().any(char::is_alphanumeric));
    match meaningful {
        Some(line) => plain_line(line, theme::MESSAGE_NOTE_LINE_CHARS),
        None => String::new(),
    }
}

fn without_folders(word: &str) -> String {
    let path = word.trim_start_matches(['\'', '"', '(']);
    let opening = &word[..word.len() - path.len()];
    if path.starts_with('/') {
        format!("{opening}{}", copy::name_of(path))
    } else {
        word.to_owned()
    }
}

fn root_cause(error: &Error) -> &Error {
    match error {
        Error::Dispatch { source, .. } => root_cause(source),
        other => other,
    }
}

fn next_step_reason(error: &Error) -> Option<&'static str> {
    match error {
        Error::Git { operation, .. } if *operation == SSH_HOST_KEY_OPERATION => {
            Some(copy::REASON_HOST_KEY)
        }
        Error::Transport { .. } => Some(copy::REASON_UNREACHABLE),
        Error::Authentication { .. } => Some(copy::REASON_SIGN_IN),
        Error::SshKeyRejected { .. } => Some(copy::REASON_SSH_KEY),
        _ => None,
    }
}

pub struct CommandFailure {
    pub summary: String,
    pub note: Option<String>,
    pub detail: String,
    pub next_step: bool,
}

pub fn command_failure(summary: &str, remote: Option<&str>, error: &Error) -> CommandFailure {
    let cause = root_cause(error);
    let reason = failure_detail(cause);
    let reason = match remote {
        Some(remote) => copy::remote_failure_detail(remote, &reason),
        None => reason,
    };
    let short = next_step_reason(cause);
    let next_step = short.is_some();
    let summary = match short {
        Some(short) => copy::failed_because(summary, short),
        None => summary.to_owned(),
    };
    CommandFailure { summary, note: failure_note(cause), detail: reason, next_step }
}

pub fn deliver_from_task(
    messages: &Entity<MessageCentre>,
    summary: impl Into<SharedString>,
    detail: Option<String>,
    cx: &mut AsyncApp,
) {
    messages.update(cx, |messages, cx| messages.push(summary, detail, cx));
}

pub fn follow_companion_actions(
    messages: Entity<MessageCentre>,
    mut actions: broadcast::Receiver<CompanionActionRecord>,
    cx: &App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            match actions.recv().await {
                Ok(action) => {
                    let severity = match action.outcome {
                        CompanionOutcome::Failed { .. } => MessageSeverity::Warning,
                        CompanionOutcome::Started
                        | CompanionOutcome::Done
                        | CompanionOutcome::Noted { .. }
                        | CompanionOutcome::RunStarted { .. }
                        | CompanionOutcome::FlowStarted { .. } => MessageSeverity::Info,
                    };
                    let title = copy::companion_action_title(action.capability, action.approve);
                    let detail = Some(companion_action_line(&action));
                    messages.update(cx, |messages, cx| {
                        messages.push_severity(severity, title, detail, None, cx)
                    });
                }
                Err(broadcast::error::RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "companion actions were not shown");
                }
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    })
    .detach();
}

pub fn toast_dropped_pin(
    dropped: Option<String>,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) {
    if let Some(path) = dropped {
        deliver_from_task(messages, copy::PIN_DROPPED, Some(path), cx);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    SyncFailed,
    TargetListingFailed,
    ProfileWriterRefreshFailed,
    ProfileWriterTransition,
    EngineMetricsRefreshFailed,
    CopyUnavailable,
    ToastUnavailable,
    WindowBoundsSaveFailed,
    SettingsInvalid,
    SettingsFailed,
    ExternalOpenFailed,
    RepositoryTagsFailed,
    RepositoryWorktreesFailed,
    RepositorySubmodulesFailed,
    RepositorySubtreesFailed,
    RemoteWorkerProfilesFailed,
    RemoteWorkerAcknowledgeFailed,
    RemoteWorkerBundleFailed,
    RemoteWatchStopped,
    RemoteConnectionLost,
    CouplingWarning,
    MessageInsightsNotice,
    AmendNotice,
    IdentityNotice,
    DependencyComparePartial,
    DependencyReadNotice,
    WorktreeStatusFailed,
    WorkingStatsFailed,
    RemoteRecentMalformed,
    SavedFilterRejected,
    PullRequestPollFailed,
    PullRequestLoadFailed,
    PullRequestHiddenCountFailed,
    PullRequestNotice,
    ImageLoadFailed,
    PreviewUnavailable,
    FlowLibraryFailed,
    FlowEditRejected,
    CompareRevisionTooLong,
    AgentRunFailed,
    RepositoryUnavailable,
    ProgrammeSummariesFailed,
    ProgrammeCut,
    PresenceFailed,
    TeamDocumentSyncFailed,
    AvatarFetchFailed,
    OwnershipUnavailable,
    StackRemoteNotice,
    LfsDownloadFailed,
    TerminalInputRejected,
    KeychainUnavailable,
}

impl MessageKind {
    pub fn source(self) -> &'static str {
        if matches!(
            self,
            Self::ProfileWriterRefreshFailed
                | Self::ProfileWriterTransition
                | Self::EngineMetricsRefreshFailed
                | Self::CopyUnavailable
                | Self::ToastUnavailable
                | Self::WindowBoundsSaveFailed
                | Self::SettingsInvalid
                | Self::ExternalOpenFailed
                | Self::SettingsFailed
        ) {
            copy::MESSAGE_SOURCE_APPLICATION
        } else {
            copy::MESSAGE_SOURCE_OPERATION
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageKey {
    pub group: String,
    pub kind: MessageKind,
    pub code: Option<String>,
}

impl MessageKey {
    pub fn bare(group: impl Into<String>, kind: MessageKind) -> Self {
        Self { group: group.into(), kind, code: None }
    }
}

pub(crate) fn needs_escape(character: char) -> bool {
    character.is_control() || shared_types::text_safety::is_invisible_format(character)
}

pub(crate) fn escape_control(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if needs_escape(character) {
            escaped.extend(character.escape_debug());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

fn join_lines(lines: &[String]) -> String {
    let escaped: Vec<String> = lines.iter().map(|line| escape_control(line)).collect();
    escaped.join(copy::WORKTREE_PATH_LIST_SEPARATOR)
}

fn lines_detail(lines: &[String]) -> Option<String> {
    (!lines.is_empty()).then(|| join_lines(lines))
}

fn acknowledgeable(kind: MessageKind) -> bool {
    matches!(
        kind,
        MessageKind::WorktreeStatusFailed
            | MessageKind::WorkingStatsFailed
            | MessageKind::RemoteRecentMalformed
            | MessageKind::SavedFilterRejected
    )
}

fn is_worktree_status(key: &MessageKey, path: &str) -> bool {
    key.group == path && key.kind == MessageKind::WorktreeStatusFailed
}

crate::model::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MessageSeverity {
        Error => ("error", ToastKind::Error),
        Warning => ("warning", ToastKind::Warning),
        Info => ("info", ToastKind::Success),
    }
    slug: &'static str = 0;
    toast_kind: ToastKind = 1;
}

impl MessageSeverity {
    pub const ALL: [Self; 3] = [Self::Error, Self::Warning, Self::Info];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: u64,
    pub severity: MessageSeverity,
    pub at: SystemTime,
    pub summary: SharedString,
    pub detail: Option<SharedString>,
    pub key: Option<MessageKey>,
    pub action: Option<ToastAction>,
    pub source: &'static str,
    pub repository: Option<SharedString>,
}

impl Message {
    pub fn source_line(&self) -> SharedString {
        match &self.repository {
            Some(label) => copy::repository_source(self.source, label).into(),
            None => SharedString::new_static(self.source),
        }
    }
}

struct MessageOrigin {
    key: Option<MessageKey>,
    source: &'static str,
    repository: Option<SharedString>,
    detail_in_body: bool,
    note: Option<SharedString>,
}

impl MessageOrigin {
    fn operation() -> Self {
        Self {
            key: None,
            source: copy::MESSAGE_SOURCE_OPERATION,
            repository: None,
            detail_in_body: false,
            note: None,
        }
    }

    fn keyed(key: MessageKey, repository: Option<SharedString>) -> Self {
        Self {
            source: key.kind.source(),
            key: Some(key),
            repository,
            detail_in_body: false,
            note: None,
        }
    }
}

type ToastHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type DismissHandler = Rc<dyn Fn(&mut App)>;

#[derive(Clone)]
pub struct ToastAction {
    label: &'static str,
    handler: ToastHandler,
    dismissed: Option<DismissHandler>,
    job: Option<(Entity<BackgroundJobs>, &'static str)>,
    beside: Option<Box<ToastAction>>,
}

impl ToastAction {
    pub fn new(label: &'static str, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { label, handler: Rc::new(handler), dismissed: None, job: None, beside: None }
    }

    pub fn beside(self, other: Self) -> Self {
        Self { beside: Some(Box::new(other)), ..self }
    }

    pub fn each(&self) -> impl Iterator<Item = &Self> {
        std::iter::successors(Some(self), |action| action.beside.as_deref())
    }

    pub fn when_dismissed(self, handler: impl Fn(&mut App) + 'static) -> Self {
        Self { dismissed: Some(Rc::new(handler)), ..self }
    }

    pub fn tracked(self, jobs: Entity<BackgroundJobs>, job: &'static str) -> Self {
        Self { job: Some((jobs, job)), ..self }
    }

    pub fn busy(&self, cx: &App) -> bool {
        self.job.as_ref().is_some_and(|(jobs, job)| jobs.read(cx).holds_any(&[job]))
    }

    pub fn label(&self) -> &'static str {
        self.label
    }

    pub fn shown_label(&self, cx: &App) -> &'static str {
        if self.busy(cx) { copy::ACTION_RUNNING } else { self.label }
    }

    pub fn run(&self, window: &mut Window, cx: &mut App) {
        if !self.busy(cx) {
            (self.handler)(window, cx);
        }
    }
}

impl std::fmt::Debug for ToastAction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ToastAction").field("label", &self.label).finish()
    }
}

impl PartialEq for ToastAction {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label
            && std::ptr::addr_eq(Rc::as_ptr(&self.handler), Rc::as_ptr(&other.handler))
    }
}

impl Eq for ToastAction {}

fn toast_lifetime(kind: ToastKind) -> Duration {
    match kind {
        ToastKind::Error => theme::TOAST_ERROR_DURATION,
        ToastKind::Warning => theme::TOAST_NOTICE_DURATION,
        ToastKind::Success => theme::TOAST_SUCCESS_DURATION,
    }
}

#[derive(Clone)]
struct Toast {
    id: u64,
    entries: Vec<u64>,
    summary: SharedString,
    details: Option<SharedString>,
    note: Option<SharedString>,
    kind: ToastKind,
    action: Option<ToastAction>,
    settling: Option<Rc<Subscription>>,
    remaining: Duration,
    started_at: Option<Instant>,
    generation: u64,
    hovered: bool,
    focused: bool,
    details_open: bool,
    detail_in_body: bool,
    focus: FocusHandle,
}

impl Toast {
    fn new(id: u64, kind: ToastKind, summary: SharedString, cx: &mut App) -> Self {
        Self {
            id,
            entries: Vec::new(),
            summary,
            details: None,
            note: None,
            kind,
            action: None,
            settling: None,
            remaining: toast_lifetime(kind),
            started_at: None,
            generation: 0,
            hovered: false,
            focused: false,
            details_open: false,
            detail_in_body: false,
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    fn repeats(&self, other: &Self) -> bool {
        self.summary == other.summary
            && self.kind == other.kind
            && self.action.is_none()
            && other.action.is_none()
    }
}

pub struct MessageCentre {
    entries: Vec<Message>,
    toasts: Vec<Toast>,
    next_id: u64,
    open_requested: bool,
    acknowledged: Vec<MessageKey>,
    ask_again: Option<ToastAction>,
    set_aside: Option<ToastAction>,
}

impl MessageCentre {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            toasts: Vec::new(),
            next_id: 0,
            open_requested: false,
            ask_again: None,
            set_aside: None,
            acknowledged: Vec::new(),
        }
    }

    pub fn take_open_request(&mut self) -> bool {
        std::mem::take(&mut self.open_requested)
    }

    pub fn entries(&self) -> &[Message] {
        &self.entries
    }

    pub fn watermark(&self) -> u64 {
        self.next_id
    }

    fn show(&mut self, mut toast: Toast, cx: &mut Context<Self>) {
        if let Some(position) = self.toasts.iter().position(|shown| shown.repeats(&toast)) {
            let repeated = self.toasts.remove(position);
            toast.entries.extend(repeated.entries);
        }
        self.arm(&mut toast, cx);
        self.toasts.push(toast);
        let overflow = self.toasts.len().saturating_sub(theme::TOAST_QUEUE_LIMIT);
        self.toasts.drain(..overflow);
    }

    fn arm(&self, toast: &mut Toast, cx: &mut Context<Self>) {
        toast.generation += 1;
        toast.started_at = Some(cx.background_executor().now());
        let (id, generation, remaining) = (toast.id, toast.generation, toast.remaining);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(remaining).await;
            if let Some(centre) = this.upgrade() {
                centre.update(cx, |centre, cx| centre.expire(id, generation, cx));
            }
        })
        .detach();
    }

    fn expire(&mut self, id: u64, generation: u64, cx: &mut Context<Self>) {
        if self.toasts.iter().any(|toast| toast.id == id && toast.generation == generation) {
            self.dismiss_toast(id, cx);
        }
    }

    fn report_missing_toast(&mut self, cx: &mut Context<Self>) {
        let key = MessageKey::bare(TOAST_GROUP, MessageKind::ToastUnavailable);
        self.push_keyed(key, copy::TOAST_UNAVAILABLE, None, cx);
    }

    fn reconcile_hold(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(position) = self.toasts.iter().position(|toast| toast.id == id) else {
            return self.report_missing_toast(cx);
        };
        let mut toast = self.toasts.remove(position);
        let now = cx.background_executor().now();
        match (toast.hovered || toast.focused, toast.started_at) {
            (true, Some(started)) => {
                toast.remaining =
                    toast.remaining.saturating_sub(now.saturating_duration_since(started));
                toast.started_at = None;
                toast.generation += 1;
            }
            (false, None) => self.arm(&mut toast, cx),
            _ => {}
        }
        self.toasts.insert(position, toast);
    }

    fn set_hovered(&mut self, id: u64, hovered: bool, window: &Window, cx: &mut Context<Self>) {
        self.sync_focus(window, cx);
        let Some(toast) = self.toasts.iter_mut().find(|toast| toast.id == id) else {
            return self.report_missing_toast(cx);
        };
        toast.hovered = hovered;
        self.reconcile_hold(id, cx);
    }

    fn sync_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        let changed = self
            .toasts
            .iter_mut()
            .filter_map(|toast| {
                let focused = toast.focus.contains_focused(window, cx);
                (focused != toast.focused).then(|| {
                    toast.focused = focused;
                    toast.id
                })
            })
            .collect::<Vec<_>>();
        for id in changed {
            self.reconcile_hold(id, cx);
        }
    }

    fn toggle_details(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(toast) = self.toasts.iter_mut().find(|toast| toast.id == id) else {
            return self.report_missing_toast(cx);
        };
        toast.details_open = !toast.details_open;
        cx.notify();
    }

    pub fn request_open(&mut self, cx: &mut Context<Self>) {
        self.open_requested = true;
        cx.notify();
    }

    fn next_toast_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id - 1
    }

    pub fn push(
        &mut self,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.push_severity(MessageSeverity::Error, summary, detail, None, cx);
    }

    pub fn push_error(
        &mut self,
        summary: impl Into<SharedString>,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        self.push_error_with_action(summary, error, None, cx);
    }

    pub fn push_error_with_action(
        &mut self,
        summary: impl Into<SharedString>,
        error: &Error,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        if let Error::CredentialStoreUnavailable { reason } = error
            && reason.is_unanswered()
        {
            self.push_keychain(*reason, cx);
        } else if !is_superseded(error) {
            let detail = failure_detail(error);
            match failure_note(error) {
                Some(note) => self.push_noted(summary, &note, &detail, action, cx),
                None => {
                    self.push_severity(MessageSeverity::Error, summary, Some(detail), action, cx)
                }
            }
        }
    }

    pub fn push_explained_error(
        &mut self,
        summary: impl Into<SharedString>,
        error: &Error,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        if !is_superseded(error) {
            let detail = failure_detail(root_cause(error));
            let note = match failure_note(error) {
                Some(note) => note,
                None => copy::output_note(copy::OPERATION_STOPPED, &last_line(&detail)),
            };
            self.push_noted(summary, &note, &detail, action, cx);
        }
    }

    pub fn push_noted(
        &mut self,
        summary: impl Into<SharedString>,
        note: &str,
        detail: &str,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let note = Some(SharedString::from(escape_control(note)));
        let origin = MessageOrigin { note, ..MessageOrigin::operation() };
        let lines: Vec<String> = detail.lines().map(escape_control).collect();
        let detail = Some(lines.join("\n"));
        self.publish(origin, MessageSeverity::Error, summary.into(), detail, action, cx);
    }

    pub fn offer_keychain_actions(&mut self, ask_again: ToastAction, set_aside: ToastAction) {
        self.set_aside = Some(set_aside.beside(ask_again.clone()));
        self.ask_again = Some(ask_again);
    }

    pub fn push_keychain(
        &mut self,
        reason: CredentialStoreUnavailableReason,
        cx: &mut Context<Self>,
    ) {
        if reason == CredentialStoreUnavailableReason::Slow
            && matches!(keychain_still_waiting(), Ok(false))
        {
            return;
        }
        let note = copy::credential_note(reason);
        self.dismiss_group_except(KEYCHAIN_GROUP, &[note], cx);
        let key = MessageKey {
            group: KEYCHAIN_GROUP.to_owned(),
            kind: MessageKind::KeychainUnavailable,
            code: Some(note.to_owned()),
        };
        let (severity, action) = if reason.is_waiting() {
            (MessageSeverity::Warning, None)
        } else if reason == CredentialStoreUnavailableReason::Unopenable {
            (MessageSeverity::Error, self.set_aside.clone())
        } else {
            (MessageSeverity::Error, self.ask_again.clone())
        };
        let origin = MessageOrigin::keyed(key, None);
        let detail = Some(note.to_owned());
        self.publish(origin, severity, copy::KEYCHAIN_SUMMARY.into(), detail, action, cx);
    }

    pub fn push_batch_errors(
        &mut self,
        summary: &str,
        failures: &[(&str, &Error)],
        cx: &mut Context<Self>,
    ) {
        let reported: Vec<_> = failures.iter().filter(|(_, error)| !is_superseded(error)).collect();
        match reported.as_slice() {
            [] => {}
            [(name, error)] => self.push_severity(
                MessageSeverity::Error,
                copy::batch_item_failed(summary, name),
                Some(failure_detail(error)),
                None,
                cx,
            ),
            _ => {
                let lines: Vec<String> = reported
                    .iter()
                    .map(|(name, error)| format!("{name}: {}", failure_detail(error)))
                    .collect();
                self.push_lines(
                    MessageSeverity::Error,
                    copy::batch_failed(summary, reported.len()),
                    &lines,
                    cx,
                );
            }
        }
    }

    pub fn push_sync_outcome(
        &mut self,
        notice: Option<&'static str>,
        skipped: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(line) = notice {
            self.push_warning(line, cx);
        }
        if skipped > 0 {
            self.push_warning(copy::pr_sync_skipped(skipped), cx);
        }
    }

    pub fn push_warning(&mut self, summary: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.push_severity(MessageSeverity::Warning, summary, None, None, cx);
    }

    pub fn push_severity(
        &mut self,
        severity: MessageSeverity,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let detail = detail.map(|text| escape_control(&text));
        self.publish(MessageOrigin::operation(), severity, summary.into(), detail, action, cx);
    }

    pub fn push_next_step(
        &mut self,
        summary: impl Into<SharedString>,
        step: String,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let origin = MessageOrigin { detail_in_body: true, ..MessageOrigin::operation() };
        let step = Some(escape_control(&step));
        self.publish(origin, MessageSeverity::Error, summary.into(), step, action, cx);
    }

    pub fn push_lines(
        &mut self,
        severity: MessageSeverity,
        summary: impl Into<SharedString>,
        lines: &[String],
        cx: &mut Context<Self>,
    ) {
        let detail = lines_detail(lines);
        self.publish(MessageOrigin::operation(), severity, summary.into(), detail, None, cx);
    }

    fn publish(
        &mut self,
        origin: MessageOrigin,
        severity: MessageSeverity,
        summary: SharedString,
        detail: Option<String>,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = &origin.key
            && (self.acknowledged.contains(key)
                || self.entries.iter().any(|message| message.key.as_ref() == Some(key)))
        {
            return;
        }
        let note = origin.note.clone();
        let listed = match (&note, &detail) {
            (Some(note), Some(detail)) if note.as_ref() != detail => {
                Some(format!("{note}\n{detail}"))
            }
            _ => detail.clone(),
        };
        let details = detail
            .filter(|detail| note.as_deref() != Some(detail.as_str()))
            .map(SharedString::from);
        let detail_in_body = origin.detail_in_body;
        let id = self.insert(severity, summary.clone(), listed, origin, action.clone());
        let toast = Toast {
            entries: vec![id],
            details,
            note,
            detail_in_body,
            action,
            ..Toast::new(id, severity.toast_kind(), summary, cx)
        };
        self.show(toast, cx);
        cx.notify();
    }

    pub fn confirm_with_action(
        &mut self,
        summary: impl Into<SharedString>,
        action: ToastAction,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_toast_id();
        let toast = Toast {
            action: Some(action),
            ..Toast::new(id, ToastKind::Success, summary.into(), cx)
        };
        self.show(toast, cx);
        cx.notify();
    }

    pub fn report_failures(
        &mut self,
        group: &str,
        kind: MessageKind,
        summary: &'static str,
        failures: &[gitvane_core::team_document_endpoint::TeamDocumentFailure],
        cx: &mut Context<Self>,
    ) {
        let codes: Vec<_> = failures
            .iter()
            .map(|failure| match failure.peer {
                Some(peer) => format!("{}:{}", failure.error.code(), peer.to_hex()),
                None => failure.error.code().to_owned(),
            })
            .collect();
        self.dismiss_group_except(group, &codes.iter().map(String::as_str).collect::<Vec<_>>(), cx);
        for (failure, code) in failures.iter().zip(codes) {
            let key = MessageKey { group: group.to_owned(), kind, code: Some(code) };
            self.push_keyed(key, summary, Some(failure_detail(&failure.error)), cx);
        }
    }

    pub fn push_keyed(
        &mut self,
        key: MessageKey,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.push_keyed_severity(key, MessageSeverity::Error, summary, detail, cx);
    }

    pub fn push_keyed_with_action(
        &mut self,
        key: MessageKey,
        summary: impl Into<SharedString>,
        detail: String,
        action: ToastAction,
        cx: &mut Context<Self>,
    ) {
        let detail = Some(escape_control(&detail));
        let origin = MessageOrigin::keyed(key, None);
        self.publish(origin, MessageSeverity::Error, summary.into(), detail, Some(action), cx);
    }

    pub fn push_keyed_severity(
        &mut self,
        key: MessageKey,
        severity: MessageSeverity,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.push_keyed_in(key, severity, None, summary, detail, cx);
    }

    pub fn push_keyed_in(
        &mut self,
        key: MessageKey,
        severity: MessageSeverity,
        repository: Option<SharedString>,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let detail = detail.map(|text| escape_control(&text));
        let origin = MessageOrigin::keyed(key, repository);
        self.publish(origin, severity, summary.into(), detail, None, cx);
    }

    pub fn push_keyed_lines_in(
        &mut self,
        key: MessageKey,
        severity: MessageSeverity,
        repository: Option<SharedString>,
        summary: impl Into<SharedString>,
        lines: &[String],
        cx: &mut Context<Self>,
    ) {
        let origin = MessageOrigin::keyed(key, repository);
        self.publish(origin, severity, summary.into(), lines_detail(lines), None, cx);
    }

    pub fn dismiss_group_except(&mut self, group: &str, codes: &[&str], cx: &mut Context<Self>) {
        self.dismiss_matching(
            |key| {
                key.group == group && !key.code.as_deref().is_some_and(|code| codes.contains(&code))
            },
            cx,
        );
    }

    pub fn report_saved_rejections(
        &mut self,
        notices: &[(String, String, String)],
        cx: &mut Context<Self>,
    ) {
        let codes: Vec<&str> = notices.iter().map(|(code, _, _)| code.as_str()).collect();
        self.dismiss_group_except(copy::SAVED_REJECTION_GROUP, &codes, cx);
        for (code, summary, detail) in notices {
            let key = MessageKey {
                code: Some(code.clone()),
                ..MessageKey::bare(copy::SAVED_REJECTION_GROUP, MessageKind::SavedFilterRejected)
            };
            self.push_keyed_severity(
                key,
                MessageSeverity::Warning,
                summary.clone(),
                Some(detail.clone()),
                cx,
            );
        }
    }

    pub fn dismiss_group(&mut self, group: &str, cx: &mut Context<Self>) {
        self.dismiss_matching(|key| key.group == group, cx);
    }

    pub fn report_listing(
        &mut self,
        group: &str,
        kind: MessageKind,
        repository: Option<SharedString>,
        summary: &'static str,
        failure: Option<&Error>,
        cx: &mut Context<Self>,
    ) {
        match failure {
            Some(error) => {
                let key = MessageKey::bare(group, kind);
                self.push_keyed_in(
                    key,
                    MessageSeverity::Error,
                    repository,
                    summary,
                    Some(error.to_string()),
                    cx,
                );
            }
            None => self.dismiss_group(group, cx),
        }
    }

    pub fn report_worktree_status(
        &mut self,
        repository: SharedString,
        path: &str,
        failure: &WorktreeFailure,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = failure.reportable_detail() else {
            self.dismiss_worktree_status(path, cx);
            return;
        };
        let key = MessageKey {
            group: path.to_owned(),
            kind: MessageKind::WorktreeStatusFailed,
            code: Some(detail.clone()),
        };
        self.acknowledged.retain(|other| other == &key || !is_worktree_status(other, path));
        if !self.acknowledged.contains(&key)
            && self.revise(
                |other| is_worktree_status(other, path),
                key.clone(),
                escape_control(&detail),
                cx,
            )
        {
            return;
        }
        self.push_keyed_in(
            key,
            MessageSeverity::Error,
            Some(repository),
            SharedString::from(copy::WORKTREE_STATUS_FAILED),
            Some(detail),
            cx,
        );
    }

    fn revise(
        &mut self,
        matches: impl Fn(&MessageKey) -> bool,
        key: MessageKey,
        detail: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(message) =
            self.entries.iter_mut().find(|message| message.key.as_ref().is_some_and(&matches))
        else {
            return false;
        };
        if message.key.as_ref() != Some(&key) || message.detail.as_deref() != Some(detail.as_str())
        {
            let detail = SharedString::from(detail);
            message.key = Some(key);
            message.detail = Some(detail.clone());
            message.at = SystemTime::now();
            let id = message.id;
            for toast in self.toasts.iter_mut().filter(|toast| toast.entries.contains(&id)) {
                toast.details = Some(detail.clone());
            }
            cx.notify();
        }
        true
    }

    pub fn report_ownership_unavailable(
        &mut self,
        path: &Path,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        let key = MessageKey {
            group: path.display().to_string(),
            kind: MessageKind::OwnershipUnavailable,
            code: Some(reason.clone()),
        };
        self.push_keyed(key, copy::OWNERSHIP_UNAVAILABLE, Some(reason), cx);
    }

    pub fn report_worktrees_unavailable(
        &mut self,
        scope: &str,
        repository: SharedString,
        groups: &BTreeMap<&str, Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        let prefix = format!("{scope}{}", copy::DOT_SEPARATOR);
        self.dismiss_matching(
            |key| {
                key.kind == MessageKind::WorktreeStatusFailed
                    && key
                        .group
                        .strip_prefix(&prefix)
                        .is_some_and(|line| !groups.contains_key(line))
            },
            cx,
        );
        for (line, paths) in groups {
            let key =
                MessageKey::bare(format!("{prefix}{line}"), MessageKind::WorktreeStatusFailed);
            let detail = join_lines(paths);
            if self.acknowledged.contains(&key) {
                continue;
            }
            if !self.revise(|other| other == &key, key.clone(), detail.clone(), cx) {
                self.publish(
                    MessageOrigin::keyed(key, Some(repository.clone())),
                    MessageSeverity::Error,
                    SharedString::from((*line).to_owned()),
                    Some(detail),
                    None,
                    cx,
                );
            }
        }
    }

    pub fn dismiss_worktree_status(&mut self, path: &str, cx: &mut Context<Self>) {
        self.dismiss_matching(|key| is_worktree_status(key, path), cx);
    }

    pub fn dismiss_key(&mut self, key: &MessageKey, cx: &mut Context<Self>) {
        self.dismiss_matching(|candidate| candidate == key, cx);
    }

    fn dismiss_matching(&mut self, matches: impl Fn(&MessageKey) -> bool, cx: &mut Context<Self>) {
        self.acknowledged.retain(|key| !matches(key));
        let dismissed = self
            .entries
            .iter()
            .filter(|message| message.key.as_ref().is_some_and(&matches))
            .map(|message| message.id)
            .collect::<Vec<_>>();
        if dismissed.is_empty() {
            return;
        }
        self.entries.retain(|message| !dismissed.contains(&message.id));
        self.forget_toast_entries(&dismissed);
        cx.notify();
    }

    fn acknowledge_worktree_failures(&mut self, ids: Option<&[u64]>) {
        let keys = self
            .entries
            .iter()
            .filter(|message| ids.is_none_or(|ids| ids.contains(&message.id)))
            .filter_map(|message| message.key.clone())
            .filter(|key| acknowledgeable(key.kind));
        self.acknowledged.extend(keys);
    }

    fn answer_dismissed(&self, ids: Option<&[u64]>, cx: &mut Context<Self>) {
        let dismissed = self
            .entries
            .iter()
            .filter(|message| ids.is_none_or(|ids| ids.contains(&message.id)))
            .filter_map(|message| message.action.as_ref()?.dismissed.clone());
        for handler in dismissed {
            cx.defer(move |cx| handler(cx));
        }
    }

    fn forget_toast_entries(&mut self, ids: &[u64]) {
        self.toasts.retain_mut(|toast| {
            let tracked = !toast.entries.is_empty();
            toast.entries.retain(|id| !ids.contains(id));
            !tracked || !toast.entries.is_empty()
        });
    }

    fn insert(
        &mut self,
        severity: MessageSeverity,
        summary: SharedString,
        detail: Option<String>,
        origin: MessageOrigin,
        action: Option<ToastAction>,
    ) -> u64 {
        macro_rules! log_message {
            ($level:expr) => {
                tracing::event!(
                    target: MESSAGES_TARGET,
                    $level,
                    severity = severity.slug(),
                    summary = %summary,
                    repository = origin.repository.as_deref(),
                    detail = detail.as_deref()
                )
            };
        }
        match severity {
            MessageSeverity::Error => log_message!(tracing::Level::ERROR),
            MessageSeverity::Warning => log_message!(tracing::Level::WARN),
            MessageSeverity::Info => log_message!(tracing::Level::INFO),
        }
        let id = self.next_toast_id();
        self.entries.push(Message {
            id,
            severity,
            at: SystemTime::now(),
            summary,
            detail: detail.map(SharedString::from),
            key: origin.key,
            action,
            source: origin.source,
            repository: origin.repository,
        });
        self.evict_notices();
        id
    }

    fn evict_notices(&mut self) {
        let is_notice =
            |message: &Message| message.severity != MessageSeverity::Error && message.key.is_none();
        let excess = self.entries.iter().filter(|message| is_notice(message)).count();
        let mut remaining = excess.saturating_sub(theme::MESSAGE_LIMIT);
        self.entries.retain(|message| {
            let evict = remaining > 0 && is_notice(message);
            if evict {
                remaining -= 1;
            }
            !evict
        });
    }

    pub fn dismiss_entries(&mut self, ids: &[u64], cx: &mut Context<Self>) {
        self.acknowledge_worktree_failures(Some(ids));
        self.answer_dismissed(Some(ids), cx);
        self.entries.retain(|message| !ids.contains(&message.id));
        self.forget_toast_entries(ids);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.acknowledge_worktree_failures(None);
        self.answer_dismissed(None, cx);
        self.entries.clear();
        self.toasts.clear();
        cx.notify();
    }

    pub fn copy_detail(&mut self, id: u64, cx: &mut Context<Self>) {
        let key = MessageKey::bare(CLIPBOARD_GROUP, MessageKind::CopyUnavailable);
        let text =
            self.entries.iter().find(|message| message.id == id).map(|message| {
                match &message.detail {
                    Some(detail) => detail.clone(),
                    None => message.summary.clone(),
                }
            });
        match text {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                self.dismiss_group(CLIPBOARD_GROUP, cx);
            }
            None => self.push_keyed(key, copy::COPY_UNAVAILABLE, None, cx),
        }
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|toast| toast.id != id);
        cx.notify();
    }

    fn run_toast_action(
        &mut self,
        id: u64,
        action: &ToastAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action.busy(cx) {
            return;
        }
        let Some((jobs, job)) = action.job.clone() else {
            action.run(window, cx);
            return self.dismiss_toast(id, cx);
        };
        let before = jobs.read(cx).started_count();
        action.run(window, cx);
        let settling = cx.observe(&jobs, move |this, jobs, cx| {
            let jobs = jobs.read(cx);
            if jobs.started_count() > before && !jobs.holds_any(&[job]) {
                this.dismiss_toast(id, cx);
            } else {
                cx.notify();
            }
        });
        if let Some(toast) = self.toasts.iter_mut().find(|toast| toast.id == id) {
            toast.settling = Some(Rc::new(settling));
        }
    }

    fn toast_element(
        toast: Toast,
        details_max_height_px: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = toast.id;
        let actions = toast
            .action
            .iter()
            .flat_map(ToastAction::each)
            .cloned()
            .zip([TOAST_ACTION_ID, TOAST_BESIDE_ACTION_ID])
            .map(|(action, element)| {
                let (label, busy) = (action.shown_label(cx), action.busy(cx));
                text_action(
                    (element, id as usize),
                    label,
                    press_if(
                        !busy,
                        cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.run_toast_action(id, &action, window, cx);
                        }),
                    ),
                )
                .when(element == TOAST_ACTION_ID, |button| {
                    button.debug_selector(move || toast_action_selector(id))
                })
            })
            .collect();
        let props = ToastCardProps {
            id,
            kind: toast.kind,
            summary: toast.summary,
            details: toast.details,
            note: toast.note,
            details_open: toast.details_open,
            detail_in_body: toast.detail_in_body,
            details_max_height_px,
            count: toast.entries.len(),
            actions,
        };
        toast_card(
            props,
            cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss_toast(id, cx)),
            cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_details(id, cx)),
        )
        .track_focus(&toast.focus)
        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
            this.set_hovered(id, *hovered, window, cx);
        }))
        .into_any_element()
    }
}

impl Default for MessageCentre {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for MessageCentre {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_focus(window, cx);
        let viewport = window.viewport_size();
        let width = theme::TOAST_WIDTH_PX.min(f32::from(viewport.width) - theme::SPACE_32_PX);
        let height = f32::from(viewport.height);
        let details_max_height_px = height * theme::TOAST_DETAILS_MAX_HEIGHT_RATIO;
        let hidden = self.toasts.len().saturating_sub(theme::TOAST_VISIBLE_LIMIT);
        let toasts = self.toasts[hidden..].to_vec();
        div()
            .id(TOAST_HOST_ID)
            .debug_selector(|| TOAST_HOST_ID.to_owned())
            .w(px(width))
            .when(!toasts.is_empty(), InteractiveElement::occlude)
            .child(
                gpui_base::v_flex()
                    .gap(px(theme::SPACE_8_PX))
                    .max_h(px(height - theme::TOAST_BOTTOM_OFFSET_PX - theme::SPACE_32_PX))
                    .scroll_y_fit(TOAST_SCROLL_ID)
                    .children(
                        toasts
                            .into_iter()
                            .map(|toast| Self::toast_element(toast, details_max_height_px, cx)),
                    )
                    .children((hidden > 0).then(|| {
                        toast_overflow(
                            hidden,
                            cx.listener(|this, _: &ClickEvent, _, cx| this.request_open(cx)),
                        )
                    })),
            )
    }
}
