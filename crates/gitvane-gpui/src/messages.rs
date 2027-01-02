use crate::element_ids;
use crate::symbols;
pub(crate) use shared_types::text_safety::escape_control;
use std::collections::{BTreeMap, HashSet};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use crate::runtime::keychain_still_waiting;
use gpui::{
    AnyElement, App, AppContext, AsyncApp, ClickEvent, Context, Entity, FocusHandle, Global,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use providers::feedback::FEEDBACK_PROVIDER;
use shared_errors::{
    AgentRunError, AiHelpRefusal, CredentialStoreUnavailableReason, Error, GuestFetchFailure,
    InvalidRequestSite, MicroVmRefusal, PUSH_REJECTED_CODE, PreviewSourceUnavailableReason,
    SSH_HOST_KEY_OPERATION, StderrTail, SubtreeMutationRefusal, says_newer_writer,
};
use shared_types::agent_tooling::redact_tool_text_credentials;
use shared_types::companion::{CompanionActionRecord, CompanionOutcome};
use texts::errors::error_note;
use texts::{Caption, Label, Language, language};
use tokio::sync::broadcast;

use crate::atoms::{ScrollRegion, press_if, text_action};
use crate::clipboard::{CopyNotice, copy_to_clipboard};
use crate::copy;
use crate::element_ids::{
    TOAST_ACTION_ID, TOAST_BESIDE_ACTION_ID, TOAST_HOST_ID, TOAST_SCROLL_ID, toast_action_selector,
};
use crate::jobs::{BackgroundJobs, is_endpoint_unsupported, is_superseded};
use crate::model::{
    Notice, SyntaxFailure, WorktreeFailure, companion_action_line, middle_ellipsis,
    take_syntax_failures,
};
use crate::molecules::{ToastCardProps, ToastKind, copy_notice, toast_card, toast_overflow};
use crate::theme;

gpui::actions!(gitvane, [OpenSandboxingSettings, OpenGuestImageSettings, AskCommitIdentity]);

pub fn ask_commit_identity(window: &mut Window, cx: &mut App) {
    window.dispatch_action(Box::new(AskCommitIdentity), cx)
}

const CLIPBOARD_GROUP: &str = "clipboard";
const TOAST_GROUP: &str = "toast";
pub const KEYCHAIN_GROUP: &str = "keychain";
pub const MESSAGES_TARGET: &str = "gitvane::messages";
pub const PR_SWEEP_GROUP: &str = "pull-request-sweep";

pub trait IntoDetail {
    fn into_detail(self) -> Option<Label>;
}

impl IntoDetail for Option<String> {
    fn into_detail(self) -> Option<Label> {
        self.map(Label::from)
    }
}

impl IntoDetail for Label {
    fn into_detail(self) -> Option<Label> {
        Some(self)
    }
}

pub fn live_detail(error: &Error) -> Label {
    live(error, failure_detail)
}

pub fn live_note(error: &Error) -> Label {
    live(error, failure_note)
}

fn live(error: &Error, write: fn(&Error) -> String) -> Label {
    let error = error.clone();
    Label::sentence(move || write(&error))
}

pub fn push_note<C: AppContext>(
    messages: &Entity<MessageCentre>,
    summary: impl Into<Label>,
    detail: impl IntoDetail,
    cx: &mut C,
) {
    messages.update(cx, |messages, cx| messages.push(summary, detail, cx));
}

pub fn push_failure<C: AppContext>(
    messages: &Entity<MessageCentre>,
    summary: impl Into<Label>,
    error: &Error,
    cx: &mut C,
) {
    messages.update(cx, |messages, cx| messages.push_error(summary, error, cx));
}

pub fn push_severity<C: AppContext>(
    messages: &Entity<MessageCentre>,
    severity: MessageSeverity,
    summary: impl Into<Label>,
    detail: impl IntoDetail,
    action: Option<ToastAction>,
    cx: &mut C,
) {
    messages
        .update(cx, |messages, cx| messages.push_severity(severity, summary, detail, action, cx));
}

pub fn dismiss_group<C: AppContext>(messages: &Entity<MessageCentre>, group: &str, cx: &mut C) {
    messages.update(cx, |messages, cx| messages.dismiss_group(group, cx));
}

pub fn report_syntax_failures(messages: &Entity<MessageCentre>, cx: &mut App) {
    for failure in take_syntax_failures() {
        let (summary, language) = match failure {
            SyntaxFailure::UnresolvedLanguage(language) => {
                (copy::SYNTAX_UNRESOLVED_LANGUAGE, language)
            }
            SyntaxFailure::Oversize(language) => (copy::SYNTAX_OVERSIZE, language),
            SyntaxFailure::UnbuildableTheme => {
                (copy::SYNTAX_THEME_UNBUILDABLE, copy::SYNTAX_THEME_SUBJECT.as_str())
            }
        };
        push_note(messages, summary, Some(language.to_owned()), cx);
    }
}

struct ViewReports {
    messages: Entity<MessageCentre>,
    reported: HashSet<u64>,
}

impl Global for ViewReports {}

pub fn install_view_reports(messages: Entity<MessageCentre>, cx: &mut App) {
    cx.set_global(ViewReports { messages, reported: HashSet::new() });
}

pub fn report_view_failure(source: &str, notice: String, cx: &mut App) {
    if !cx.has_global::<ViewReports>() {
        return;
    }
    let reports = cx.global_mut::<ViewReports>();
    let digest = BuildHasherDefault::<DefaultHasher>::default().hash_one(source);
    if !reports.reported.insert(digest) {
        return;
    }
    let messages = reports.messages.clone();
    cx.defer(move |cx| push_note(&messages, notice, None, cx));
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
        Error::AiHelp { reason: AiHelpRefusal::Off } => return copy::AI_HELP_OFF_DETAIL.to_owned(),
        Error::AiHelp { reason: AiHelpRefusal::ConsentRequired } => {
            return copy::AI_HELP_CONSENT_DETAIL.to_owned();
        }
        error if error.needs_worktree_prune() => {
            return format!("{error}. {}", copy::PRUNE_WORKTREES_NEXT_STEP);
        }
        Error::ReviewHeadChanged { reason } => return reason.clone(),
        Error::Validation { reason }
            if reason == copy::REVIEW_DRAFT_HEAD_MOVED
                || reason == copy::REVIEW_DRAFT_APPROVAL_ON_FILE
                || reason.starts_with(copy::REVIEW_DRAFT_EDIT_GONE.as_str())
                || reason.starts_with(copy::REVIEW_DRAFT_COMMIT_GONE)
                || reason.starts_with(copy::REVIEW_DRAFT_BASE_UNFETCHED)
                || reason.starts_with(copy::REVIEW_DRAFT_STALE_UNDECIDED) =>
        {
            return reason.clone();
        }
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
        } => return copy::folder_denied(path),
        _ => {}
    }
    if let Some(detail) = crate::model::provider_failure_detail(
        error,
        crate::model::times::epoch_seconds(SystemTime::now()),
    ) {
        return detail;
    }
    if let Error::CredentialStoreUnavailable { reason } = root_cause(error) {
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
    } else if let Some(sentence) = texts::sentences::of(error) {
        sentence
    } else {
        error.to_string()
    }
}

pub fn guest_image_refused(error: &Error) -> bool {
    matches!(
        root_cause(error),
        Error::GuestImageAccessDenied { .. }
            | Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerFetchFailed(_)
                    | MicroVmRefusal::MissingGuestImage
                    | MicroVmRefusal::GuestImageOutdated,
                ..
            }
    )
}

pub fn plain_failure(message: String) -> String {
    match says_newer_writer(&message) {
        true => copy::REASON_NEWER_VERSION.to_owned(),
        false => message,
    }
}

pub fn failure_note(error: &Error) -> String {
    match root_cause(error) {
        newer if says_newer_writer(&newer.to_string()) => copy::REASON_NEWER_VERSION.to_owned(),
        Error::GuestImageAccessDenied { .. }
        | Error::MicroVmRefused {
            reason:
                MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::GitHubPackageAccessRequired),
            ..
        } => copy::GUEST_IMAGE_REFUSED.to_owned(),
        Error::MicroVmRefused {
            reason: MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::Unreachable),
            ..
        } => copy::GUEST_IMAGE_UNREACHABLE.to_owned(),
        Error::MicroVmRefused {
            reason:
                MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::ManifestRefused {
                    status: 404,
                }),
            ..
        } => copy::GUEST_IMAGE_NOT_THERE.to_owned(),
        Error::MicroVmRefused { reason: MicroVmRefusal::GuestImageOutdated, .. } => {
            copy::GUEST_IMAGE_OUTDATED.to_owned()
        }
        Error::MicroVmRefused { reason: MicroVmRefusal::MissingGuestImage, .. } => {
            copy::GUEST_IMAGE_NOT_INSTALLED.to_owned()
        }
        Error::Commit { detail, .. } => output_note(copy::COMMIT_STOPPED.as_str(), detail),
        Error::Signing { detail } => output_note(copy::SIGNING_STOPPED.as_str(), detail),
        Error::AgentCommitSignatureRefused { commit } => {
            copy::agent_commit_signature_refused(commit)
        }
        Error::PushHookRejected { stderr, .. }
        | Error::ReferenceTransactionHookRejected { stderr } => {
            output_note(copy::HOOK_REFUSED.as_str(), stderr)
        }
        refused if refused.code() == PUSH_REJECTED_CODE => {
            let reason = escape_control(&plain_line(&failure_detail(refused)));
            copy::push_refused(copy::as_sentence(&reason))
        }
        Error::SubtreeMutationRefused { reason, .. } if language() == Language::English => {
            plain_line(&copy::as_sentence(&reason.to_string()))
        }
        Error::Git { .. }
        | Error::Repo { .. }
        | Error::Staging { .. }
        | Error::Worktree { .. }
        | Error::Diff { .. }
        | Error::Rebase { .. }
        | Error::Agent { .. }
        | Error::Store { .. }
        | Error::WorkingFile { .. }
        | Error::CheckoutFilterFailed { .. }
        | Error::CheckoutFilterPartial { .. }
        | Error::PatchRejected { .. }
        | Error::ProviderRefused { .. }
        | Error::RemoteConnection { .. }
        | Error::Ipc { .. } => copy::REASON_IN_DETAILS.to_owned(),
        other => {
            let detail = failure_detail(other);
            if language() != Language::English && detail == other.to_string() {
                error_note(other.code(), other.class(), &detail).to_owned()
            } else {
                plain_line(&detail)
            }
        }
    }
}

fn output_note(sentence: &str, output: &str) -> String {
    let last = output.lines().rev().find(|line| line.chars().any(char::is_alphanumeric));
    match last {
        Some(line) => format!("{sentence} {}", plain_line(line)),
        None => sentence.to_owned(),
    }
}

fn plain_line(text: &str) -> String {
    let line = copy::hide_home(&text.split_whitespace().collect::<Vec<_>>().join(" "));
    middle_ellipsis(&redact_tool_text_credentials(&line), theme::MESSAGE_NOTE_CHARS)
}

fn identity_remedy() -> ToastAction {
    ToastAction::new(copy::COMMON_OPEN_IDENTITY_SETTINGS, ask_commit_identity)
}

fn remedy_action(error: &Error) -> Option<ToastAction> {
    match root_cause(error) {
        Error::ProviderSignOnRequired { url: Some(url), .. } => {
            let url = url.clone();
            Some(ToastAction::new(copy::OPEN_SIGN_ON_PAGE, move |_, cx| cx.open_url(&url)))
        }
        Error::MicroVmRefused {
            reason: MicroVmRefusal::ScratchRootInvalid | MicroVmRefusal::ScratchSpaceShort { .. },
            ..
        } => Some(ToastAction::new(copy::OPEN_WORK_FOLDER_SETTING, |window, cx| {
            window.dispatch_action(Box::new(OpenSandboxingSettings), cx)
        })),
        Error::MicroVmRefused {
            reason: MicroVmRefusal::MissingGuestImage | MicroVmRefusal::GuestImageOutdated,
            ..
        } => Some(ToastAction::new(copy::AGENT_SETUP_OPEN_IMAGE, |window, cx| {
            window.dispatch_action(Box::new(OpenGuestImageSettings), cx)
        })),
        Error::Commit { detail, .. } if detail == engine_git::COMMIT_IDENTITY_MISSING => {
            Some(identity_remedy())
        }
        Error::SubtreeMutationRefused {
            reason: SubtreeMutationRefusal::MissingIdentity, ..
        } => Some(identity_remedy()),
        Error::Validation { reason }
            if reason == copy::DEPENDENCY_POLICY_IDENTITY_MISSING.as_str() =>
        {
            Some(identity_remedy())
        }
        _ => None,
    }
}

fn root_cause(error: &Error) -> &Error {
    match error {
        Error::Dispatch { source, .. } => root_cause(source),
        other => other,
    }
}

fn next_step_reason(error: &Error) -> Option<::texts::Text> {
    match error {
        newer if says_newer_writer(&newer.to_string()) => Some(copy::REASON_NEWER_VERSION),
        Error::Git { operation, .. } if *operation == SSH_HOST_KEY_OPERATION => {
            Some(copy::REASON_HOST_KEY)
        }
        Error::Transport { .. } => Some(copy::REASON_UNREACHABLE),
        Error::Authentication { .. } => Some(copy::REASON_SIGN_IN),
        Error::SshKeyRejected { .. } => Some(copy::REASON_SSH_KEY),
        _ => None,
    }
}

pub(crate) struct FetchPause {
    pub reason: Option<Label>,
    pub next_step: ::texts::Text,
    pub hand_fetch_helps: bool,
}

pub(crate) fn automatic_fetch_pause(error: &Error) -> FetchPause {
    let by_hand = |reason| FetchPause {
        reason,
        next_step: copy::MESSAGES_FETCH_BY_HAND,
        hand_fetch_helps: true,
    };
    let only = |next_step| FetchPause { reason: None, next_step, hand_fetch_helps: false };
    match root_cause(error) {
        newer if says_newer_writer(&newer.to_string()) => only(copy::REASON_NEWER_VERSION),
        Error::RemoteTransport { reason } => by_hand(Some(Label::from(*reason))),
        cause @ Error::Git { operation, .. } if *operation == SSH_HOST_KEY_OPERATION => {
            FetchPause {
                reason: next_step_reason(cause).map(Label::from),
                ..only(copy::MESSAGES_CHECK_HOST_KEY)
            }
        }
        cause => by_hand(next_step_reason(cause).map(Label::from)),
    }
}

pub struct CommandFailure {
    pub summary: Label,
    pub note: Label,
    pub detail: Label,
    pub next_step: bool,
    pub sign_in_refused: bool,
}

pub fn command_failure(
    summary: impl Into<Label>,
    remote: Option<&str>,
    error: &Error,
) -> CommandFailure {
    let summary = summary.into();
    let cause = root_cause(error);
    let short = next_step_reason(cause);
    let next_step = short.is_some();
    let summary = match short {
        Some(short) => Label::sentence(move || copy::failed_because(&summary, short.as_str())),
        None => summary,
    };
    let (refused, remote) = (cause.clone(), remote.map(str::to_owned));
    let detail = Label::sentence(move || {
        let reason = match &refused {
            Error::Authentication { host, username } => {
                copy::sign_in_refused(host, username.as_deref())
            }
            other => failure_detail(other),
        };
        match &remote {
            Some(remote) => copy::remote_failure_detail(remote, &reason),
            None => reason,
        }
    });
    let sign_in_refused =
        matches!(cause, Error::Authentication { .. } | Error::AccountRefused { .. });
    CommandFailure { summary, note: live_note(cause), detail, next_step, sign_in_refused }
}

pub fn automatic_fetch_key(common: &Path, remote: &str) -> MessageKey {
    MessageKey {
        group: format!("automatic-fetch:{}", common.display()),
        kind: MessageKind::AutomaticFetch,
        code: Some(remote.to_owned()),
    }
}

pub fn deliver_from_task(
    messages: &Entity<MessageCentre>,
    summary: impl Into<Label>,
    detail: impl IntoDetail,
    cx: &mut AsyncApp,
) {
    push_note(messages, summary, detail, cx);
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
                    push_severity(&messages, severity, title, detail, None, cx);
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
    AutomaticFetch,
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

fn join_lines(lines: &[String]) -> String {
    let escaped: Vec<String> = lines.iter().map(|line| escape_control(line)).collect();
    escaped.join(copy::WORKTREE_PATH_LIST_SEPARATOR)
}

fn escaped(label: Label) -> Label {
    rewritten(label, escape_control)
}

fn escaped_lines(text: &str) -> String {
    text.lines().map(escape_control).collect::<Vec<_>>().join("\n")
}

fn rewritten(label: Label, write: fn(&str) -> String) -> Label {
    if matches!(label, Label::Sentence(_)) {
        return Label::sentence(move || write(&label));
    }
    let text = write(&label);
    if text == label.as_str() { label } else { Label::from(text) }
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
            | MessageKind::DependencyReadNotice
    )
}

fn notice_code(notice: &Notice) -> String {
    std::iter::once(&notice.summary)
        .chain(&notice.detail)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n")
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
    pub summary: Label,
    pub detail: Option<Label>,
    pub key: Option<MessageKey>,
    pub action: Option<ToastAction>,
    pub repository: Option<SharedString>,
}

impl Message {
    pub fn title(&self) -> SharedString {
        match &self.repository {
            Some(label) => copy::repository_source(&self.summary, label).into(),
            None => self.summary.clone().into(),
        }
    }
}

struct MessageOrigin {
    key: Option<MessageKey>,
    repository: Option<SharedString>,
    detail_in_body: bool,
    note: Option<Label>,
}

impl MessageOrigin {
    fn operation() -> Self {
        Self { key: None, repository: None, detail_in_body: false, note: None }
    }

    fn keyed(key: MessageKey, repository: Option<SharedString>) -> Self {
        Self { key: Some(key), repository, detail_in_body: false, note: None }
    }
}

type ToastHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type DismissHandler = Rc<dyn Fn(&mut App)>;

#[derive(Clone)]
pub struct ToastAction {
    label: Caption,
    handler: ToastHandler,
    dismissed: Option<DismissHandler>,
    job: Option<(Entity<BackgroundJobs>, Caption)>,
    beside: Option<Box<ToastAction>>,
}

impl ToastAction {
    pub fn new(
        label: impl Into<Caption>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let label = label.into();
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

    pub fn tracked(self, jobs: Entity<BackgroundJobs>, job: impl Into<Caption>) -> Self {
        Self { job: Some((jobs, job.into())), ..self }
    }

    pub fn busy(&self, cx: &App) -> bool {
        self.job.as_ref().is_some_and(|(jobs, job)| jobs.read(cx).holds_any(&[*job]))
    }

    pub fn label(&self) -> Caption {
        self.label
    }

    pub fn shown_label(&self, cx: &App) -> Caption {
        if self.busy(cx) { copy::ACTION_RUNNING.into() } else { self.label }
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
    summary: Label,
    details: Option<Label>,
    note: Option<Label>,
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
    fn new(id: u64, kind: ToastKind, summary: Label, cx: &mut App) -> Self {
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

    pub fn attribute_since(&mut self, watermark: u64, repository: Option<&str>) {
        let Some(repository) = repository else {
            return;
        };
        for message in &mut self.entries {
            if message.id >= watermark && message.key.is_none() {
                message.repository = Some(repository.to_owned().into());
            }
        }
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
        summary: impl Into<Label>,
        detail: impl IntoDetail,
        cx: &mut Context<Self>,
    ) {
        self.push_severity(MessageSeverity::Error, summary, detail, None, cx);
    }

    pub fn push_error(&mut self, summary: impl Into<Label>, error: &Error, cx: &mut Context<Self>) {
        self.push_error_with_action(summary, error, None, cx);
    }

    pub fn push_error_with_action(
        &mut self,
        summary: impl Into<Label>,
        error: &Error,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        if let Error::CredentialStoreUnavailable { reason } = root_cause(error)
            && reason.is_unanswered()
        {
            self.push_keychain(*reason, cx);
        } else if !is_superseded(error) {
            let action = match (remedy_action(error), action) {
                (Some(remedy), Some(action)) => Some(remedy.beside(action)),
                (remedy, action) => remedy.or(action),
            };
            self.push_noted(summary, live_note(error), live_detail(error), action, cx);
        }
    }

    pub fn push_noted(
        &mut self,
        summary: impl Into<Label>,
        note: impl Into<Label>,
        detail: impl Into<Label>,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let note = Some(escaped(note.into()));
        let origin = MessageOrigin { note, ..MessageOrigin::operation() };
        let detail = Some(rewritten(detail.into(), escaped_lines));
        self.publish(origin, MessageSeverity::Error, summary.into(), detail, action, cx);
    }

    pub fn offer_keychain_actions(&mut self, ask_again: ToastAction, set_aside: ToastAction) {
        self.set_aside = Some(set_aside.beside(ask_again.clone()));
        self.ask_again = Some(ask_again);
    }

    pub fn keychain_waiting(&mut self, cx: &mut Context<Self>) -> Option<bool> {
        keychain_still_waiting()
            .map_err(|error| self.push_error(copy::KEYCHAIN_SUMMARY, &error, cx))
            .ok()
    }

    pub fn push_keychain(
        &mut self,
        reason: CredentialStoreUnavailableReason,
        cx: &mut Context<Self>,
    ) {
        if reason == CredentialStoreUnavailableReason::Slow
            && self.keychain_waiting(cx) == Some(false)
        {
            return;
        }
        let note = copy::credential_note(reason);
        self.dismiss_group_except(KEYCHAIN_GROUP, &[note.as_str()], cx);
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
        let detail = Some(Label::from(note));
        self.publish(origin, severity, copy::KEYCHAIN_SUMMARY.into(), detail, action, cx);
    }

    pub fn push_batch_errors(
        &mut self,
        summary: impl Into<Label>,
        failures: &[(&str, &Error)],
        cx: &mut Context<Self>,
    ) {
        let summary = summary.into();
        let reported: Vec<_> = failures.iter().filter(|(_, error)| !is_superseded(error)).collect();
        match reported.as_slice() {
            [] => {}
            [(name, error)] => self.push_severity(
                MessageSeverity::Error,
                {
                    let (summary, name) = (summary.clone(), (*name).to_owned());
                    Label::sentence(move || copy::batch_item_failed(&summary, &name))
                },
                live_detail(error),
                None,
                cx,
            ),
            _ => {
                let failed: Vec<(String, Error)> = reported
                    .iter()
                    .map(|(name, error)| ((*name).to_owned(), (*error).clone()))
                    .collect();
                let (summary, count) = (summary.clone(), failed.len());
                let detail = Label::sentence(move || {
                    let line = |(name, error): &(String, Error)| {
                        format!("{name}: {}", failure_detail(error))
                    };
                    join_lines(&failed.iter().map(line).collect::<Vec<_>>())
                });
                self.publish(
                    MessageOrigin::operation(),
                    MessageSeverity::Error,
                    Label::sentence(move || copy::batch_failed(&summary, count)),
                    Some(detail),
                    None,
                    cx,
                );
            }
        }
    }

    pub fn push_sync_outcome(
        &mut self,
        notice: Option<::texts::Text>,
        skipped: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(line) = notice {
            self.push_warning(line, cx);
        }
        if skipped > 0 {
            self.push_warning(Label::sentence(move || copy::pr_sync_skipped(skipped)), cx);
        }
    }

    pub fn push_warning(&mut self, summary: impl Into<Label>, cx: &mut Context<Self>) {
        self.push_severity(MessageSeverity::Warning, summary, None, None, cx);
    }

    pub fn push_severity(
        &mut self,
        severity: MessageSeverity,
        summary: impl Into<Label>,
        detail: impl IntoDetail,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let detail = detail.into_detail().map(escaped);
        self.publish(MessageOrigin::operation(), severity, summary.into(), detail, action, cx);
    }

    pub fn push_next_step(
        &mut self,
        summary: impl Into<Label>,
        step: impl Into<Label>,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let origin = MessageOrigin { detail_in_body: true, ..MessageOrigin::operation() };
        let step = Some(escaped(step.into()));
        self.publish(origin, MessageSeverity::Error, summary.into(), step, action, cx);
    }

    pub fn push_lines(
        &mut self,
        severity: MessageSeverity,
        summary: impl Into<Label>,
        lines: &[String],
        cx: &mut Context<Self>,
    ) {
        let detail = lines_detail(lines).map(Label::from);
        self.publish(MessageOrigin::operation(), severity, summary.into(), detail, None, cx);
    }

    fn publish(
        &mut self,
        origin: MessageOrigin,
        severity: MessageSeverity,
        summary: Label,
        detail: Option<Label>,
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
            (Some(note), Some(detail)) if note.as_str() != detail.as_str() => {
                let (note, detail) = (note.clone(), detail.clone());
                Some(Label::sentence(move || format!("{note}\n{detail}")))
            }
            _ => detail.clone(),
        };
        let details = detail.filter(|detail| note.as_deref() != Some(detail.as_str()));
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
        summary: impl Into<Label>,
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
        summary: impl Into<Label>,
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
        let summary = summary.into();
        self.dismiss_group_except(group, &codes.iter().map(String::as_str).collect::<Vec<_>>(), cx);
        for (failure, code) in failures.iter().zip(codes) {
            let key = MessageKey { group: group.to_owned(), kind, code: Some(code) };
            self.push_keyed(key, summary.clone(), live_detail(&failure.error), cx);
        }
    }

    pub fn push_keyed(
        &mut self,
        key: MessageKey,
        summary: impl Into<Label>,
        detail: impl IntoDetail,
        cx: &mut Context<Self>,
    ) {
        self.push_keyed_severity(key, MessageSeverity::Error, summary, detail, cx);
    }

    pub fn push_keyed_with_action(
        &mut self,
        key: MessageKey,
        summary: impl Into<Label>,
        detail: impl IntoDetail,
        action: ToastAction,
        cx: &mut Context<Self>,
    ) {
        let detail = detail.into_detail().map(escaped);
        let origin = MessageOrigin::keyed(key, None);
        self.publish(origin, MessageSeverity::Error, summary.into(), detail, Some(action), cx);
    }

    pub fn ask(
        &mut self,
        key: MessageKey,
        summary: impl Into<Label>,
        detail: impl Into<Label>,
        answers: ToastAction,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_key(&key, cx);
        let origin = MessageOrigin { detail_in_body: true, ..MessageOrigin::keyed(key, None) };
        let detail = Some(detail.into());
        self.publish(origin, MessageSeverity::Warning, summary.into(), detail, Some(answers), cx);
    }

    pub fn push_keyed_noted(
        &mut self,
        key: MessageKey,
        summary: impl Into<Label>,
        note: impl Into<Label>,
        detail: impl Into<Label>,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let note = Some(escaped(note.into()));
        let origin = MessageOrigin { note, ..MessageOrigin::keyed(key, None) };
        let detail = Some(escaped(detail.into()));
        self.publish(origin, MessageSeverity::Error, summary.into(), detail, action, cx);
    }

    pub fn push_keyed_severity(
        &mut self,
        key: MessageKey,
        severity: MessageSeverity,
        summary: impl Into<Label>,
        detail: impl IntoDetail,
        cx: &mut Context<Self>,
    ) {
        self.push_keyed_in(key, severity, None, summary, detail, cx);
    }

    pub fn replace_warning(
        &mut self,
        key: MessageKey,
        summary: Option<Label>,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_key(&key, cx);
        let Some(summary) = summary else {
            return;
        };
        let origin = MessageOrigin::keyed(key, None);
        self.publish(origin, MessageSeverity::Warning, summary, None, action, cx);
    }

    pub fn push_keyed_in(
        &mut self,
        key: MessageKey,
        severity: MessageSeverity,
        repository: Option<SharedString>,
        summary: impl Into<Label>,
        detail: impl IntoDetail,
        cx: &mut Context<Self>,
    ) {
        let detail = detail.into_detail().map(escaped);
        let origin = MessageOrigin::keyed(key, repository);
        self.publish(origin, severity, summary.into(), detail, None, cx);
    }

    pub fn push_keyed_lines_in(
        &mut self,
        key: MessageKey,
        severity: MessageSeverity,
        repository: Option<SharedString>,
        (summary, lines): (impl Into<Label>, &[String]),
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let origin = MessageOrigin::keyed(key, repository);
        self.publish(
            origin,
            severity,
            summary.into(),
            lines_detail(lines).map(Label::from),
            action,
            cx,
        );
    }

    pub fn sync_notices(
        &mut self,
        group: &str,
        kind: MessageKind,
        repository: Option<SharedString>,
        notices: &[Notice],
        cx: &mut Context<Self>,
    ) {
        let codes: Vec<String> = notices.iter().map(notice_code).collect();
        if acknowledgeable(kind) {
            let kept: Vec<&str> = codes.iter().map(String::as_str).collect();
            self.dismiss_group_except(group, &kept, cx);
        } else {
            self.dismiss_group(group, cx);
        }
        for (notice, code) in notices.iter().zip(codes) {
            let key = MessageKey { group: group.to_owned(), kind, code: Some(code) };
            self.push_keyed_lines_in(
                key,
                notice.severity,
                repository.clone(),
                (notice.summary.clone(), &notice.detail),
                None,
                cx,
            );
        }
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
        self.dismiss_group_except(element_ids::SAVED_REJECTION_GROUP, &codes, cx);
        for (code, summary, detail) in notices {
            let key = MessageKey {
                code: Some(code.clone()),
                ..MessageKey::bare(
                    element_ids::SAVED_REJECTION_GROUP,
                    MessageKind::SavedFilterRejected,
                )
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
        summary: impl Into<Label>,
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
            let detail = Label::from(detail);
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
        let prefix = format!("{scope}{}", symbols::DOT_SEPARATOR);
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
                    Label::from((*line).to_owned()),
                    Some(detail.into()),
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
        summary: Label,
        detail: Option<Label>,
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
            detail,
            key: origin.key,
            action,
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
                copy_to_clipboard(text.to_string(), copy::COPIED_MESSAGE, cx);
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
        let run = action.clone();
        window.defer(cx, move |window, cx| run.run(window, cx));
        let Some((jobs, job)) = action.job.clone() else {
            return self.dismiss_toast(id, cx);
        };
        let before = jobs.read(cx).started_count();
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
            summary: toast.summary.into(),
            details: toast.details.map(Into::into),
            note: toast.note.map(Into::into),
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
            .children(cx.try_global::<CopyNotice>().map(|notice| copy_notice(notice.line.as_str())))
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
