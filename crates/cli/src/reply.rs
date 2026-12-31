use crate::interrupted::Reach;
use crate::views;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use gitvane_core::remote_connections::remote_code;
use gitvane_core::review_drafts::{REVIEW_DRAFT_BASE_UNFETCHED, REVIEW_DRAFT_STALE_UNDECIDED};
use serde::Serialize;
use shared_errors::{
    AgentRunError, AiHelpRefusal, AsError, BisectRejection, BranchIntegrationRejection,
    CONFLICT_MARKERS_CODE, CredentialStoreUnavailableReason, DiscardRejection, Error, ErrorClass,
    IndexMark, MicroVmRefusal, ModelKeyRefusal, RemoteCloneRefusal, StackRejection,
    StashMutationRefusal, SwitchMutationRefusal, UndoRejection,
};
use shared_types::ipc_refusal::{
    IpcBisectRefusal, IpcBranchIntegrationRefusal, IpcRefusal, refusal,
};
use shared_types::remote_clone::CloneFailure;
use shared_types::remote_protocol::{RpcErrorResponse, RpcFailure, RpcFailureCode};
use std::error::Error as StdError;

pub const SCHEMA_VERSION: u32 = 1;
pub const EXIT_SUCCESS: u8 = 0;
pub const EXIT_INTERNAL: u8 = 11;
pub const EXIT_INVALID_INPUT: u8 = 2;
pub const EXIT_NOT_FOUND: u8 = 3;
pub const EXIT_REFUSED: u8 = 4;
pub const EXIT_CONFLICT: u8 = 5;
pub const EXIT_BUSY: u8 = 6;
pub const EXIT_CREDENTIAL: u8 = 7;
pub const EXIT_TRANSPORT: u8 = 8;
pub const EXIT_UNAVAILABLE: u8 = 9;
pub const EXIT_PARTIAL_BUSY: u8 = 10;
pub const EXIT_GIT_PATHSPEC_UNMATCHED: u8 = 128;
pub const EXIT_GIT_MAINLINE_REQUIRED: u8 = 128;
pub const EXIT_GIT_NOT_ANCESTOR: u8 = 1;
pub const EXIT_GIT_CONFIG_UNSET: u8 = 1;
const SERIALIZE_OPERATION: &str = "cli_json_serialize";
const RESULT_MISMATCH_OPERATION: &str = "cli_result_mismatch";
const CLAP_CONTEXT_OPERATION: &str = "cli_clap_error_context";
const CLAP_ERROR_PREFIX: &str = "error: ";
const MISSING_REQUIRED_ARGUMENTS: &str = "missing required arguments";
const MISSING_REQUIRED_ARGUMENT_CONTEXT: &str = "missing required arguments have no names";
const REMOTE_GIT_OPERATION: &str = "remote_git";
const TRUNCATED_GIT_STDOUT_MARKER: &str = "[git stdout truncated: bytes omitted]";
const TRUNCATED_GIT_STDERR_MARKER: &str = "[git stderr truncated: bytes omitted]";
pub(crate) const INCOMPLETE_CODE: &str = "incomplete_outcome";
const INCOMPLETE_MESSAGE: &str = "command did not complete";
const LIVE_CLEANUP_FAILED: &str = "live controller cleanup failed";
const REVISION_FILE_NOT_FOUND_CODE: &str = "revision_file_not_found";
const CLONE_FAILURE_CODE: &str = "remote_clone";
const CONFLICT_MARKERS_NEXT_STEPS: &str = "; `--keep-markers` goes on with them";
const REBASE_CONFLICT_CODE: &str = "rebase_conflict";
const REBASE_CONFLICT_NEXT_STEPS: &str = "; next: gv conflicts list, gv conflicts resolve, \
    then gv rebase continue, skip or abort";
const AGENT_RUN_CHOICE_CODES: &[&str] =
    &["agent_run_choice_required", "agent_run_runs_not_allowed"];
const AGENT_RUN_CHOICE_NEXT_STEPS: &str =
    "; next: gv repo settings set agents.runs <not-allowed|this-computer|microvm>";
const AGENT_RUN_FORK_CONFIRMATION_CODE: &str = "agent_run_fork_confirmation_required";
const AGENT_RUN_FORK_CONFIRMATION_NEXT_STEPS: &str = "; next: gv repo confirm-fork <commit>";
const MODEL_KEY_NOT_CHOSEN_NEXT_STEPS: &str = "; next: gv account model list, then gv account \
    model automatic <account-id> <subscription-first|subscription-only|api-key-first>";
const FILES_IN_THE_WAY_NEXT_STEPS: &str = "; next: gv stash save [--include-untracked]; gv switch \
    also takes --stash, --carry or --return, and --include-untracked";
const SIGN_IN_SET_ASIDE_NEXT_STEPS: &str =
    "next: gv account set-aside-sign-ins, then sign in again";
const CLONE_CHECKOUT_MESSAGE: &str =
    "the repository was cloned, but its files could not be checked out; retry the checkout in";
const CLONE_CANCELLED_MESSAGE: &str = "local clone was cancelled";

pub fn settle_live<T>(
    outcome: Result<T, Failure>,
    cleanup: Result<(), Failure>,
) -> Result<(T, Option<String>), Failure> {
    match (outcome, cleanup) {
        (Ok(value), Ok(())) => Ok((value, None)),
        (Ok(value), Err(cleanup)) => {
            Ok((value, Some(format!("{LIVE_CLEANUP_FAILED}: {}", cleanup.message()))))
        }
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => Err(Failure::Settlement {
            primary: Box::new(primary),
            cleanup: Box::new(Error::Ipc { detail: cleanup.message() }),
        }),
    }
}

fn with_next_steps(code: &str, message: String) -> String {
    if code == REBASE_CONFLICT_CODE {
        format!("{message}{REBASE_CONFLICT_NEXT_STEPS}")
    } else if AGENT_RUN_CHOICE_CODES.contains(&code) {
        format!("{message}{AGENT_RUN_CHOICE_NEXT_STEPS}")
    } else if code == AGENT_RUN_FORK_CONFIRMATION_CODE {
        format!("{message}{AGENT_RUN_FORK_CONFIRMATION_NEXT_STEPS}")
    } else if code == CONFLICT_MARKERS_CODE {
        format!("{message}{CONFLICT_MARKERS_NEXT_STEPS}")
    } else {
        message
    }
}

pub fn with_files_in_the_way_hint(failure: Failure) -> Failure {
    match failure {
        Failure::Remote { code, class, message } => Failure::Remote {
            code,
            class,
            message: format!("{message}{FILES_IN_THE_WAY_NEXT_STEPS}"),
        },
        other => other,
    }
}

const REWORD_NEXT_STEPS: &str = "; run `gv rebase continue --message <text>`";
const UNMARK_NEXT_STEPS: &str = "; `gv stash unmark <file>...` clears the mark";
const CONFLICTS_NEXT_STEPS: &str = ", or run `gv conflicts list` to see them all";
const BISECT_NEXT_STEPS: &str = "; use gv bisect start, or mark each commit of this one with gv \
     bisect good or gv bisect bad";
const CHECKED_OUT_NEXT_STEPS: &str =
    ": run gv reset <branch> <rev> --mode hard --expected-oid <current tip>";
const MODEL_LOGIN_NEXT_STEPS: &str =
    ", or run gv account model login --virtual-machine <account-id>";
const FETCH_NEXT_STEPS: &str = "; run `gv fetch`";
const UNSHALLOW_NEXT_STEPS: &str = "; run `gv fetch --unshallow`";
const SEND_ON_FILE_NEXT_STEPS: &str = "; with gv: --on-file <comment-id>";
const RECONCILE_NEXT_STEPS: &str = "; run `gv fetch`, then `gv review draft reconcile`";
const ENQUEUE_NEXT_STEPS: &str = "; `gv pr enqueue` adds it back";
const PRUNE_NEXT_STEPS: &str = "; run gv worktree prune, after gv worktree unlock if it is locked";
const REGRANT_NEXT_STEPS: &str = "; run `gv repo grant regrant <path>` to grant access";
const AI_HELP_OFF_NEXT_STEPS: &str = "; configure it with gv ai set";
const AI_HELP_CONSENT_NEXT_STEPS: &str = "; run gv ai consent <repository>";

pub(crate) fn stack_next_steps(reason: &StackRejection) -> String {
    match reason {
        StackRejection::LandTrunkUnavailable { .. }
        | StackRejection::LandLayerNotOnTrunk { .. } => FETCH_NEXT_STEPS.to_owned(),
        StackRejection::LandLayerCarriesLower { stack_id, .. } => format!(
            "; run `gv stack restack {stack_id}`, `gv stack submit-preview {stack_id}`, \
             `gv stack submit`, then `gv stack land-preview {stack_id}`"
        ),
        StackRejection::RestackTrunkBehind { branch_name, .. } => {
            format!("; run `gv stack update <stack> --mark-merged {branch_name}`")
        }
        StackRejection::LandQueueRemoved { .. } => ENQUEUE_NEXT_STEPS.to_owned(),
        _ => String::new(),
    }
}

fn remote_next_steps(code: &str, refused: Option<&IpcRefusal>) -> &'static str {
    match (code, refused) {
        ("rebase_conflict" | "merge_conflict", _) => CONFLICTS_NEXT_STEPS,
        ("history_not_here", _) => UNSHALLOW_NEXT_STEPS,
        ("repository_identity_changed", _) => REGRANT_NEXT_STEPS,
        ("agent_run_subscription_refresh_failed" | "agent_run_vm_sign_in_required", _) => {
            MODEL_LOGIN_NEXT_STEPS
        }
        ("ai_help_consent_required", _) => AI_HELP_CONSENT_NEXT_STEPS,
        (_, Some(IpcRefusal::Bisect { reason: IpcBisectRefusal::RunRequiresOwnWorktree })) => {
            BISECT_NEXT_STEPS
        }
        (
            _,
            Some(IpcRefusal::BranchIntegration {
                reason: IpcBranchIntegrationRefusal::CheckedOutElsewhere,
            }),
        ) => CHECKED_OUT_NEXT_STEPS,
        _ => "",
    }
}

fn with_error_hint(error: &Error, message: String) -> String {
    match error {
        Error::ModelKeyRefused { reason: ModelKeyRefusal::NotChosen } => {
            format!("{message}{MODEL_KEY_NOT_CHOSEN_NEXT_STEPS}")
        }
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::FilesInTheWay { ignored, .. },
            ..
        } if !ignored.is_empty() => message,
        Error::SwitchMutationRefused {
            reason:
                SwitchMutationRefusal::FilesInTheWay { .. }
                | SwitchMutationRefusal::UntrackedConsentRequired { .. },
            ..
        } => format!("{message}{FILES_IN_THE_WAY_NEXT_STEPS}"),
        Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::Unopenable,
        } => format!("{message}{}", sign_in_file_hint()),
        Error::RebaseConflict { .. } | Error::MergeConflict { .. } => {
            format!("{message}{CONFLICTS_NEXT_STEPS}")
        }
        Error::Git { detail, .. } if detail == git_engine::REBASE_MESSAGE_REQUIRED => {
            format!("{message}{REWORD_NEXT_STEPS}")
        }
        Error::StashMutationRefused {
            reason: StashMutationRefusal::MarkedFilesChanged { mark, .. },
            ..
        } if *mark != IndexMark::SparseCheckout => format!("{message}{UNMARK_NEXT_STEPS}"),
        Error::RepositoryIdentityChanged { path } => {
            format!("{message}; run `gv repo grant regrant {}` to grant access", path.display())
        }
        Error::DiscardInterrupted { id, .. } => {
            format!("{message}; `gv discard restore {id}` brings it back")
        }
        Error::Undo { reason: UndoRejection::DeletedWithoutUndo { branch, tip } } => {
            format!(
                "{message}; in this repository `gv branch create {branch} --start {tip}` restores it"
            )
        }
        Error::Discard { reason: DiscardRejection::ForeignClone { id } } => {
            format!("{message}; `gv discard delete {id}` removes it")
        }
        Error::Bisect { reason: BisectRejection::RunRequiresOwnWorktree } => {
            format!("{message}{BISECT_NEXT_STEPS}")
        }
        Error::BranchIntegration {
            reason: BranchIntegrationRejection::CheckedOutElsewhere { .. },
        } => format!("{message}{CHECKED_OUT_NEXT_STEPS}"),
        Error::AgentRun {
            reason:
                AgentRunError::SubscriptionRefreshFailed | AgentRunError::VmSignInRequired { .. },
        } => {
            format!("{message}{MODEL_LOGIN_NEXT_STEPS}")
        }
        Error::AiHelp { reason: AiHelpRefusal::Off } => {
            format!("{message}{AI_HELP_OFF_NEXT_STEPS}")
        }
        Error::AiHelp { reason: AiHelpRefusal::ConsentRequired } => {
            format!("{message}{AI_HELP_CONSENT_NEXT_STEPS}")
        }
        Error::HistoryNotHere => format!("{message}{UNSHALLOW_NEXT_STEPS}"),
        Error::Stack { reason } => format!("{message}{}", stack_next_steps(reason)),
        Error::BranchNotPushed { remote, branch } => {
            format!("{message}; run `gv push {remote} {branch}`")
        }
        Error::Validation { reason } if reason.starts_with(REVIEW_DRAFT_STALE_UNDECIDED) => {
            format!("{message}{SEND_ON_FILE_NEXT_STEPS}")
        }
        Error::Validation { reason } if reason.contains(REVIEW_DRAFT_BASE_UNFETCHED) => {
            format!("{message}{RECONCILE_NEXT_STEPS}")
        }
        Error::ProviderSignOnRequired { url: Some(url), .. } => format!("{message}; open {url}"),
        error if error.needs_worktree_prune() => format!("{message}{PRUNE_NEXT_STEPS}"),
        _ => message,
    }
}

pub(crate) fn sign_in_file_hint() -> String {
    match providers::credential_store::sign_in_file_path() {
        Ok(path) => format!("; file: {}; {SIGN_IN_SET_ASIDE_NEXT_STEPS}", path.display()),
        Err(cause) => format!("; {SIGN_IN_SET_ASIDE_NEXT_STEPS} ({cause})"),
    }
}

pub fn exit_code(class: ErrorClass) -> u8 {
    match class {
        ErrorClass::Internal => EXIT_INTERNAL,
        ErrorClass::InvalidInput => EXIT_INVALID_INPUT,
        ErrorClass::NotFound => EXIT_NOT_FOUND,
        ErrorClass::Refused => EXIT_REFUSED,
        ErrorClass::Conflict => EXIT_CONFLICT,
        ErrorClass::Busy => EXIT_BUSY,
        ErrorClass::Credential => EXIT_CREDENTIAL,
        ErrorClass::Transport => EXIT_TRANSPORT,
        ErrorClass::Unavailable => EXIT_UNAVAILABLE,
    }
}

#[derive(Debug)]
pub enum Failure {
    Local(Error),
    LocalWithWarning { error: Box<Error>, warning: String },
    GitProcess { error: Box<Error>, exit_code: u8, stdout: String, stderr: String },
    Remote { code: &'static str, class: ErrorClass, message: String },
    Host { code: String, class: ErrorClass, message: String },
    Settlement { primary: Box<Failure>, cleanup: Box<Error> },
    PushUpstream { source: Box<Failure> },
    PartialActions { source: Box<Failure>, actions: String },
    MicroVmRefused { source: Box<Failure>, refusal: MicroVmRefusal },
    Clone { failure: CloneFailure, detail: Option<String> },
    CloneCheckout { destination: String, detail: Option<String> },
    CloneCancelled,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match &error {
            Error::GitExit { exit_code, stdout, stderr, .. } => Self::GitProcess {
                exit_code: *exit_code,
                stdout: stdout.clone(),
                stderr: stderr.clone(),
                error: Box::new(error),
            },
            _ => Self::Local(error),
        }
    }
}

impl From<&Error> for Failure {
    fn from(error: &Error) -> Self {
        let message = with_error_hint(error, error.to_string());
        Self::Remote { code: error.code(), class: error.class(), message }
    }
}

impl AsError for Failure {
    fn as_error(&self) -> Option<&Error> {
        match self {
            Self::Local(error) => Some(error),
            Self::LocalWithWarning { error, .. } | Self::GitProcess { error, .. } => Some(error),
            Self::Settlement { primary, .. } => primary.as_error(),
            Self::PushUpstream { source }
            | Self::PartialActions { source, .. }
            | Self::MicroVmRefused { source, .. } => source.as_error(),
            Self::Remote { .. }
            | Self::Host { .. }
            | Self::Clone { .. }
            | Self::CloneCheckout { .. }
            | Self::CloneCancelled => None,
        }
    }
}

fn clap_context_error(detail: &str) -> Error {
    Error::Repo { operation: CLAP_CONTEXT_OPERATION, path: None, detail: detail.to_owned() }
}

impl Failure {
    pub fn from_clap(error: &clap::Error) -> Result<Self, Error> {
        let reason = if error.kind() == ErrorKind::ValueValidation {
            let Some(ContextValue::String(argument)) = error.get(ContextKind::InvalidArg) else {
                return Err(clap_context_error("value validation has no argument name"));
            };
            let source = StdError::source(error)
                .ok_or_else(|| clap_context_error("value validation has no parser error"))?;
            let message = match source.downcast_ref::<Error>().and_then(Error::validation_reason) {
                Some(reason) => reason.to_owned(),
                None => source.to_string(),
            };
            format!("{argument}: {}", message.split_whitespace().collect::<Vec<_>>().join(" "))
        } else if error.kind() == ErrorKind::MissingRequiredArgument {
            let arguments = match error.get(ContextKind::InvalidArg) {
                Some(ContextValue::Strings(arguments)) if !arguments.is_empty() => arguments,
                _ => return Err(clap_context_error(MISSING_REQUIRED_ARGUMENT_CONTEXT)),
            };
            format!("{MISSING_REQUIRED_ARGUMENTS}: {}", arguments.join(", "))
        } else {
            let rendered = error.to_string();
            let first_line = rendered
                .lines()
                .next()
                .ok_or_else(|| clap_context_error("clap error has no message"))?;
            first_line.trim_start_matches(CLAP_ERROR_PREFIX).to_owned()
        };
        Ok(Self::Local(Error::Validation { reason }))
    }

    pub fn into_error(self) -> Error {
        match self {
            Self::Local(error) => error,
            Self::LocalWithWarning { error, .. } | Self::GitProcess { error, .. } => *error,
            Self::Remote { code, class, message } => Error::RemoteCall { code, class, message },
            other => Error::Ipc { detail: other.message() },
        }
    }

    pub fn code(&self) -> &str {
        match self {
            Self::Local(error) => error.code(),
            Self::LocalWithWarning { error, .. } => error.code(),
            Self::GitProcess { error, .. } => error.code(),
            Self::Remote { code, .. } => code,
            Self::Host { code, .. } => code,
            Self::Settlement { primary, .. } => primary.code(),
            Self::PushUpstream { source } => source.code(),
            Self::PartialActions { source, .. } => source.code(),
            Self::MicroVmRefused { source, .. } => source.code(),
            Self::Clone { failure: CloneFailure::DestinationRefused, .. } => {
                Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination }.code()
            }
            Self::Clone { .. } | Self::CloneCheckout { .. } | Self::CloneCancelled => {
                CLONE_FAILURE_CODE
            }
        }
    }

    pub fn class(&self) -> ErrorClass {
        match self {
            Self::Local(error) => error.class(),
            Self::LocalWithWarning { error, .. } => error.class(),
            Self::GitProcess { error, .. } => error.class(),
            Self::Remote { class, .. } => *class,
            Self::Host { class, .. } => *class,
            Self::Settlement { primary, .. } => primary.class(),
            Self::PushUpstream { source } => source.class(),
            Self::PartialActions { source, .. } => source.class(),
            Self::MicroVmRefused { source, .. } => source.class(),
            Self::Clone { failure, .. } => match failure {
                CloneFailure::DestinationRefused | CloneFailure::DaemonRefused => {
                    ErrorClass::Refused
                }
                CloneFailure::DestinationConflict => ErrorClass::Conflict,
                CloneFailure::AuthenticationRejected | CloneFailure::HostKeyUntrusted => {
                    ErrorClass::Credential
                }
                CloneFailure::HostUnreachable | CloneFailure::LocalNetworkUnreachable => {
                    ErrorClass::Transport
                }
                CloneFailure::GitFailed => ErrorClass::Internal,
            },
            Self::CloneCheckout { .. } => ErrorClass::Internal,
            Self::CloneCancelled => ErrorClass::Refused,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Local(error) => {
                with_error_hint(error, with_next_steps(error.code(), error.to_string()))
            }
            Self::LocalWithWarning { error, .. } => {
                with_error_hint(error, with_next_steps(error.code(), error.to_string()))
            }
            Self::GitProcess { error, .. } => error.to_string(),
            Self::Remote { code, message, .. } => with_next_steps(code, message.clone()),
            Self::Host { code, message, .. } => with_next_steps(code, message.clone()),
            Self::Settlement { primary, cleanup } => {
                format!("{}; cleanup failed: {cleanup}", primary.message())
            }
            Self::PushUpstream { source } => {
                format!("push completed; upstream setup failed: {}", source.message())
            }
            Self::PartialActions { source, actions } => {
                format!("{}; applied actions:\n{actions}", source.message())
            }
            Self::MicroVmRefused { source, .. } => source.message(),
            Self::Clone { failure, detail } => match detail {
                Some(detail) => format!("local clone {failure:?}: {detail}"),
                None => format!("local clone {failure:?}"),
            },
            Self::CloneCheckout { destination, detail } => match detail {
                Some(detail) => format!("{CLONE_CHECKOUT_MESSAGE} {destination}: {detail}"),
                None => format!("{CLONE_CHECKOUT_MESSAGE} {destination}"),
            },
            Self::CloneCancelled => CLONE_CANCELLED_MESSAGE.to_owned(),
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Local(Error::RevisionFileNotFound { .. }) => EXIT_REFUSED,
            Self::Remote { code: REVISION_FILE_NOT_FOUND_CODE, .. } => EXIT_REFUSED,
            Self::Host { code, .. } if code == REVISION_FILE_NOT_FOUND_CODE => EXIT_REFUSED,
            Self::Local(Error::StagePathspecUnmatched { .. }) => EXIT_GIT_PATHSPEC_UNMATCHED,
            Self::LocalWithWarning { error, .. }
                if matches!(error.as_ref(), Error::StagePathspecUnmatched { .. }) =>
            {
                EXIT_GIT_PATHSPEC_UNMATCHED
            }
            Self::GitProcess { error, .. } => exit_code(error.class()),
            Self::Settlement { primary, .. } => primary.exit_code(),
            Self::PushUpstream { source } => source.exit_code(),
            Self::PartialActions { source, .. } => source.exit_code(),
            Self::MicroVmRefused { source, .. } => source.exit_code(),
            Self::Local(
                Error::RevertMainlineRequired { .. } | Error::RevertMainlineInvalid { .. },
            )
            | Self::Remote {
                code: "revert_mainline_required" | "revert_mainline_invalid", ..
            } => EXIT_GIT_MAINLINE_REQUIRED,
            _ => exit_code(self.class()),
        }
    }

    pub fn warning(&self) -> Option<&str> {
        match self {
            Self::LocalWithWarning { warning, .. } => Some(warning),
            Self::GitProcess { .. } => None,
            Self::Local(_) | Self::Remote { .. } | Self::Host { .. } => None,
            Self::Settlement { primary, .. } => primary.warning(),
            Self::PushUpstream { source } => source.warning(),
            Self::PartialActions { source, .. } => source.warning(),
            Self::MicroVmRefused { source, .. } => source.warning(),
            Self::Clone { .. } | Self::CloneCheckout { .. } | Self::CloneCancelled => None,
        }
    }

    pub fn git_exit_code(&self) -> Option<u8> {
        match self {
            Self::GitProcess { exit_code, .. } => Some(*exit_code),
            Self::Settlement { primary, .. } => primary.git_exit_code(),
            Self::PushUpstream { source } => source.git_exit_code(),
            Self::PartialActions { source, .. } => source.git_exit_code(),
            Self::MicroVmRefused { source, .. } => source.git_exit_code(),
            _ => None,
        }
    }

    pub fn git_output(&self) -> Option<(&str, &str)> {
        match self {
            Self::GitProcess { stdout, stderr, .. } => Some((stdout, stderr)),
            Self::Settlement { primary, .. } => primary.git_output(),
            Self::PushUpstream { source } => source.git_output(),
            Self::PartialActions { source, .. } => source.git_output(),
            Self::MicroVmRefused { source, .. } => source.git_output(),
            _ => None,
        }
    }

    pub fn micro_vm_refusal(&self) -> Option<MicroVmRefusal> {
        match self {
            Self::Local(error) => micro_vm_refusal_of(error),
            Self::LocalWithWarning { error, .. } | Self::GitProcess { error, .. } => {
                micro_vm_refusal_of(error)
            }
            Self::MicroVmRefused { refusal, .. } => Some(*refusal),
            Self::Settlement { primary, .. } => primary.micro_vm_refusal(),
            Self::PushUpstream { source } | Self::PartialActions { source, .. } => {
                source.micro_vm_refusal()
            }
            Self::Remote { .. }
            | Self::Host { .. }
            | Self::Clone { .. }
            | Self::CloneCheckout { .. }
            | Self::CloneCancelled => None,
        }
    }

    pub fn from_rpc(failure: RpcErrorResponse) -> Self {
        let error = failure.error;
        let micro_vm_refusal =
            error.typed.as_deref().and_then(|typed| micro_vm_refusal_in(typed.refusal()));
        let remote = Self::from_rpc_failure(error);
        match micro_vm_refusal {
            Some(refusal) => Self::MicroVmRefused { source: Box::new(remote), refusal },
            None => remote,
        }
    }

    fn from_rpc_failure(error: RpcFailure) -> Self {
        if let Some(IpcRefusal::Undo {
            reason: shared_types::ipc_refusal::IpcUndoRefusal::NeedsConfirmation,
            remotes,
        }) = error.typed.as_deref().and_then(|typed| typed.refusal())
        {
            return Self::Local(Error::Undo {
                reason: shared_errors::UndoRejection::NeedsConfirmation {
                    remotes: remotes.clone(),
                },
            });
        }
        if let (RpcFailureCode::GitExit, Some(git_exit)) = (error.code, &error.git_exit) {
            return Self::from(Error::GitExit {
                operation: REMOTE_GIT_OPERATION,
                exit_code: git_exit.exit_code,
                stdout: mark_truncated_git_output(
                    git_exit.stdout.clone(),
                    git_exit.stdout_truncated,
                    TRUNCATED_GIT_STDOUT_MARKER,
                ),
                stderr: mark_truncated_git_output(
                    git_exit.stderr.clone(),
                    git_exit.stderr_truncated,
                    TRUNCATED_GIT_STDERR_MARKER,
                ),
            });
        }
        if let (RpcFailureCode::WorktreeOccupiedByAgent, Some(refusal)) = (error.code, &error.data)
        {
            return Self::Local(Error::WorktreeOccupiedByAgent {
                worktree_path: refusal.worktree.clone(),
                owner: refusal.owner.clone(),
                task_id: refusal.task_id.clone(),
            });
        }
        let refused = error.typed.as_deref().and_then(|typed| typed.refusal()).cloned();
        let (code, class) = match error.typed {
            Some(typed) => match (typed.code(), typed.class()) {
                (Ok(code), Ok(class)) => (code, class),
                _ => {
                    return Self::Local(Error::RemoteProtocol {
                        reason: shared_errors::RemoteProtocolRefusal::InvalidEnvelope,
                    });
                }
            },
            None => remote_code(error.code),
        };
        let next_steps = remote_next_steps(code, refused.as_ref());
        let message = format!("{}{next_steps}", error.message.as_str());
        Self::Remote { code, class, message }
    }

    pub fn settle<T>(
        outcome: Result<T, Failure>,
        released: Result<(), Error>,
    ) -> Result<T, Failure> {
        match (outcome, released) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(primary), Ok(())) => Err(primary),
            (Ok(_), Err(cleanup)) => Err(cleanup.into()),
            (Err(primary), Err(cleanup)) => {
                Err(Self::Settlement { primary: Box::new(primary), cleanup: Box::new(cleanup) })
            }
        }
    }
}

fn micro_vm_refusal_of(error: &Error) -> Option<MicroVmRefusal> {
    micro_vm_refusal_in(refusal(error).as_ref())
}

fn micro_vm_refusal_in(refusal: Option<&IpcRefusal>) -> Option<MicroVmRefusal> {
    match refusal {
        Some(IpcRefusal::AgentRun {
            reason: shared_types::ipc_refusal::IpcAgentRunRefusal::IsolationUnavailable,
            micro_vm_refusal,
        }) => *micro_vm_refusal,
        _ => None,
    }
}

fn mark_truncated_git_output(mut output: String, truncated: bool, marker: &str) -> String {
    if truncated {
        output.push('\n');
        output.push_str(marker);
        output.push('\n');
    }
    output
}

pub fn result_mismatch(command: &'static str) -> Failure {
    Failure::Local(Error::Repo {
        operation: RESULT_MISMATCH_OPERATION,
        path: None,
        detail: command.to_owned(),
    })
}

macro_rules! expect_read {
    ($result:expr, $variant:ident($binding:pat), $command:expr) => {
        let workspace_runtime::reads::ReadResult::$variant($binding) = $result else {
            return Err($crate::reply::result_mismatch($command));
        };
    };
}

macro_rules! expect_mutation {
    ($result:expr, $variant:ident($binding:pat), $command:expr) => {
        let workspace_runtime::mutations::MutationResult::$variant($binding) = $result else {
            return Err($crate::reply::result_mismatch($command));
        };
    };
}

macro_rules! expect_variant {
    ($result:expr, $pattern:pat, $command:expr) => {
        let $pattern = $result else {
            return Err($crate::reply::result_mismatch($command));
        };
    };
}

pub(crate) use {expect_mutation, expect_read, expect_variant};

#[derive(Serialize)]
pub struct OperationResult<T> {
    pub operation: &'static str,
    pub data: T,
}

#[derive(Debug)]
pub struct Output {
    pub command: &'static str,
    pub result: serde_json::Value,
    pub text: String,
    pub(crate) content_digest: Option<String>,
    pub(crate) warning: Option<String>,
    stderr: Option<String>,
    exit_class: Option<ErrorClass>,
    exit_status: Option<u8>,
    failure: Option<Failure>,
    pub raw_text: bool,
}

impl Output {
    pub fn new<T: Serialize>(
        command: &'static str,
        result: &T,
        text: String,
    ) -> Result<Self, Failure> {
        Ok(Self {
            command,
            result: to_value(result)?,
            text,
            content_digest: None,
            warning: None,
            stderr: None,
            exit_class: None,
            exit_status: None,
            failure: None,
            raw_text: false,
        })
    }

    pub fn with_exit_class(mut self, class: ErrorClass) -> Self {
        self.exit_class = Some(class);
        self
    }

    pub(crate) fn with_content_digest(mut self, digest: String) -> Self {
        self.content_digest = Some(digest);
        self
    }

    pub fn inherit_outcome(mut self, output: Self) -> Self {
        self.exit_class = output.exit_class;
        self.exit_status = output.exit_status;
        if let Some(failure) = output.failure {
            self = self.with_partial_failure(failure);
        }
        self
    }

    pub fn exit_code(&self) -> u8 {
        if let Some(status) = self.exit_status {
            return status;
        }
        if let Some(failure) = &self.failure {
            return failure.exit_code();
        }
        match self.exit_class {
            Some(class) => exit_code(class),
            None => EXIT_SUCCESS,
        }
    }

    pub fn is_error(&self) -> bool {
        self.exit_class.is_some() || self.failure.is_some()
    }

    pub fn with_partial_failure(mut self, failure: Failure) -> Self {
        self.stderr.get_or_insert_default().push_str(&views::error(&failure.message()));
        self.failure = Some(failure);
        self
    }

    pub fn with_exit_status(mut self, status: u8) -> Self {
        self.exit_status = Some(status);
        self
    }

    pub fn with_warning(mut self, warning: Option<String>) -> Self {
        self.warning = warning;
        self
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn with_stderr(mut self, stderr: String) -> Self {
        self.stderr = Some(stderr);
        self
    }

    pub fn stderr(&self) -> Option<&str> {
        self.stderr.as_deref()
    }
}

pub fn to_value<T: Serialize>(value: &T) -> Result<serde_json::Value, Failure> {
    serde_json::to_value(value).map_err(|error| Failure::Local(serialize_error(&error)))
}

fn serialize_error(error: &serde_json::Error) -> Error {
    Error::Repo { operation: SERIALIZE_OPERATION, path: None, detail: error.to_string() }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Reply {
    Success {
        schema_version: u32,
        command: &'static str,
        result: serde_json::Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        exit_code: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    #[serde(rename = "failure")]
    Incomplete {
        schema_version: u32,
        code: &'static str,
        class: &'static str,
        message: &'static str,
        command: &'static str,
        result: serde_json::Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    Failure {
        schema_version: u32,
        code: String,
        class: &'static str,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        micro_vm_refusal: Option<MicroVmRefusal>,
        #[serde(skip_serializing_if = "Option::is_none")]
        git_exit_code: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    #[serde(rename = "failure")]
    PartialFailure {
        schema_version: u32,
        code: String,
        class: &'static str,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        micro_vm_refusal: Option<MicroVmRefusal>,
        #[serde(skip_serializing_if = "Option::is_none")]
        git_exit_code: Option<u8>,
        command: &'static str,
        result: serde_json::Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
}

impl Reply {
    pub fn from_output(output: &Output) -> Self {
        if let Some(failure) = &output.failure {
            return Self::PartialFailure {
                schema_version: SCHEMA_VERSION,
                code: failure.code().to_owned(),
                class: failure.class().as_str(),
                message: failure.message(),
                micro_vm_refusal: failure.micro_vm_refusal(),
                git_exit_code: failure.git_exit_code(),
                command: output.command,
                result: output.result.clone(),
                warning: output.warning.clone(),
            };
        }
        match output.exit_class {
            Some(class) => Self::Incomplete {
                schema_version: SCHEMA_VERSION,
                code: INCOMPLETE_CODE,
                class: class.as_str(),
                message: INCOMPLETE_MESSAGE,
                command: output.command,
                result: output.result.clone(),
                warning: output.warning.clone(),
            },
            None => Self::Success {
                schema_version: SCHEMA_VERSION,
                command: output.command,
                result: output.result.clone(),
                exit_code: output.exit_status.filter(|status| *status != EXIT_SUCCESS),
                warning: output.warning.clone(),
            },
        }
    }

    pub fn failure(failure: &Failure) -> Self {
        Self::Failure {
            schema_version: SCHEMA_VERSION,
            code: failure.code().to_owned(),
            class: failure.class().as_str(),
            message: failure.message(),
            micro_vm_refusal: failure.micro_vm_refusal(),
            git_exit_code: failure.git_exit_code(),
            warning: failure.warning().map(str::to_owned),
        }
    }

    pub fn interrupted(reach: Reach) -> Self {
        Self::Incomplete {
            schema_version: SCHEMA_VERSION,
            code: INCOMPLETE_CODE,
            class: ErrorClass::Transport.as_str(),
            message: reach.message,
            command: reach.command,
            result: serde_json::Value::Null,
            warning: None,
        }
    }

    pub fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string(self).map_err(|error| serialize_error(&error))
    }
}
