mod terminal;
pub use terminal::TerminalError;
mod credential_helper;
pub use credential_helper::{AccessRefusal, CredentialHelperFailure, HelperAnswer};
mod foreign_repository;
pub use foreign_repository::ForeignRepositoryKind;
mod git_name;
mod jujutsu;
mod lore;
pub use git_name::{is_git_directory_name, is_git_name};
pub use jujutsu::JujutsuRefusal;
pub use lore::LoreRefusal;
mod revert_file;
pub use revert_file::RevertFileRefusal;
mod undo;
pub use undo::{UNDO_MAX_STEPS, UNDO_RETENTION_DAYS, UndoRejection, UndoStop};

pub const CONFLICT_MARKERS_CODE: &str = "conflict_markers";
pub const CHANGES_BY_HAND_CODE: &str = "discard_changes_by_hand";
pub const SAVE_REQUIRED_CODE: &str = "discard_save_required";
mod bisect;
pub use bisect::BisectRejection;
mod webview_wire;
pub use webview_wire::WebviewWireRejection;
mod webview_helper;
pub use webview_helper::WebviewHelperFailure;
mod merge_cleanup;
pub use merge_cleanup::MergeCleanupCheck;

mod local_network;
mod preview_image;
pub use local_network::{is_private_network, local_network_hint, local_network_may_block};
pub use preview_image::PreviewImageRefusal;
mod branch_integration;
mod copy;
mod oauth_session;
pub use oauth_session::OAuthSessionStartFailure;
mod nested_reason;
mod worktree_add;
mod worktree_path;
pub use nested_reason::NestedReason;
pub use worktree_add::WorktreeAddRefusal;
use worktree_add::worktree_add_message;
pub use worktree_path::WorktreePathState;
use worktree_path::registered_worktree_message;
mod merge_recovery;
pub use merge_recovery::MergeRecoveryRejection;
mod discard;
pub use discard::DiscardRejection;
mod branch_upstream;
mod conflict_agent;
mod flow;
mod release;
pub use release::ReleaseRejection;
mod insight_unavailability;
mod local_review;
mod multiplan;
mod settings_edit;
pub use branch_integration::BranchIntegrationRejection;
pub use branch_upstream::BranchUpstreamRejection;
pub use conflict_agent::ConflictAgentRefusal;
pub use flow::{FlowRejection, LocalAgentReviewAvailability};
pub use insight_unavailability::InsightUnavailability;
pub use local_review::LocalReviewRefusal;
pub use multiplan::MultiplanRejection;
pub use settings_edit::SettingsEditRejection;
mod companion;
pub use companion::CompanionRejection;
mod team_document;
pub use team_document::TeamDocumentRejection;
pub mod account_registry;
mod agent_bus;
pub use agent_bus::AgentBusRejection;
mod model_key;
pub use model_key::ModelKeyRefusal;
mod ai_help;
pub use ai_help::AiHelpRefusal;
mod commit_suggestion;
pub use commit_suggestion::CommitSuggestionRefusal;
mod explain;
pub use explain::ExplainRefusal;
mod automatic_review;
mod lfs_download;
mod notification;
pub use automatic_review::AutomaticReviewRejection;
pub use lfs_download::LfsDownloadRefusal;
pub use notification::NotificationRejection;
mod rate_limit_kind;
pub use rate_limit_kind::RateLimitKind;
mod agent_run;
pub use agent_run::{AgentRunError, AgentRunOutputInvalidCause, AgentRunRequestField};
mod invalid_request_site;
pub use invalid_request_site::InvalidRequestSite;
mod agent_history;
pub use agent_history::AgentHistoryRejection;
mod agent_tooling;
pub use agent_tooling::{
    AgentStreamEnding, AgentStreamField, AgentStreamRecord, AgentStreamRejection,
    AgentStreamTransition, AgentToolingRejection, CLI_EVENT_DIGEST_BYTES, CliEventDigest,
};
pub mod microvm;
pub mod sidecar_manifest;
pub use microvm::{
    BYTES_PER_MEGABYTE, GuestBootEvent, GuestBootStage, GuestFetchFailure, GuestImageProbeFailure,
    HostFailureCause, HostFailureSource, HostFileType, HostLayer, HostMetadata, HostOperation,
    HostPredicate, HostProblem, HostProgramKind, MicroVmFailureCause, MicroVmRefusal,
    MicroVmSessionId, MicroVmStage, ProgramDownloadFailure, TeardownResidue, VzErrorDomain,
    VzOperation,
};
pub use sidecar_manifest::SidecarManifestError;
pub mod branch_hygiene;
pub mod branch_removal;
pub mod code_index_skip;
pub mod dependency_insights_rules;
pub mod pull_request_start;
pub mod remote_clone;
pub mod remote_protocol;
pub mod repository_configuration;
pub mod review_anchor;
pub mod review_capture;
pub mod review_order_rules;
pub mod review_repository;
pub mod saved_pr_view;
pub mod stack;
pub mod stash;
pub mod structural_identity;
pub mod submodule;
pub mod subtree;
pub mod suggestion_apply;
pub mod switch;

pub use account_registry::AccountRegistryRejection;
pub use branch_hygiene::BranchHygieneRejection;
pub use branch_removal::{BranchRemovalRejection, BranchVerdictKind};
pub use code_index_skip::CodeIndexSkip;
pub use dependency_insights_rules::DependencyInsightsRejection;
pub use pull_request_start::PullRequestStartRejection;
pub use remote_clone::RemoteCloneRefusal;
pub use remote_protocol::RemoteProtocolRefusal;
pub use repository_configuration::RepositoryConfigurationRejection;
pub use review_anchor::ReviewAnchorRejection;
pub use review_capture::ReviewCaptureRejection;
pub use review_order_rules::{ReviewOrderRuleSource, ReviewOrderRulesRejection};
pub use review_repository::{ReviewRepositoryBudget, ReviewRepositoryRejection};
pub use saved_pr_view::SavedPrViewRejection;
pub use stack::StackRejection;
pub use stash::{IndexMark, StashMutationRefusal};
pub use structural_identity::StructuralIdentityRejection;
pub use submodule::{SubmoduleRemovalRefusal, SubmoduleUrlRefusal};
pub use subtree::{SubtreeMutationRefusal, SubtreeTrailerRejection};
pub use suggestion_apply::SuggestionApplyRejection;
pub use switch::{SwitchMutationContext, SwitchMutationRefusal};

use std::path::PathBuf;

pub const BARE_REPOSITORY_SENTENCE: &str = "this is a bare repository without working files; \
     history, branches, fetch and push work here, and work on files needs a clone or a worktree";
pub const NEWER_SETTINGS_REASON: &str = "settings file was written by a newer version";
pub const UNKNOWN_SETTING_REASON: &str = "unknown key or value";

pub fn settings_file_sentence(
    path: impl std::fmt::Display,
    line: Option<u32>,
    reason: &str,
) -> String {
    if reason.ends_with(NEWER_SETTINGS_REASON) {
        return format!(
            "{path} was written by a newer GitVane. Your settings stay unchanged; update GitVane \
             to use them."
        );
    }
    let place = match line {
        Some(line) => format!("line {line} of {path}"),
        None => path.to_string(),
    };
    if let Some((_, name)) = reason.split_once(UNKNOWN_SETTING_REASON) {
        return format!(
            "{place},{name}: GitVane does not know this setting. It may be a typing mistake or come \
             from a newer version. Settings stay unchanged until it is corrected."
        );
    }
    format!("GitVane cannot read {place}. Your settings stay unchanged until the file is repaired.")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CheckoutFilterRefusal {
    #[error(
        "this operation cannot execute external filters; abort it if it started and run it with git in a terminal"
    )]
    Libgit2Checkout,
    #[error(
        "isolated worktrees cannot execute external filters; do this work in your own checkout"
    )]
    IsolatedWorktree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StagedDeletionCause {
    StagedTreeDepth,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobCancellationCause {
    RequestedByUser,
    SupersededByNewerRequest,
    SchedulerShutdown,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSourceUnavailableReason {
    NotFound,
    PermissionDenied,
    Other,
}

impl std::fmt::Display for PreviewSourceUnavailableReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotFound => "not found",
            Self::PermissionDenied => "permission denied",
            Self::Other => "unavailable",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushRejection {
    pub ref_name: String,
    pub reason: String,
}

impl std::fmt::Display for PushRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} ({})", self.ref_name, self.reason)
    }
}

fn render_push_rejections(rejections: &[PushRejection]) -> String {
    rejections.iter().map(PushRejection::to_string).collect::<Vec<_>>().join(REJECTION_SEPARATOR)
}

fn render_conflict_paths(paths: &[String]) -> String {
    paths.join(REJECTION_SEPARATOR)
}

pub const MAX_DISPLAYED_CONFLICT_PATHS: usize = 10;

pub(crate) fn render_saved_discard(id: &str) -> String {
    format!("; the state before it is saved as discard entry {id}")
}

pub fn render_conflict_location(paths: &[String]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let shown = paths.len().min(MAX_DISPLAYED_CONFLICT_PATHS);
    let remaining = paths.len() - shown;
    let mut rendered = format!(" in {}", paths[..shown].join(", "));
    if remaining > 0 {
        rendered.push_str(&format!(", and {remaining} more"));
    }
    rendered
}

fn remote_oid_display(oid: &Option<String>) -> &str {
    match oid {
        Some(oid) => oid,
        None => "not advertised",
    }
}

fn cause_suffix(cause: &Option<String>) -> String {
    match cause {
        Some(cause) => format!(": {cause}"),
        None => String::new(),
    }
}

fn lfs_download_host_display(host: &Option<String>) -> String {
    match host {
        Some(host) => format!(" ({host})"),
        None => String::new(),
    }
}

fn hook_output_display(stderr: &str) -> String {
    if stderr.is_empty() { String::new() } else { format!(": {stderr}") }
}

const NEWER_WRITER_GUIDANCE: &str =
    "; if a newer GitVane or gv wrote this data, update this one before trying again";

pub fn says_newer_writer(message: &str) -> bool {
    message.ends_with(NEWER_WRITER_GUIDANCE)
}

fn schema_update_guidance(found: &u32, expected: &u32) -> &'static str {
    if found > expected { NEWER_WRITER_GUIDANCE } else { "" }
}

const HELD_BY_OTHER_VERSION_LEAD: &str = "another version of GitVane has this open: ";
const HELD_BY_OTHER_VERSION_ADVICE: &str =
    ". Closing it, or starting its new version, is enough; then try again";

pub(crate) fn held_by_other_version(holders: &str) -> String {
    format!("{HELD_BY_OTHER_VERSION_LEAD}{holders}{HELD_BY_OTHER_VERSION_ADVICE}")
}

pub fn holders_in_held_reason(reason: &str) -> Option<&str> {
    reason.strip_prefix(HELD_BY_OTHER_VERSION_LEAD)?.strip_suffix(HELD_BY_OTHER_VERSION_ADVICE)
}

const REJECTION_SEPARATOR: &str = "; ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitCause {
    HookRejected,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramRole {
    Hook,
    Signer,
    MergeDriver,
    RebaseExec,
}

impl std::fmt::Display for ProgramRole {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Hook => "hook",
            Self::Signer => "signer",
            Self::MergeDriver => "merge driver",
            Self::RebaseExec => "rebase exec",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RebasedLeft {
    #[error("your uncommitted changes conflict with it; they are kept in the stash")]
    ConflictsKeptInStash,
    #[error("your staged changes could not be staged again; they are in the files, unstaged")]
    StagingNotRestored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebaseCause {
    CheckoutCollision,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportCause {
    Dns,
    Unreachable,
    ConnectionRefused,
    TimedOut,
    HostKey,
    RepositoryNotFound,
    Protocol,
    StalledTransfer,
    ConnectionClosed,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialStoreUnavailableReason {
    Locked,
    PromptPending,
    Slow,
    Denied,
    ServiceMissing,
    Unopenable,
    Unrecognised,
    Unfinished,
}

impl CredentialStoreUnavailableReason {
    pub fn is_waiting(self) -> bool {
        self == Self::Slow
    }

    pub fn is_unanswered(self) -> bool {
        matches!(self, Self::PromptPending | Self::Slow)
    }
}

impl std::fmt::Display for CredentialStoreUnavailableReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Locked => "locked",
            Self::PromptPending => "approval needed",
            Self::Slow => "waiting for an answer",
            Self::Denied => "denied",
            Self::ServiceMissing => "service missing",
            Self::Unopenable => "saved sign-ins cannot be opened",
            Self::Unfinished => "no answer in time, not finished",
            Self::Unrecognised => "unrecognised failure",
        })
    }
}

impl std::fmt::Display for TransportCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::Dns => "host could not be resolved; check the hostname and DNS",
            Self::Unreachable => "host is unreachable; check the network route and VPN",
            Self::ConnectionRefused => "connection was refused; check the host and port",
            Self::TimedOut => "connection timed out; check network access to the host",
            Self::HostKey => "SSH host key verification failed; verify the host key",
            Self::RepositoryNotFound => "repository was not found; check its path and access",
            Self::Protocol => "remote protocol failed; check the remote URL and server",
            Self::StalledTransfer => {
                "the connection stopped responding; the server may still be processing the \
                 request, wait and retry"
            }
            Self::ConnectionClosed => {
                "the server closed the connection before the transfer was complete; try again, and \
                 send a large push in smaller parts"
            }
            Self::Other => "network connection failed; check the remote and network",
        };
        formatter.write_str(message)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomaticFetchRefusal {
    UnsafeRefspec,
    UnsupportedAddress,
    SshMayAsk,
    OnlyByHand,
    RepositorySshCommand,
    RepositoryAskpass,
    RepositoryCredentialHelper,
    RepositoryExtProtocol,
    RepositoryProxy,
}

impl std::fmt::Display for AutomaticFetchRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UnsafeRefspec => "its fetch refspec would move a local branch",
            Self::UnsupportedAddress => "its address is not an HTTPS or SSH address",
            Self::SshMayAsk => {
                "its SSH settings may ask for input that cannot be shown, for example a security key"
            }
            Self::OnlyByHand => "you chose to fetch it only by hand",
            Self::RepositorySshCommand => {
                "this repository sets its own SSH command (core.sshCommand)"
            }
            Self::RepositoryAskpass => "this repository sets its own password program",
            Self::RepositoryCredentialHelper => "this repository sets its own credential helper",
            Self::RepositoryExtProtocol => "this repository allows ext:: remote commands",
            Self::RepositoryProxy => "this repository sets its own proxy",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomaticFetchQuestion {
    pub address: String,
    pub command: Option<String>,
    pub route: Option<String>,
    pub agent: Option<String>,
    pub digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchPhase {
    PreSend,
    PostSend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HistoryIndexRetry {
    #[error("previous history index is stopping; retry shortly")]
    PreviousStopping,
    #[error("history index workers are busy; retry shortly")]
    WorkersBusy,
    #[error("history index capacity is full; retry shortly")]
    CapacityFull,
    #[error("repository references changed while capturing history; retry shortly")]
    ReferencesChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RunHostUnavailableReason {
    #[error("run host is starting")]
    Starting,
    #[error("state store is busy")]
    StoreBusy,
    #[error("run host initialization failed")]
    InitializationFailed,
}

#[derive(Debug, Clone)]
pub struct MergeCleanupRecoveryCause(std::sync::Arc<std::io::Error>);
impl From<std::io::Error> for MergeCleanupRecoveryCause {
    fn from(error: std::io::Error) -> Self {
        Self(std::sync::Arc::new(error))
    }
}
impl std::fmt::Display for MergeCleanupRecoveryCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}
impl std::error::Error for MergeCleanupRecoveryCause {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self.0.get_ref() {
            Some(source) => Some(source),
            None => Some(self.0.as_ref()),
        }
    }
}

fn foreign_owner_step(trustable: bool) -> &'static str {
    if trustable {
        "If you trust it, use \"Trust this folder\" in the app or add it to safe.directory in \
         your git settings."
    } else {
        "Open it as its owner, or change the owner of its files."
    }
}

const ACCOUNT_NOT_CONNECTED_REASON: &str = "Provider account is not connected";
const CALLBACK_UNMATCHED_REASON: &str = "provider OAuth callback did not match a pending sign-in";
const PAGE_REPEATED_REASON: &str = "pagination cursor repeated the provider page";
const DIFF_RANGE_REASON: &str = "range must be formatted as OLD..NEW";
const STACK_CANDIDATE_REASON: &str = "stack candidate changed; refresh discovery before adopting";
pub const REVISION_INVALID_REASON: &str = "revision is invalid";
pub const ENVIRONMENT_APPROVAL_REFUSAL: &str = "approve .gitvane/agent.yaml of commit ";

pub fn environment_approval_commit(reason: &str) -> Option<&str> {
    let (_, rest) = reason.split_once(ENVIRONMENT_APPROVAL_REFUSAL)?;
    let commit = rest.split_whitespace().next()?;
    commit.bytes().all(|byte| byte.is_ascii_hexdigit()).then_some(commit)
}
pub const PROVIDER_RECONNECT_REASON: &str =
    "the stored provider authorization is no longer valid; reconnect the account";

pub const SSH_HOST_KEY_OPERATION: &str = "ssh_host_key";

#[cfg(target_os = "macos")]
const CONFIGURATION_ACCESS_STEP: &str =
    "allow GitVane to read it in System Settings > Privacy & Security, then try again";
#[cfg(not(target_os = "macos"))]
const CONFIGURATION_ACCESS_STEP: &str = "check that your user may read it, then try again";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkedFile {
    pub path: String,
    pub lines: Vec<u32>,
}

impl std::fmt::Display for MarkedFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let lines: Vec<String> = self.lines.iter().map(u32::to_string).collect();
        write!(formatter, "{} (line {})", self.path, lines.join(", "))
    }
}

fn render_marked_files(files: &[MarkedFile]) -> String {
    files.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    #[error("{reason}")]
    Terminal { reason: TerminalError },
    #[error("provider 'YouTrack feedback' request failed: {detail}")]
    FeedbackDeliveryUncertain { detail: String },
    #[error("{reason}")]
    ReviewHeadChanged { reason: String },
    #[error("{ACCOUNT_NOT_CONNECTED_REASON}")]
    ProviderAccountNotConnected,
    #[error("the account was disconnected while this request ran")]
    ProviderAccountDisconnected,
    #[error("{CALLBACK_UNMATCHED_REASON}")]
    OAuthCallbackUnmatched,
    #[error("{PAGE_REPEATED_REASON}")]
    ProviderPageRepeated,
    #[error("{reason}")]
    ProviderResponseOversized { reason: String },
    #[error("provider '{provider}' request failed: {PROVIDER_RECONNECT_REASON}")]
    ProviderReconnectRequired { provider: String },
    #[error("provider '{provider}' returned HTTP 404: the requested native stack does not exist")]
    ProviderNativeStackMissing { provider: String },
    #[error("{DIFF_RANGE_REASON}")]
    DiffRangeMalformed,
    #[error("{STACK_CANDIDATE_REASON}")]
    StackCandidateStale,
    #[error(
        "these commits have no common history here: this repository is shallow. Fetch the full \
         history, then try again"
    )]
    HistoryNotHere,
    #[error(
        "this remote does not have all of the older history: the repository is still shallow. \
         Fetch the full history from another remote"
    )]
    HistoryStillCut,
    #[error(
        "this repository was cloned without all file contents, and some are not here yet. Fetch \
         the missing files, or clone it again without a filter"
    )]
    ContentNotCloned,
    #[error(
        "the push needs {path}, which this partial clone does not hold and could not fetch: {reason}"
    )]
    PushContentMissing { path: String, reason: String },
    #[error("{reason}")]
    RelayWatch { reason: RelayWatchError },
    #[error("{reason}")]
    RelaySpace { reason: RelaySpaceError },
    #[error("{reason}")]
    PasswordManager { reason: PasswordManagerError },
    #[error("the branch '{branch}' is not pushed to '{remote}' yet: push it first")]
    BranchNotPushed { remote: String, branch: String },
    #[error("merge cleanup check '{check}' failed at {path}")]
    MergeCleanupValidation { path: PathBuf, check: MergeCleanupCheck },
    #[error("merge cleanup recovery check '{check}' failed at {path}: {source}")]
    MergeCleanupRecovery {
        path: PathBuf,
        check: MergeCleanupCheck,
        #[source]
        source: MergeCleanupRecoveryCause,
    },
    #[error("{replay}; {discovery}")]
    MergeCleanupDiscovery {
        #[source]
        replay: MergeCleanupRecoveryCause,
        discovery: MergeCleanupRecoveryCause,
    },
    #[error("recorded cleanup entry changed at {path}")]
    MergeCleanupEntryChanged { path: PathBuf },
    #[error("merge cleanup check '{check}' failed at {path} (original relative path: {relative})")]
    MergeCleanupQuarantinedEntry { path: PathBuf, relative: PathBuf, check: MergeCleanupCheck },
    #[error("merge cleanup abandonment requires Unix")]
    MergeCleanupAbandonUnsupported,
    #[error("cleanup replay abandoned at {path}{}; worktree prune failed: {source}", cause_suffix(.detail))]
    WorktreePruneAfterAbandon {
        path: String,
        detail: Option<String>,
        #[source]
        source: Box<Error>,
    },
    #[error("model provider login is unavailable")]
    ModelProviderLoginUnavailable,
    #[error("model provider login failed")]
    ModelProviderLoginFailed,
    #[error("model provider login failed: {detail}")]
    ModelProviderLoginRejected { detail: String },
    #[error("model provider login failed: the sign-in was not finished in time")]
    ModelProviderLoginTimedOut,
    #[error("model provider login is already running")]
    ModelProviderLoginBusy,
    #[error("model provider login was cancelled")]
    ModelProviderLoginCancelled,
    #[error("the sign-in page could not be opened in a browser; open it manually or retry")]
    ModelProviderLoginBrowserUnavailable,
    #[error("sign-in browser socket path exceeds the Unix socket path limit")]
    ModelProviderLoginSocketPathTooLong,
    #[error(
        "OpenAI API keys are experimental and switched off; start GitVane with EXPERIMENTAL_OPENAI_API_KEY_FEATURE=true to use them"
    )]
    OpenAiKeysDisabled,
    #[error("an API key is one line of printable characters without spaces")]
    ModelKeyInvalid,
    #[error("no API key is stored for this account; replace the key")]
    ModelKeyMissing,
    #[error("{reason}")]
    ModelKeyRefused { reason: ModelKeyRefusal },
    #[error("{reason}")]
    AiHelp { reason: AiHelpRefusal },
    #[error("{reason}")]
    CommitSuggestion { reason: CommitSuggestionRefusal },
    #[error("{reason}")]
    Explain { reason: ExplainRefusal },
    #[error("model {model}: {source}")]
    AiHelpModel {
        model: String,
        #[source]
        source: Box<Error>,
    },
    #[error(
        "the API key is still in the system keychain, so the account was not removed; unlock the keychain, then remove the account again"
    )]
    ModelKeyRemovalFailed,
    #[error("a GitVane account connection is already in progress")]
    GitVaneAccountBusy,
    #[error("this installation is already connected to a GitVane account; disconnect first")]
    GitVaneAccountAlreadyConnected,
    #[error("the GitVane account relay is not configured")]
    GitVaneAccountUnconfigured,
    #[error("this installation is not connected to a GitVane account")]
    GitVaneAccountNotConnected,
    #[error("the GitVane account connection was denied")]
    GitVaneEnrollmentDenied,
    #[error("the GitVane account connection code expired")]
    GitVaneEnrollmentExpired,
    #[error("the GitVane endpoint key is invalid")]
    GitVaneInvalidEndpointKey,
    #[error("the GitVane endpoint proof is invalid")]
    GitVaneInvalidEndpointProof,
    #[error("the GitVane relay refused the time of this computer; set its clock right")]
    GitVaneClockWrong,
    #[error(
        "the GitVane endpoint key is already in use; revoke the old device on the web, then connect again"
    )]
    GitVaneEndpointKeyInUse,
    #[error("the GitVane relay refused HTTP {status_code}: {code}")]
    GitVaneRelayRejected { status_code: u16, code: String },
    #[error("owned remote data is held by a live daemon")]
    OwnedRemoteDataBusy,
    #[error("preview draft changed since it was read")]
    PreviewDraftStale,
    #[error("preview proposal changed since it was reviewed")]
    PreviewProposalStale,
    #[error("Jira connection has pending changes")]
    JiraQueuePending,
    #[error("Jira queue changed since it was read")]
    JiraQueueChanged,
    #[error("Jira queue is full")]
    JiraQueueFull,
    #[error("Jira is unavailable; queued changes are kept")]
    JiraUnavailable,
    #[error("Sign in to Jira again; queued changes are kept")]
    JiraSignInRequired,
    #[error("Jira issue limit is outside the allowed range")]
    JiraIssueLimitInvalid,
    #[error("Jira account changed during synchronization")]
    JiraAccountChanged,
    #[error("Jira may already have this comment")]
    JiraCommentUnconfirmed,
    #[error("Jira results are too large to cache")]
    JiraResultsTooLarge,
    #[error(
        "multiplan {multiplan_id} changed since revision {expected_revision:?}; current revision {actual_revision:?}"
    )]
    MultiplanRevisionStale {
        multiplan_id: String,
        expected_revision: Option<i64>,
        actual_revision: Option<i64>,
    },
    #[error("{reason}")]
    HistoryIndexRetry { reason: HistoryIndexRetry },

    #[error("history snapshot expired; reload history")]
    HistorySnapshotExpired,

    #[error("history indexing was cancelled")]
    HistoryIndexCancelled,

    #[error("history index did not become ready before the deadline; retry the read")]
    HistoryIndexTimeout,

    #[error("history index service stopped")]
    HistoryIndexServiceStopped,
    #[error("the virtual machine could not be used: {reason}")]
    MicroVmRefused { stage: MicroVmStage, reason: MicroVmRefusal },
    #[error("microVM failed at {stage} for session {session_id}: {cause:?}")]
    MicroVmFailed {
        stage: MicroVmStage,
        session_id: MicroVmSessionId,
        cause: Option<MicroVmFailureCause>,
    },
    #[error("{cause}")]
    MicroVmHostRejected { cause: Box<HostFailureCause> },
    #[error("microVM teardown failed for session {session_id}: {residue:?}")]
    MicroVmTeardown { session_id: MicroVmSessionId, residue: Vec<TeardownResidue> },
    #[error("{reason}")]
    AgentRun { reason: AgentRunError },
    #[error("agent run host unavailable: {reason}")]
    AgentRunHostUnavailable { reason: RunHostUnavailableReason },
    #[error("agent run host did not start; its log is {log:?}")]
    AgentRunHostStart { log: std::path::PathBuf },
    #[error(
        "an agent run host of an older GitVane version (process {process}) still has runs; it ends \
         after them and this version then takes over; 'gv agent stop-host' stops its runs now"
    )]
    AgentRunHostOutdated { process: i32, server_version: u16 },
    #[error("agent run host process {process} is still stopping its runs")]
    AgentRunHostStop { process: i32 },
    #[error("{reason}")]
    Flow { reason: FlowRejection },
    #[error("release stopped: {reason}")]
    Release { reason: ReleaseRejection },
    #[error("{reason}")]
    Multiplan { reason: MultiplanRejection },
    #[error("{reason}")]
    Companion { reason: CompanionRejection },
    #[error("system notification: {reason}")]
    Notification { reason: NotificationRejection },
    #[error("automatic review: {reason}")]
    AutomaticReview { reason: AutomaticReviewRejection },
    #[error("{reason}")]
    TeamDocument { reason: TeamDocumentRejection },
    #[error("team document ref {ref_name} refused: {reason}{}", cause_suffix(cause))]
    TeamDocumentRef { ref_name: String, reason: TeamDocumentRejection, cause: Option<String> },
    #[error("team document refused for device {device}: {reason}")]
    TeamDocumentDevice { device: String, reason: TeamDocumentRejection },
    #[error("{reason}")]
    ConflictAgentRefused { reason: ConflictAgentRefusal },
    #[error("{reason}")]
    AgentHistory { reason: AgentHistoryRejection },
    #[error("{reason}")]
    AgentTooling { reason: AgentToolingRejection },
    #[error("{reason}")]
    AgentBus { reason: AgentBusRejection },
    #[error("{reason}")]
    HistoryPurgeRefused { reason: String },
    #[error("history purge ref moved: {ref_name}")]
    HistoryPurgeRefMoved { ref_name: String },
    #[error("history purge plan changed since preview")]
    HistoryPurgePlanChanged,
    #[error("history purge remote ref is malformed: {ref_name}")]
    HistoryPurgeMalformedRemoteRef { ref_name: String },
    #[error("{reason}")]
    BranchIntegration { reason: BranchIntegrationRejection },
    #[error("{reason}")]
    Undo { reason: UndoRejection },
    #[error("{reason}")]
    Bisect { reason: BisectRejection },
    #[error("{reason}")]
    WebviewWire { reason: WebviewWireRejection },
    #[error("{reason}")]
    WebviewHelper { reason: WebviewHelperFailure },
    #[error("{source}")]
    Dispatch {
        phase: DispatchPhase,
        #[source]
        source: Box<Error>,
    },
    #[error("review was partially submitted: {source}")]
    ReviewPartiallySubmitted {
        #[source]
        source: Box<Error>,
    },
    #[error("pull request was created ({created}) but linking it to the plan failed: {source}")]
    PullRequestCreatedLinkFailed {
        created: String,
        #[source]
        source: Box<Error>,
    },
    #[error("review draft cleanup incomplete: {detail}: {source}")]
    ReviewDraftCleanupIncomplete {
        #[source]
        source: Box<Error>,
        detail: String,
    },
    #[error("worktree {worktree_path} is occupied by agent {owner} on task {task_id}")]
    WorktreeOccupiedByAgent { worktree_path: String, owner: String, task_id: String },
    #[error("repository lease is busy; held by {owner} ({task_id}) in {worktree_path}")]
    RepositoryLeaseBusy { worktree_path: String, owner: String, task_id: String },
    #[error("repository lease handoff refused")]
    RepositoryLeaseHandoffRefused,
    #[error("repository scope is busy")]
    RepositoryScopeBusy,
    #[error("GitVane cannot do this in a Jujutsu repository yet; use jj")]
    JujutsuRepository,
    #[error(
        "commit {commit} is signed and publishing has to write it again because of the agent \
         commit below it, but GitVane cannot sign it for you; amend it under your own commit \
         identity with signing working, or without a signature, then publish again"
    )]
    AgentCommitSignatureRefused { commit: String },
    #[error("agent lease advisory is busy")]
    AgentLeaseAdvisoryBusy,
    #[error("agent lease advisory is not a regular file")]
    AgentLeaseAdvisoryInvalidFile,
    #[error("an advisory corpus sync is already running")]
    AdvisoryCorpusSyncBusy,
    #[error("repository lease state is unavailable")]
    RepositoryLeaseStateUnavailable,
    #[error("repository lease {lease_id} at fence {fence} is closed")]
    RepositoryLeaseClosed { lease_id: String, fence: u64 },
    #[error("repository lease {lease_id} at fence {fence} is pending")]
    RepositoryLeasePending { lease_id: String, fence: u64 },
    #[error("{reason}")]
    RepositoryLeaseFenced { reason: LeaseError },
    #[error("repository lease control record is malformed: {reason}")]
    RepositoryLeaseMalformedControlRecord { reason: &'static str },
    #[error("repository lease control record belongs to another repository")]
    RepositoryLeaseForeignControlRecord,
    #[error("repository lease was not found")]
    RepositoryLeaseNotFound,
    #[error("repository lease owner belongs to a different runtime")]
    RepositoryLeaseForeignOwner,
    #[error("repository lease capacity is exhausted")]
    RepositoryLeaseCapacity,
    #[error("repository lease configuration or label is invalid")]
    RepositoryLeaseInvalidInput,
    #[error("repository lease clock moved backwards or overflowed")]
    RepositoryLeaseInvalidClock,
    #[error("repository lease fencing generation is exhausted")]
    RepositoryLeaseGenerationExhausted,
    #[error("secure repository lease identifier generation failed")]
    RepositoryLeaseRandomUnavailable,
    #[error("agent lease '{lease_id}' was not found in this repository session")]
    AgentLeaseNotFound { lease_id: String },
    #[error("{reason}")]
    RemoteTransport { reason: &'static str },
    #[error(
        "remote daemon closed the connection before the request completed; reopen the repository"
    )]
    RemotePeerClosed,
    #[error("remote session is unavailable")]
    RemoteSessionUnavailable,
    #[error("agent lease owner is stale")]
    AgentLeaseOwnerStale,
    #[error("provider sign-in session is unavailable")]
    OAuthSessionUnavailable,
    #[error("OAuth session startup failed: {reason}")]
    OAuthSessionStart { reason: OAuthSessionStartFailure },
    #[error("{message}")]
    RemoteConnection { message: String },
    #[error("remote host specs request refused: {0}")]
    RemoteHostSpecs(SshHostSpecsError),
    #[error("{message}")]
    RemoteCall { code: &'static str, class: code::ErrorClass, message: String },
    #[error("{reason}")]
    RemoteProtocol { reason: RemoteProtocolRefusal },
    #[error("remote protocol version mismatch")]
    RemoteProtocolVersionMismatch { server_version: u16, client_version: u16 },
    #[error("{reason}")]
    RemoteClone { reason: RemoteCloneRefusal },
    #[error("{reason}")]
    AccountRegistry { reason: AccountRegistryRejection },
    #[error("{search}")]
    RemoteDaemonArtifactUnavailable { search: DaemonArtifactSearch },
    #[error("no gitvane daemon is packaged for {target}")]
    RemoteDaemonArtifactMissing { target: String },
    #[error(
        "the gitvane daemon bundle packaged for {target} was rejected: it is missing, unreadable, writable by other users, or built for another version; reinstall GitVane or rebuild the package"
    )]
    RemoteDaemonArtifactIncompatible {
        target: String,
        protocol_mismatch: Option<DaemonArtifactProtocolMismatch>,
    },
    #[error("remote watcher failed after {attempts} attempts: {reason}")]
    RemoteWatchRetriesExhausted { attempts: u32, reason: String },
    #[error("remote cleanup mutex is poisoned")]
    RemoteCleanupLockPoisoned,
    #[error("remote reopen guard mutex is poisoned")]
    RemoteReopenGuardPoisoned,
    #[error("dashboard status memo mutex is poisoned")]
    DashboardStatusMemoPoisoned,
    #[error("remote repository grant was revoked")]
    RemoteGrantRevoked,
    #[error("repository {operation} failed: {detail}")]
    Repo { operation: &'static str, path: Option<PathBuf>, detail: String },

    #[error("CLI stdout pipe is closed")]
    CliOutputClosed,

    #[error("store is closed and serves no further work")]
    StoreClosed,

    #[error("no issue cache is attached to this store")]
    IssueCacheUnavailable,

    #[error("an issue cache is already attached to this store")]
    IssueCacheAlreadyAttached,

    #[error("the change was saved, but the saved Explain answers were not deleted: {detail}")]
    ExplainAnswersKept { detail: String },

    #[error("no git repository found at or above '{}'", path.display())]
    RepositoryNotFound { path: PathBuf },

    #[error("{refusal}: {detail}")]
    Lore { refusal: LoreRefusal, detail: String },

    #[error("{refusal}: {detail}")]
    Jujutsu { refusal: JujutsuRefusal, detail: String },

    #[error("{}", kind.refusal(path))]
    UnsupportedRepository { path: PathBuf, kind: ForeignRepositoryKind },

    #[error(
        "{path:?} belongs to another user ({owner}), so GitVane does not open it. {}",
        foreign_owner_step(trust.is_some())
    )]
    RepositoryForeignOwner { path: PathBuf, owner: String, trust: Option<PathBuf> },

    #[error("a git repository already exists at '{}'", path.display())]
    RepositoryAlreadyExists { path: PathBuf },

    #[error("git operation '{operation}' failed: {detail}")]
    Git { operation: &'static str, detail: String },

    #[error("git operation '{operation}' hit lock contention: {detail}")]
    GitContention { operation: &'static str, detail: String },

    #[error("object {oid} is not in this partial clone and '{remote}' did not supply it: {detail}")]
    PartialCloneObjectMissing { oid: String, remote: String, detail: String },

    #[error("'{path}' cannot be shown: {reason}")]
    FileInspectionRefused { path: String, reason: &'static str },

    #[error("git operation '{operation}' exceeded its {timeout_milliseconds} ms deadline")]
    GitSubprocessTimeout { operation: &'static str, timeout_milliseconds: u64 },

    #[error("operation '{operation}' exceeded its {budget:?} budget")]
    OperationTimedOut { operation: &'static str, budget: std::time::Duration },

    #[error("the native file watch limit was reached")]
    WatchBudgetExceeded,

    #[error("git operation '{operation}' exceeded its {limit}-byte output limit")]
    OutputLimitExceeded { operation: &'static str, limit: usize },

    #[error("git operation '{operation}' exceeded its {limit}-tag limit")]
    TagCountLimitExceeded { operation: &'static str, limit: usize },

    #[error("git operation '{operation}' exited with status {exit_code}: {stderr}")]
    GitExit { operation: &'static str, exit_code: u8, stdout: String, stderr: String },

    #[error("git configuration unreadable: {}; {CONFIGURATION_ACCESS_STEP}", path.display())]
    GitConfigurationUnreadable { path: PathBuf },

    #[error("linking the command line tool at {path:?} failed: {reason}")]
    CliLink { path: PathBuf, reason: String },

    #[error("structural merge helper at {path:?} is unavailable: {reason}")]
    StructuralHelperUnavailable { path: PathBuf, reason: &'static str },

    #[error("gv release at {path:?} failed: {reason}")]
    ReleaseLauncherUnavailable { path: PathBuf, reason: &'static str },

    #[error("release lease was not acquired within {budget:?}")]
    ReleaseLeaseTimedOut { budget: std::time::Duration },

    #[error("structural merge helper cleanup failed during {operation}: {detail}")]
    StructuralHelperCleanup { operation: &'static str, detail: String },

    #[error("diff parse failed: {detail}")]
    Diff { detail: String },

    #[error("review diff inventory exceeded the {limit}-byte budget")]
    ReviewDiffInventoryBudget { limit: usize },

    #[error("worktree WIP and target revision have unrelated histories")]
    WorktreeWipUnrelatedHistories,

    #[error("staging operation '{operation}' failed: {detail}")]
    Staging { operation: &'static str, detail: String },

    #[error("the hunk selection is stale: the diff changed after it was loaded")]
    StaleHunkSelection,

    #[error("rebase step '{step}' failed: {detail}")]
    Rebase { step: String, detail: String, cause: RebaseCause },

    #[error("a rebase is already in progress in this repository")]
    RebaseInProgress,

    #[error("rebase plan must contain at least one step")]
    RebasePlanEmpty,

    #[error("rebase plan references commit outside its range: {oid}")]
    RebasePlanCommitOutsideRange { oid: String },

    #[error("rebase plan repeats commit: {oid}")]
    RebasePlanDuplicateCommit { oid: String },

    #[error("rebase plan omits commit from its range: {oid}")]
    RebasePlanMissingCommit { oid: String },

    #[error("rebase plan illegally reorders commits around merge: {merge_oid}")]
    RebasePlanIllegalReorder { merge_oid: String },

    #[error("the selected commit range contains no commits")]
    RebaseRangeEmpty,

    #[error("rebase range contains merge commit {merge_oid}, which cannot be replayed")]
    RebaseRangeContainsMerge { merge_oid: String },

    #[error(
        "rebase paused at {commit_oid} on conflicts{}; resolve conflicts and continue or abort",
        render_conflict_location(paths)
    )]
    RebaseConflict { commit_oid: String, paths: Vec<String>, sequencer_path: PathBuf },

    #[error(
        "merge paused on conflicts at HEAD {head_oid}{}; resolve conflicts and continue or abort",
        render_conflict_location(paths)
    )]
    MergeConflict { head_oid: String, paths: Vec<String> },

    #[error(
        "pull stopped on merge conflicts{}; the merge was undone and the branch is unchanged",
        render_conflict_location(paths)
    )]
    PullConflict { paths: Vec<String> },

    #[error("the rebase finished, but {left}")]
    RebasedLocalChanges { left: RebasedLeft },

    #[error("{reason}")]
    MergeRecovery { reason: MergeRecoveryRejection },

    #[error("{reason}")]
    Discard { reason: DiscardRejection },

    #[error("{primary}{}", render_saved_discard(id))]
    DiscardInterrupted {
        #[source]
        primary: Box<Error>,
        id: String,
    },

    #[error("stack restack {operation_id} paused on conflicts in branches {branches:?}")]
    StackRestackConflict { operation_id: String, branches: Vec<String> },

    #[error("conflict markers are left in {}", render_marked_files(files))]
    ConflictMarkers { files: Vec<MarkedFile> },

    #[error("conflict resolution failed for {path}: {detail}")]
    Conflict { path: PathBuf, detail: String },

    #[error("worktree operation '{operation}' failed: {detail}")]
    Worktree { operation: &'static str, detail: String },

    #[error("worktree operation failed ({original}); rollback also failed: {rollback_detail}")]
    WorktreeRollbackFailed {
        #[source]
        original: Box<Error>,
        rollback_detail: String,
    },

    #[error("local check failed ({check}); worktree cleanup also failed: {cleanup}")]
    LocalCheckCleanupFailed {
        #[source]
        check: Box<Error>,
        cleanup: Box<Error>,
    },

    #[error("{}", worktree_add_message(reason, path))]
    WorktreeAddRefused { path: String, reason: WorktreeAddRefusal },

    #[error("worktree index remains locked after bounded retries: {worktree_path}")]
    WorktreeLockedByAgent { worktree_path: String },

    #[error("store operation '{operation}' on table '{table}' failed: {detail}")]
    Store { operation: &'static str, table: String, detail: String },

    #[error("store operation '{operation}' on table '{table}' is busy")]
    StoreBusy { operation: &'static str, table: String },

    #[error("{}", held_by_other_version(holders))]
    StoreHeldByOtherVersion { holders: String },

    #[error(
        "the same data was changed elsewhere at the same time, so nothing was saved; try again"
    )]
    StoreWriteConflict { keyspace: &'static str, expected: u64, found: u64 },

    #[error("pull request snapshot head changed: expected {expected}, found {found}")]
    SnapshotHeadMismatch { expected: String, found: String },

    #[error("pull request snapshots use {used_bytes} bytes, over the {budget_bytes} byte budget")]
    SnapshotBudgetExceeded { used_bytes: u64, budget_bytes: u64 },

    #[error("pull request #{number} is pinned and cannot be evicted; unpin it first")]
    SnapshotPinned { number: u64 },

    #[error("pull request #{number} is open or syncing and cannot be evicted")]
    SnapshotOpen { number: u64 },

    #[error("outbox idempotency key already enqueued: {idempotency_key}")]
    OutboxDuplicateIdempotencyKey { idempotency_key: String },

    #[error("outbox idempotency key already sent: {idempotency_key}")]
    OutboxIdempotencyKeyAlreadySent { idempotency_key: String },

    #[error("outbox operation {idempotency_key} is {found}, expected {expected}")]
    OutboxStateMismatch { idempotency_key: String, expected: String, found: String },

    #[error("outbox operation {idempotency_key} is already finished")]
    OutboxAlreadyFinished { idempotency_key: String },

    #[error("outbox operation cannot move from {from} to {to}")]
    OutboxTransitionRefused { from: String, to: String },

    #[error("revision fence mismatch: current {current}, expected {expected}")]
    PullRequestSyncRevisionFenced { current: i64, expected: i64 },

    #[error("pull request sync generation superseded: current {current}, expected {expected}")]
    PullRequestSyncSuperseded { current: i64, expected: i64 },

    #[error("store file '{path}' is not on a supported local filesystem")]
    StoreNetworkFilesystem { path: String },

    #[error("store keyspace '{keyspace}' is reserved for the engine")]
    StoreReservedKeyspace { keyspace: &'static str },

    #[error("{detail}")]
    RecordNotFound { table: &'static str, detail: String },

    #[error(
        "on-disk schema mismatch: found version {version_found}, expected {version_expected}{}",
        schema_update_guidance(version_found, version_expected)
    )]
    Migration { version_found: u32, version_expected: u32 },

    #[error(
        "binary is incompatible with the database schema (database schema {version_found}, binary-supported schema {version_expected}); drain active work, deploy compatible gv and gitvane-daemon binaries, then restart the daemon; do not downgrade the database"
    )]
    PeerDatabaseNewer { version_found: u32, version_expected: u32 },

    #[error(
        "gv/client {client_version}; daemon {daemon_version}; database schema {version_found}; supported schema {version_expected}. Drain active work; deploy compatible gv + gitvane-daemon; restart daemon. Do not downgrade DB."
    )]
    DaemonDatabaseNewer {
        client_version: String,
        daemon_version: String,
        version_found: u32,
        version_expected: u32,
    },

    #[error("provider '{provider}' request failed: {detail}")]
    Provider { provider: String, detail: String },

    #[error("issue #{number} is a pull request")]
    ProviderIssueIsPullRequest { number: u64 },

    #[error("provider conversation truncated: {subject} stopped after {retrieved} items")]
    ProviderConversationTruncated { subject: &'static str, retrieved: usize },

    #[error(
        "provider clock skew: response is {skew_seconds}s ahead of the server date, bound is {bound_seconds}s"
    )]
    ProviderClockSkew { skew_seconds: i64, bound_seconds: i64 },

    #[error(
        "there is no log for this job: a running job has it only when it finishes; a finished \
         one may have been deleted or be hidden from this account, and running it again gives a \
         new one"
    )]
    ProviderJobLogUnavailable,

    #[error(
        "provider '{provider}': the token belongs to a different account than the linked connection"
    )]
    ProviderAccountMismatch { provider: String },

    #[error("provider '{provider}' returned HTTP {status_code}: {detail}")]
    ProviderResponse { provider: String, status_code: u16, detail: String },

    #[error("provider '{provider}' refused HTTP {status_code}: {detail}")]
    ProviderRefused { provider: String, status_code: u16, detail: String },

    #[error("provider '{provider}' version {release} is below the supported minimum {minimum}")]
    ProviderVersionBelowMinimum { provider: String, release: String, minimum: String },

    #[error("the linked provider project no longer matches the origin remote '{full_path}'")]
    ProviderRepositoryIdentityChanged { full_path: String },

    #[error("provider '{provider}' rate limit exceeded: {detail}")]
    RateLimited { provider: String, kind: RateLimitKind, detail: String, reset_at: Option<i64> },

    #[error("YouTrack issue rate limit exceeded; retry after {retry_after_seconds} seconds")]
    YouTrackRateLimited { retry_after_seconds: u64 },

    #[error("agent '{agent}' failed during {operation}: {detail}")]
    Agent { agent: String, operation: &'static str, detail: String },

    #[error("IPC boundary error: {detail}")]
    Ipc { detail: String },

    #[error("job scheduler parallelism is unavailable: {detail}")]
    SchedulerParallelismUnavailable { detail: String },

    #[error("transport to '{host}' failed: {cause}{}", local_network_hint(.host, *.cause))]
    Transport { host: String, username: Option<String>, cause: TransportCause },

    #[error("authentication for '{host}' failed; check credentials and repository access")]
    Authentication { host: String, username: Option<String> },

    #[error("{advice}")]
    SshKeyRejected { host: String, username: Option<String>, advice: String },

    #[error("{provider} denied access")]
    ProviderPermissionDenied { provider: String },

    #[error("{provider} allows this only after you authorize single sign-on for the organization")]
    ProviderSignOnRequired { provider: String, url: Option<String> },

    #[error("checkout of '{target}' refused: dirty worktree")]
    CheckoutRefused { target: String },

    #[error("checkout filter '{driver}' unavailable: {reason}")]
    CheckoutFilterUnavailable { driver: String, reason: CheckoutFilterRefusal },

    #[error("filtered checkout failed: {detail}")]
    CheckoutFilterFailed { detail: String },

    #[error("filtered checkout failed; working tree may be partially updated: {detail}")]
    CheckoutFilterPartial { detail: String },

    #[error("commit failed: {detail}")]
    Commit { detail: String, cause: CommitCause },
    #[error("commit or tag signing failed: {detail}")]
    Signing { detail: String },

    #[error("configured {role} program '{program}' is not available (set by {configured_by})")]
    ProgramMissing { role: ProgramRole, program: String, configured_by: String },
    #[error("the {hook} hook refused with status {status}{}", hook_output_display(output))]
    HookRejected { hook: String, status: i32, output: String },
    #[error("signing with '{program}' failed: {detail}")]
    SigningFailed { program: String, detail: String },
    #[error("merge driver '{driver}' failed on '{path}': {detail}")]
    MergeDriverFailed { driver: String, path: String, detail: String },

    #[error(
        "push of '{branch_name}' to '{remote_name}' refused: non-fast-forward (remote {}, local {local_oid})",
        remote_oid_display(remote_oid)
    )]
    PushNonFastForward {
        remote_name: String,
        branch_name: String,
        remote_oid: Option<String>,
        local_oid: String,
    },

    #[error(
        "overwrite of '{branch_name}' on '{remote_name}' refused: the remote branch moved (remote {})",
        remote_oid_display(observed_remote_oid)
    )]
    PushOverwriteRefused {
        remote_name: String,
        branch_name: String,
        observed_remote_oid: Option<String>,
    },

    #[error(
        "push to '{remote_name}' was rejected by the remote: {}",
        render_push_rejections(rejections)
    )]
    PushRejected { remote_name: String, rejections: Vec<PushRejection> },

    #[error(
        "branch {branch} tracks {upstream_branch}; push.default=simple refuses the name mismatch"
    )]
    PushNameMismatch { branch: String, upstream_branch: String },

    #[error("the reference-transaction hook refused the update{}", hook_output_display(stderr))]
    ReferenceTransactionHookRejected { stderr: String },

    #[error("the {hook} hook refused the push to '{remote_name}'{}", hook_output_display(stderr))]
    PushHookRejected { remote_name: String, hook: String, stderr: String },

    #[error(
        "deletion of '{branch_name}' from '{remote_name}' refused: expected {expected_remote_oid}, advertised {}",
        remote_oid_display(advertised_remote_oid)
    )]
    RemoteBranchDeleteRefused {
        remote_name: String,
        branch_name: String,
        expected_remote_oid: String,
        advertised_remote_oid: Option<String>,
    },

    #[error("no sign-in for '{host}'; connect an account for it or set up a Git credential helper")]
    MissingCredential { host: String, username: Option<String> },

    #[error(
        "the Git credential helper '{helper}' for '{host}' {failure}; connect an account for the server or repair the helper"
    )]
    CredentialHelper { host: String, helper: String, failure: CredentialHelperFailure },

    #[error("'{host}' {refusal} the connected account {}, and {helper}", .accounts.join(", "))]
    AccountRefused {
        host: String,
        accounts: Vec<String>,
        refusal: AccessRefusal,
        helper: HelperAnswer,
    },

    #[error("Git LFS download refused{}: {reason}", lfs_download_host_display(host))]
    LfsDownload { host: Option<String>, reason: LfsDownloadRefusal },

    #[error(
        "the remote workspace names another Git LFS address, {address}, than the remembered {remembered}; permission is required for this download"
    )]
    LfsAddressChanged { address: String, remembered: String, is_inside: bool },

    #[error("automatic fetch refused for '{remote_name}': {reason}")]
    AutomaticFetchRefused { remote_name: String, reason: AutomaticFetchRefusal },

    #[error("automatic fetch of '{remote_name}' waits for your answer")]
    AutomaticFetchAsks { remote_name: String, question: Box<AutomaticFetchQuestion> },

    #[error("credential store unavailable: {reason}")]
    CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason },

    #[error("history scope detached from its repository view")]
    HistoryScopeDetached,

    #[error("credential file refused: {reason}")]
    CredentialFile { reason: &'static str },

    #[error("feedback attachment is invalid: {reason}")]
    FeedbackAttachmentInvalid { reason: &'static str },

    #[error("feedback attachment limit exceeded: {reason}")]
    FeedbackAttachmentLimit { reason: &'static str },

    #[error("feedback feature is unsupported: {feature}")]
    FeedbackUnsupported { feature: &'static str },

    #[error("{tracker} issue tracker does not support {verb}")]
    TrackerWriteUnsupported { tracker: &'static str, verb: &'static str },

    #[error("issue tracker comment is {bytes} bytes; the limit is {limit}")]
    TrackerCommentTooLarge { bytes: usize, limit: usize },

    #[error("feedback log is unavailable: {reason}")]
    FeedbackLogUnavailable { reason: &'static str },

    #[error("feedback view capture failed: {reason}")]
    FeedbackSnapshotFailed { reason: &'static str },

    #[error("{reason}")]
    Validation { reason: String },

    #[error("setting '{key}' refused: {reason}")]
    SettingsEdit { key: &'static str, reason: SettingsEditRejection },

    #[error("{} Cause: {reason}", settings_file_sentence(path.display(), *line, reason))]
    SettingsFile { path: PathBuf, line: Option<u32>, reason: String },

    #[error("provider response field '{field_path}' is invalid")]
    ProviderResponseField { field_path: String },

    #[error("revision '{revision}' was not found")]
    RevisionNotFound { revision: String },

    #[error("branch '{branch_name}' could not be fetched from remote '{remote_name}'")]
    RemoteBranchUnavailable { branch_name: String, remote_name: String },

    #[error(
        "local branch '{branch_name}' has diverged from its remote counterpart: \
         {ahead} ahead, {behind} behind"
    )]
    RemoteBranchDiverged { branch_name: String, ahead: usize, behind: usize },

    #[error("path '{path}' was not found at revision '{revision}'")]
    RevisionFileNotFound { revision: String, path: String },

    #[error("revision '{revision}' is invalid")]
    RevisionInvalid { revision: String },

    #[error("revision '{revision}' is ambiguous")]
    RevisionAmbiguous { revision: String },

    #[error("revision '{revision}' does not resolve to a commit")]
    RevisionNotCommit { revision: String },

    #[error("hunk id is malformed")]
    HunkIdInvalid,

    #[error("hunk id '{id}' is stale; refresh the diff")]
    HunkIdStale { id: String },

    #[error("repository endpoint '{input}' is invalid: {reason}")]
    RepositoryUriInvalid { input: String, reason: &'static str },

    #[error("repository endpoint scheme '{scheme}' is not supported")]
    RepositoryEndpointUnsupported { scheme: &'static str },

    #[error(
        "Repository access is unavailable in this session. Reopen the repository to grant access."
    )]
    RepositoryNotInSession { path: Option<PathBuf> },

    #[error("repository identity changed at '{}'", path.display())]
    RepositoryIdentityChanged { path: PathBuf },

    #[error("The repository changed on disk; reopen it.")]
    RepositoryMetadataChanged { role: &'static str, path: PathBuf },

    #[error("provider repository {repository} is not admitted by the selected grant")]
    ProviderRepositoryNotAdmitted { repository: String },

    #[error(
        "provider account {connection_id} already has an OAuth credential; disconnect it before signing in again"
    )]
    ProviderAccountInUse { connection_id: String },

    #[error(
        "guest layer fetch failed: the registry refused to hand out the guest image, also to the \
         accounts tried ({accounts}); try again later"
    )]
    GuestImageAccessDenied { accounts: String },

    #[error("the guest layer build failed with exit code {exit_code}: {output}")]
    GuestLayerBuildFailed { exit_code: i32, output: String },

    #[error("repository path '{}' is no longer available", path.display())]
    RepositoryPathUnavailable { path: PathBuf },

    #[error("no guest layer provides binary '{executable}' for the preview command")]
    PreviewGuestBinaryMissing { executable: String },

    #[error("preview image {image}: {refusal}")]
    PreviewImage { image: String, refusal: PreviewImageRefusal },

    #[error("the preview service {service} did not start")]
    PreviewServiceFailed { service: String },

    #[error("the preview service {service} cannot be started: {reason}")]
    PreviewServiceRefused { service: String, reason: String },

    #[error("The start script stopped: {line}")]
    PreviewScriptStopped { line: String },

    #[error("port {port} for {service} is already in use or not allowed on this computer")]
    PreviewPortUnavailable { port: u16, service: String },

    #[error("the preview start was stopped")]
    PreviewStartStopped,

    #[error("preview source path '{}' is unavailable: {reason}", path.display())]
    PreviewSourceUnavailable { path: PathBuf, reason: PreviewSourceUnavailableReason },

    #[error("access to '{path}' refused: inside the git directory")]
    GitDirectoryAccessRefused { path: String },

    #[error("access to '{path}' refused: not a regular file")]
    NonRegularFileAccessRefused { path: String },

    #[error("opening '{path}' refused: the file is executable")]
    ExecutableFileAccessRefused { path: String },

    #[error("access to '{path}' refused: the working tree entry changed after it was validated")]
    WorkdirFileReplaced { path: String },

    #[error("graph page cursor for snapshot '{snapshot_id}' is invalid: {detail}")]
    GraphCursorRejected { snapshot_id: String, detail: String },

    #[error("graph page cursor for snapshot '{snapshot_id}' expired; rerun without --cursor")]
    GraphCursorExpired { snapshot_id: String },

    #[error("job '{query_key}' sequence {sequence} was cancelled: {reason}")]
    JobCancelled { query_key: String, sequence: u32, reason: String, cause: JobCancellationCause },

    #[error("review analysis was cancelled")]
    ReviewAnalysisCancelled,

    #[error(
        "review analysis request is stale for pull request {pull_request_id}: requested head {requested_head_oid}, current head {current_head_oid}; head or order rules changed"
    )]
    ReviewAnalysisStale {
        pull_request_id: String,
        requested_head_oid: String,
        current_head_oid: String,
    },

    #[error("review analysis inventory has {actual} files; maximum is {maximum}")]
    ReviewAnalysisInventoryLimitExceeded { actual: usize, maximum: usize },

    #[error("job '{query_key}' sequence {sequence} is unknown to the scheduler")]
    JobNotFound { query_key: String, sequence: u32 },

    #[error("{state} is unavailable; owned by {owner}")]
    ProcessStateUnavailable { state: &'static str, owner: &'static str },

    #[error("scheduler saturated: {queued} queued jobs at capacity {capacity}")]
    SchedulerSaturated { queued: u32, capacity: u32 },

    #[error("job {query_key} waited {seconds}s for a scheduler slot and was abandoned")]
    JobQueueDeadlineExceeded { query_key: String, seconds: u64 },

    #[error("retired pin failures exceeded capacity {limit}; dropped {dropped}")]
    HistoryPinRetirementOverflow { limit: usize, dropped: usize },

    #[error("review precompute queue is at capacity {capacity}")]
    ReviewPrecomputeCapacityBusy { capacity: u32 },

    #[error("review precompute requires an active Tokio runtime")]
    ReviewPrecomputeRuntimeUnavailable,

    #[error("review precompute failed for pull request {pull_request_id} at {head_oid}: {source}")]
    ReviewPrecomputeFailed {
        pull_request_id: String,
        head_oid: String,
        #[source]
        source: Box<Error>,
    },

    #[error("Remote request capacity is busy; request was not started")]
    RemoteRequestCapacityBusy,

    #[error("view state for worktree {worktree_path:?} could not be recovered: {detail}")]
    ViewStateRecovery { worktree_path: PathBuf, detail: String },

    #[error("working file '{path}' changed on disk since it was opened for editing")]
    WorkingFileStale { path: String },

    #[error("working file '{path}' cannot be edited: {reason}")]
    WorkingFileUnsupported { path: String, reason: &'static str },

    #[error("working file '{path}' was written but not confirmed: {detail}")]
    WorkingFilePublished { path: String, detail: String },

    #[error("working file '{path}' {operation} failed: {detail}")]
    WorkingFile { operation: &'static str, path: String, detail: String },

    #[error("reset of '{branch_name}' to {target_oid} refused: {detail}")]
    ResetRefused { branch_name: String, target_oid: String, detail: String },

    #[error("upstream of '{branch_name}' to '{upstream_ref}' refused: {reason}")]
    BranchUpstreamRefused {
        branch_name: String,
        upstream_ref: String,
        reason: BranchUpstreamRejection,
    },

    #[error("rename of branch '{branch_name}' refused: {detail}")]
    BranchRenameRefused { branch_name: String, detail: String },

    #[error("fast-forward of branch '{branch_name}' refused: {detail}")]
    BranchFastForwardRefused { branch_name: String, detail: String },

    #[error("branch '{branch_name}' refused: {detail}")]
    BranchMutationRefused { branch_name: String, detail: String },

    #[error("bundle '{file}' refused: {detail}")]
    BundleRefused { file: String, detail: String },

    #[error("bundle fetch destination '{destination}' must stay under refs/remotes/bundle/")]
    BundleDestinationRefused { destination: String },

    #[error("the folder '{folder}' does not exist; create it or choose another destination")]
    CloneFolderMissing { folder: String },

    #[error("tag '{tag_name}' already exists")]
    TagExists { tag_name: String },

    #[error("reference '{ref_name}' is protected; pass the explicit flag to write it")]
    RefWriteProtected { ref_name: String },

    #[error("reference '{ref_name}' is not at the expected value {expected}")]
    RefOldValueMismatch { ref_name: String, expected: String, actual: Option<String> },

    #[error("tag '{tag_name}' target {target_oid} is invalid: {detail}")]
    TagTargetInvalid { tag_name: String, target_oid: String, detail: String },

    #[error("patch rejected: {detail}")]
    PatchRejected { detail: String },

    #[error("cannot revert file '{path}': {reason}")]
    RevertFileRefused { path: String, reason: RevertFileRefusal },

    #[error("patch path '{path}' refused: {detail}")]
    PatchPathRefused { path: String, detail: String },

    #[error("patch application conflicted in {paths:?}")]
    PatchConflict { paths: Vec<String> },

    #[error(
        "the following paths are ignored by one of your .gitignore files: {paths:?}; \
         use --force if you really want to stage them"
    )]
    StagePathIgnored { paths: Vec<String> },

    #[error("pathspec '{path}' did not match any files")]
    StagePathspecUnmatched { path: String },

    #[error("lock change for worktree '{worktree_path}' refused: {detail}")]
    WorktreeLockRefused { worktree_path: String, detail: String },

    #[error("'{worktree_path}' contains modified or untracked files, use --force to delete it")]
    WorktreeRemoveDirty { worktree_path: String },

    #[error(
        "'{worktree_path}' contains {modified} modified and {untracked} untracked paths, use --force to delete it"
    )]
    WorktreeRemoveDirtyCounts { worktree_path: String, modified: usize, untracked: usize },

    #[error("'{worktree_path}' contains {count} ignored paths")]
    WorktreeRemoveIgnored { worktree_path: String, count: usize },

    #[error("'{worktree_path}' is not a working tree")]
    WorktreeNotAWorkingTree { worktree_path: String },

    #[error("'{worktree_path}' is locked; use 'worktree remove -f -f' or unlock it first")]
    WorktreeRemoveLocked { worktree_path: String },

    #[error("'{worktree_path}' is a symlink and cannot be removed as a worktree")]
    WorktreeRemoveSymlink { worktree_path: String },

    #[error("'{worktree_path}' holds another worktree at '{nested_path}'; remove that one first")]
    WorktreeRemoveNested { worktree_path: String, nested_path: String },

    #[error("worktree was removed, but staged directory remains at {staging_path}: {detail}")]
    WorktreeStagedDeletionFailed {
        staging_path: PathBuf,
        detail: String,
        cause: StagedDeletionCause,
    },

    #[error("branch '{branch_name}' is already checked out in worktree '{worktree_path}'")]
    WorktreeBranchCheckedOut { branch_name: String, worktree_path: String },

    #[error("{}", registered_worktree_message(operation, *state, worktree_path, branch_name.as_deref(), head_oid.as_deref()))]
    WorktreePathRegistered {
        operation: &'static str,
        state: WorktreePathState,
        worktree_path: String,
        branch_name: Option<String>,
        head_oid: Option<String>,
    },

    #[error("revert of {commit_oid} refused: {detail}")]
    RevertRefused { commit_oid: String, detail: String },

    #[error("commit {commit_oid} is a merge but no -m option was given")]
    RevertMainlineRequired { commit_oid: String },

    #[error("revert of {commit_oid} conflicted in {paths:?}")]
    RevertConflict { commit_oid: String, paths: Vec<String> },

    #[error("commit {commit_oid} does not have parent {mainline_parent_index}")]
    RevertMainlineInvalid { commit_oid: String, mainline_parent_index: u32, parent_count: u32 },

    #[error("history edit of {commit_oid} refused: {detail}")]
    HistoryEditRefused { commit_oid: String, detail: String },

    #[error(
        "worktree '{worktree_path}' was removed, but branch '{branch_name}' could not be \
         deleted: {detail}"
    )]
    WorktreeRemovalPartiallySucceeded { worktree_path: String, branch_name: String, detail: String },

    #[error("{reason}")]
    ReviewAnchor { reason: ReviewAnchorRejection },

    #[error("suggestion not applied: {reason}")]
    SuggestionApply { reason: SuggestionApplyRejection },

    #[error("{reason}")]
    ReviewCapture { reason: ReviewCaptureRejection },

    #[error("{reason}")]
    ReviewRepository { reason: ReviewRepositoryRejection },

    #[error("{reason}")]
    LocalReviewRefused { reason: LocalReviewRefusal },

    #[error("{reason}")]
    PullRequestStart { reason: PullRequestStartRejection },

    #[error("the repository has no linked provider remote")]
    RepositoryProviderNotLinked,

    #[error("{table_source}: {reason}")]
    ReviewOrderRules { table_source: ReviewOrderRuleSource, reason: ReviewOrderRulesRejection },

    #[error("{reason}")]
    DependencyInsights { reason: DependencyInsightsRejection },

    #[error("{reason}")]
    Stack { reason: StackRejection },

    #[error("code index skipped blob: {reason}")]
    CodeIndexSkipped { reason: CodeIndexSkip },

    #[error("code embedding does not belong to the requested model")]
    CodeEmbeddingMismatch,

    #[error("structural region identity rejected: {reason}")]
    StructuralIdentity { reason: StructuralIdentityRejection },

    #[error(
        "checkout refresh failed for branch '{branch}' at '{path}' after refreshing {completed_paths:?}; later checkouts {untouched_paths:?} were untouched; failed checkout may have changed: {source}"
    )]
    StackCheckoutRefreshFailed {
        branch: String,
        path: String,
        completed_paths: Vec<String>,
        untouched_paths: Vec<String>,
        source: Box<Error>,
    },

    #[error("{reason}")]
    BranchHygiene { reason: BranchHygieneRejection },

    #[error("{reason}")]
    BranchRemoval { reason: Box<BranchRemovalRejection> },

    #[error("{reason}")]
    SavedPrView { reason: SavedPrViewRejection },

    #[error("{reason}")]
    RepositoryConfiguration { reason: RepositoryConfigurationRejection },

    #[error("submodule '{path}' url is unusable for {operation}: {reason}")]
    SubmoduleUrlUnusable { operation: &'static str, path: String, reason: SubmoduleUrlRefusal },

    #[error("subtree trailer in commit {commit_oid} is malformed: {reason}")]
    SubtreeTrailerMalformed { commit_oid: String, reason: SubtreeTrailerRejection },

    #[error("subtree {operation} at '{prefix}' refused: {reason}")]
    SubtreeMutationRefused {
        operation: &'static str,
        prefix: String,
        reason: SubtreeMutationRefusal,
    },

    #[error(
        "subtree '{prefix}' cannot be pushed because its recorded history already belongs to subtree '{owner_prefix}'; push '{owner_prefix}' instead, or add '{prefix}' again from its own repository"
    )]
    SubtreeUpstreamShared { prefix: String, owner_prefix: String },

    #[error("subtree pull at '{prefix}' conflicted in {}", render_conflict_paths(paths))]
    SubtreeMergeConflict { prefix: String, paths: Vec<String> },

    #[error("git ref '{git_ref}' did not resolve during {operation}")]
    GitRefNotFound { operation: &'static str, git_ref: String },

    #[error("submodule removal at '{path}' refused: {reason}")]
    SubmoduleRemovalRefused { path: String, reason: SubmoduleRemovalRefusal },

    #[error("{reason}")]
    StashMutationRefused { operation: &'static str, reason: StashMutationRefusal },

    #[error("{reason}")]
    SwitchMutationRefused {
        operation: &'static str,
        reason: SwitchMutationRefusal,
        context: Box<SwitchMutationContext>,
    },

    #[error(
        "subtree {operation} at '{prefix}' failed ({original}); rollback also failed: {rollback_detail}"
    )]
    SubtreeRollbackFailed {
        operation: &'static str,
        prefix: String,
        #[source]
        original: Box<Error>,
        rollback_detail: String,
    },

    #[error(
        "lease settlement '{operation}' preserved primary failure ({primary}) and cleanup failure ({cleanup})"
    )]
    LeaseSettlement {
        operation: &'static str,
        #[source]
        primary: Box<Error>,
        cleanup: Box<Error>,
    },

    #[error("operation failed ({primary}); cleanup also failed ({cleanup})")]
    PrimaryCleanup {
        #[source]
        primary: Box<Error>,
        cleanup: Box<Error>,
    },

    #[error(
        "{provider}: this organisation blocks OAuth apps; ask one of its owners to approve GitVane under third-party access, or connect with a personal access token"
    )]
    ProviderAppBlocked { provider: String },
}

impl Error {
    pub fn is_job_cancelled(&self) -> bool {
        match self {
            Self::JobCancelled { .. } => true,
            Self::RemoteCall { code, .. } => *code == JOB_CANCELLED_CODE,
            _ => false,
        }
    }

    pub const fn is_transient_read_failure(&self) -> bool {
        matches!(self, Self::GitContention { .. } | Self::RepositoryScopeBusy)
    }

    pub const fn is_repository_unavailable(&self) -> bool {
        matches!(
            self,
            Self::RepositoryNotFound { .. }
                | Self::RepositoryPathUnavailable { .. }
                | Self::PreviewSourceUnavailable {
                    reason: PreviewSourceUnavailableReason::PermissionDenied,
                    ..
                }
        )
    }

    pub const fn invalid_agent_run(site: InvalidRequestSite) -> Self {
        Self::AgentRun { reason: AgentRunError::InvalidRequest { site } }
    }

    pub fn with_dispatch_phase(self, phase: DispatchPhase) -> Self {
        match self {
            dispatch @ Self::Dispatch { .. } => dispatch,
            source => Self::Dispatch { phase, source: Box::new(source) },
        }
    }

    pub fn primary(&self) -> Option<&Error> {
        match self {
            Self::LeaseSettlement { primary, .. } | Self::PrimaryCleanup { primary, .. } => {
                Some(primary)
            }
            _ => None,
        }
    }

    pub fn cleanup(&self) -> Option<&Error> {
        match self {
            Self::LeaseSettlement { cleanup, .. } | Self::PrimaryCleanup { cleanup, .. } => {
                Some(cleanup)
            }
            _ => None,
        }
    }

    pub fn with_cleanup(self, cleanup: Error) -> Self {
        Self::PrimaryCleanup { primary: Box::new(self), cleanup: Box::new(cleanup) }
    }

    pub fn root_cause(&self) -> &Error {
        match self {
            Self::PrimaryCleanup { primary, .. } | Self::DiscardInterrupted { primary, .. } => {
                primary.root_cause()
            }
            _ => self,
        }
    }
}

pub type Result<T> = core::result::Result<T, Error>;

pub trait AsError {
    fn as_error(&self) -> Option<&Error>;
}

impl AsError for Error {
    fn as_error(&self) -> Option<&Error> {
        Some(self)
    }
}

mod lease;
pub use lease::{LeaseError, LeaseResult};

mod ssh_tunnel;
pub use ssh_tunnel::SshTunnelError;

mod daemon_artifact;
pub use daemon_artifact::{
    DaemonArtifactError, DaemonArtifactProtocolMismatch, DaemonArtifactSearch,
    RESOURCE_DIRECTORY_ENV, ResourceDirectorySource, ResourceDirectoryUnresolved, ResourceLocation,
    SearchedDirectory,
};

mod daemon_bootstrap;
pub use daemon_bootstrap::{DAEMON_BOOTSTRAP_REFUSAL_MARKER, DaemonBootstrapError};

mod remote_connect;
pub use remote_connect::{
    AppArmorCause, RemoteConnectDiagnostics, RemoteConnectError, RemoteConnectPhase,
};

mod ssh_config;
pub use ssh_config::SshConfigError;

mod stderr_tail;
pub use stderr_tail::StderrTail;

mod ssh_directory;
pub use ssh_directory::SshDirectoryError;

mod ssh_host_specs;
pub use ssh_host_specs::SshHostSpecsError;

mod worker;
pub use worker::{
    AGENT_LEASE_ADVISORY_OPERATION, WorkerError, WorkerProcessWaitError, WorkerResult,
};

mod agent_lease;
pub use agent_lease::AgentLeaseAdvisoryError;

mod user_message;
pub use user_message::MessageAudience;

mod code;
pub use code::{
    BACKGROUND_RESERVE_CODE, ERROR_CODES, ErrorClass, JOB_CANCELLED_CODE, JOB_SUPERSEDED_CODE,
    PEER_DATABASE_NEWER_CODE, PROVIDER_FAILURE_CODE, PROVIDER_NOT_FOUND_CODE,
    PROVIDER_NOT_FOUND_STATUS, PROVIDER_RESPONSE_FAILURE_CODE, PUSH_NAME_MISMATCH_CODE,
    PUSH_REJECTED_CODE, RATE_LIMITED_CODE, REMOTE_PROTOCOL_VERSION_MISMATCH_CODE,
    SECONDARY_RATE_LIMITED_CODE, canonical_error_code, error_class_for_code,
    is_repository_unavailable_code,
};

mod relay_watch;
pub use relay_watch::RelayWatchError;
mod password_manager;
pub use password_manager::PasswordManagerError;
mod relay_space;
pub use relay_space::{RelayRefusal, RelaySpaceError};

impl Error {
    pub fn needs_worktree_prune(&self) -> bool {
        match self {
            Self::WorktreePathRegistered { state, .. } => *state == WorktreePathState::Missing,
            Self::MergeCleanupValidation { check, .. }
            | Self::MergeCleanupRecovery { check, .. }
            | Self::MergeCleanupQuarantinedEntry { check, .. } => check.is_retried_by_prune(),
            _ => false,
        }
    }
}
