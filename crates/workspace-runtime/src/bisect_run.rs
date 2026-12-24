use std::path::Path;

use shared_errors::{AgentRunError, BisectRejection, Error};
use shared_types::bisect::BisectVerdict;
use shared_types::{LocalCheckDefinition, LocalCheckResult, LocalCheckStatus};

use crate::flow_execution::FlowProgress;
use crate::local_checks::{LocalCheckGuest, WorktreeDirectoryIdentity, execute_in_worktree};

pub const BISECT_RUN_CHECK_NAME: &str = "bisect-run";
const BISECT_RUN_PROGRAM: &str = "sh";
const BISECT_RUN_SCRIPT_OPTION: &str = "-c";
const SKIP_EXIT_CODE: i32 = 125;
const LAST_BAD_EXIT_CODE: i32 = 124;
const COMMAND_NOT_RUNNABLE_CODES: [i32; 2] = [126, 127];
const STEP_OPERATION: &str = "bisect_run_step";
const PROGRAM_UNAVAILABLE: &str = "the run guest has no shell program";

#[derive(Debug)]
pub enum BisectRunAdmission {
    Admitted,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BisectRunStop {
    CommandNotRunnable { exit_code: i32 },
    ExitCode { exit_code: i32 },
    Signal { signal: i32 },
    TimedOut,
    StartFailed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum BisectRunClassification {
    Mark(BisectVerdict),
    Stop(BisectRunStop),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BisectRunOutcome {
    pub classification: BisectRunClassification,
    pub output_excerpt: String,
}

#[derive(Debug)]
pub enum BisectRunStepResult {
    Paused,
    Cancelled,
    Ran(BisectRunOutcome),
}

fn run_unconfirmed() -> Error {
    Error::Bisect { reason: BisectRejection::RunUnconfirmed }
}

pub fn admit_run_commit(
    guest: &dyn LocalCheckGuest,
    repository_path: &str,
    commit_oid: &str,
) -> Result<BisectRunAdmission, Error> {
    match guest.admit_commit(repository_path, commit_oid) {
        Ok(()) => Ok(BisectRunAdmission::Admitted),
        Err(Error::AgentRun { reason: AgentRunError::ForkConfirmationRequired { .. } }) => {
            Ok(BisectRunAdmission::Paused)
        }
        Err(error) => Err(error),
    }
}

pub async fn step(
    guest: &dyn LocalCheckGuest,
    repository_path: &str,
    worktree_path: &str,
    current_commit_oid: &str,
    command: &str,
    timeout_secs: u64,
    progress: Option<&dyn FlowProgress>,
) -> Result<BisectRunStepResult, Error> {
    if let BisectRunAdmission::Paused =
        admit_run_commit(guest, repository_path, current_commit_oid)?
    {
        return Ok(BisectRunStepResult::Paused);
    }
    let definition = LocalCheckDefinition {
        name: BISECT_RUN_CHECK_NAME.to_owned(),
        program: BISECT_RUN_PROGRAM.to_owned(),
        args: vec![BISECT_RUN_SCRIPT_OPTION.to_owned(), command.to_owned()],
        timeout_secs,
    };
    store::validate_local_check_definition(&definition)?;
    let program = guest
        .program_path(BISECT_RUN_PROGRAM)
        .ok_or_else(|| Error::Validation { reason: PROGRAM_UNAVAILABLE.to_owned() })?;
    let path = Path::new(worktree_path);
    let common = git_engine::repository_identity(repository_path)?;
    let identity =
        WorktreeDirectoryIdentity::capture(path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                Error::RepositoryPathUnavailable { path: path.to_path_buf() }
            }
            _ => Error::Repo {
                operation: STEP_OPERATION,
                path: Some(path.to_path_buf()),
                detail: error.to_string(),
            },
        })?;
    let (result, safe) =
        execute_in_worktree(&definition, program, guest, path, &common, identity, progress).await;
    if !safe {
        return Err(run_unconfirmed());
    }
    let result = match result {
        Ok(result) => result,
        Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged }) => {
            return Ok(BisectRunStepResult::Cancelled);
        }
        Err(_) => return Err(run_unconfirmed()),
    };
    let LocalCheckResult { status, output_excerpt, .. } = result;
    Ok(BisectRunStepResult::Ran(BisectRunOutcome {
        classification: classify(status),
        output_excerpt: shared_types::text_safety::sanitize(&output_excerpt),
    }))
}

fn classify(status: LocalCheckStatus) -> BisectRunClassification {
    match status {
        LocalCheckStatus::Passed => BisectRunClassification::Mark(BisectVerdict::Good),
        LocalCheckStatus::Failed { exit_code } if exit_code == SKIP_EXIT_CODE => {
            BisectRunClassification::Mark(BisectVerdict::Skip)
        }
        LocalCheckStatus::Failed { exit_code } if (1..=LAST_BAD_EXIT_CODE).contains(&exit_code) => {
            BisectRunClassification::Mark(BisectVerdict::Bad)
        }
        LocalCheckStatus::Failed { exit_code } if exit_code < 0 => {
            BisectRunClassification::Stop(BisectRunStop::Signal { signal: -exit_code })
        }
        LocalCheckStatus::Failed { exit_code }
            if COMMAND_NOT_RUNNABLE_CODES.contains(&exit_code) =>
        {
            BisectRunClassification::Stop(BisectRunStop::CommandNotRunnable { exit_code })
        }
        LocalCheckStatus::Failed { exit_code } => {
            BisectRunClassification::Stop(BisectRunStop::ExitCode { exit_code })
        }
        LocalCheckStatus::TimedOut => BisectRunClassification::Stop(BisectRunStop::TimedOut),
        LocalCheckStatus::LaunchFailed { reason } => {
            BisectRunClassification::Stop(BisectRunStop::StartFailed { reason })
        }
        LocalCheckStatus::TeardownFailed { .. } | LocalCheckStatus::Unavailable { .. } => {
            BisectRunClassification::Stop(BisectRunStop::StartFailed { reason: status_reason() })
        }
    }
}

fn status_reason() -> String {
    "the run worktree could not confirm the command outcome".to_owned()
}
