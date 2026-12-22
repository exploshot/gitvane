use crate::GlobalArgs;
use crate::output::write_output;
use crate::reply::{EXIT_SUCCESS, Failure, Output, Reply, to_value};
use crate::target::Target;
use crate::views;
use agents::{ChildCaptureError, ChildCaptureOptions, capture_child};
use clap::Subcommand;
use serde::Serialize;
use serde_json::Value;
use shared_errors::Error;
use std::ffi::OsString;
use std::future::Future;
use std::process::Command;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use workspace_runtime::repository_lease_admin::{
    RepositoryLeaseState, RepositoryLeaseView, break_repository_lease, hold_repository_lease,
    inspect_live_worktree_leases, inspect_repository_lease,
};
use workspace_runtime::repository_leases::{
    HANDOFF_COMMON_ENV, HANDOFF_FD_ENV, HANDOFF_FENCE_ENV, RepositoryLeaseHandoff,
};

const LIST_ABOUT: &str = "Show the lease held on this repository, if any";
const TAKE_ABOUT: &str = "Hold this repository's lease until stdin closes or a command exits";
const BREAK_ABOUT: &str = "Forcibly break a lease by id";
const LIST_COMMAND: &str = "lease.list";
const TAKE_COMMAND: &str = "lease.take";
const BREAK_COMMAND: &str = "lease.break";
const RELEASE_COMMAND: &str = "lease.release";
const STDIN_WAIT_OPERATION: &str = "cli_lease_take_stdin_wait";
const CHILD_OPERATION: &str = "cli_lease_take_child";
const CHILD_MISSING: &str = "lease child command is missing";
const CHILD_FAILED: &str = "lease child command failed";
const CHILD_SETUP_OPERATION: &str = "cli_child_setup";
pub const STDIN_DRAIN_BUFFER_BYTES: usize = 8_192;
pub const MAX_CHILD_OUTPUT_BYTES: usize = 65_536;
const CHILD_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
#[cfg(unix)]
const SIGNAL_EXIT_BASE: i32 = 128;

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LeaseCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = TAKE_ABOUT)]
    Take {
        #[arg(help = "Owner label for the lease", long, value_parser = crate::parse_text)]
        owner: String,
        #[arg(help = "Task label for the lease", long, value_parser = crate::parse_text)]
        task: String,
        #[arg(help = "Command to run while holding the lease", last = true, num_args = 1.., value_name = "COMMAND")]
        command: Vec<OsString>,
    },
    #[command(about = BREAK_ABOUT)]
    Break {
        #[arg(help = "Lease ID to break", value_parser = crate::parse_text)]
        lease_id: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LeaseRecord {
    #[serde(flatten)]
    lease: RepositoryLeaseView,
    #[serde(skip_serializing_if = "Option::is_none")]
    command_reply: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    child: Option<ChildRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_failure: Option<Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChildRecord {
    exit_code: u8,
    stdout: String,
    stderr: String,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

#[derive(Debug, Serialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase")]
enum LeaseResult {
    Leases(Vec<RepositoryLeaseView>),
    Lease(Box<LeaseRecord>),
}

pub async fn run(
    command: LeaseCommand,
    target: &Target,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    match command {
        LeaseCommand::List => list(target).await,
        LeaseCommand::Take { owner, task, command } => {
            take(target, &owner, &task, command, global).await
        }
        LeaseCommand::Break { lease_id } => break_lease(target, &lease_id).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let admission = local.admission()?;
    let mut leases = Vec::from_iter(inspect_repository_lease(local.scope(), admission.clone())?);
    leases.extend(inspect_live_worktree_leases(local.scope(), admission)?);
    let result = LeaseResult::Leases(leases.clone());
    Output::new(LIST_COMMAND, &result, views::leases(&leases))
}

async fn break_lease(target: &Target, lease_id: &str) -> Result<Output, Failure> {
    let local = target.local()?;
    let admission = local.admission()?;
    let view = break_repository_lease(local.scope(), admission, lease_id)?;
    let result = LeaseResult::Lease(Box::new(LeaseRecord {
        lease: view.clone(),
        command_reply: None,
        child: None,
        release_failure: None,
    }));
    Output::new(BREAK_COMMAND, &result, views::leases(std::slice::from_ref(&view)))
}

async fn take(
    target: &Target,
    owner: &str,
    task: &str,
    command: Vec<OsString>,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    let local = target.local()?;
    let admission = local.admission()?;
    let hold = hold_repository_lease(local.scope(), admission, owner, task)?;
    let view = hold.view().clone();
    if command.is_empty() {
        let result = LeaseResult::Lease(Box::new(LeaseRecord {
            lease: view.clone(),
            command_reply: None,
            child: None,
            release_failure: None,
        }));
        let output =
            Output::new(TAKE_COMMAND, &result, views::leases(std::slice::from_ref(&view)))?;
        let waited = match write_early(&output, global.json) {
            Ok(()) => wait_for_stdin_eof().await,
            Err(error) => Err(error),
        };
        Failure::settle(waited.map_err(Failure::from), hold.release())?;
        return released(view, None, None);
    }
    let outcome = match hold.handoff() {
        Ok(handoff) => run_child(command, &handoff, global.json),
        Err(error) => Err(error),
    };
    let release = hold.release();
    let child = outcome.map_err(Failure::from)?;
    let exit_code = child.exit_code;
    let release_failure = match &release {
        Ok(()) => None,
        Err(error) => Some(serde_json::json!({
            "status": "failure",
            "code": error.code(),
            "class": error.class().as_str(),
            "message": error.to_string()
        })),
    };
    let mut output = lease_output(view, None, Some(child), release_failure, release.is_ok())?;
    let child_failure = (exit_code != EXIT_SUCCESS).then(|| {
        Failure::from(Error::Repo {
            operation: CHILD_OPERATION,
            path: None,
            detail: format!("{CHILD_FAILED} with exit status {exit_code}"),
        })
    });
    let failure = match (child_failure, release) {
        (Some(primary), Err(cleanup)) => {
            Some(Failure::Settlement { primary: Box::new(primary), cleanup: Box::new(cleanup) })
        }
        (Some(primary), Ok(())) => Some(primary),
        (None, Err(cleanup)) => Some(cleanup.into()),
        (None, Ok(())) => None,
    };
    if let Some(failure) = failure {
        output = output.with_partial_failure(failure);
    }
    if exit_code == EXIT_SUCCESS { Ok(output) } else { Ok(output.with_exit_status(exit_code)) }
}

pub(crate) async fn take_in_process<F, Fut>(
    target: &Target,
    owner: &str,
    task: &str,
    nested: F,
) -> Result<Output, Failure>
where
    F: FnOnce(Arc<RepositoryLeaseHandoff>) -> Fut,
    Fut: Future<Output = Result<Output, Failure>>,
{
    let local = target.local()?;
    let admission = local.admission()?;
    let hold = hold_repository_lease(local.scope(), admission, owner, task)?;
    let view = hold.view().clone();
    let outcome = match hold.in_process_handoff() {
        Ok(handoff) => nested(Arc::new(handoff)).await,
        Err(error) => Err(error.into()),
    };
    let output = Failure::settle(outcome, hold.release())?;
    let reply = to_value(&Reply::from_output(&output))?;
    Ok(released(view, Some(reply), None)?.inherit_outcome(output))
}

fn released(
    view: RepositoryLeaseView,
    command_reply: Option<Value>,
    child: Option<ChildRecord>,
) -> Result<Output, Failure> {
    lease_output(view, command_reply, child, None, true)
}

fn lease_output(
    view: RepositoryLeaseView,
    command_reply: Option<Value>,
    child: Option<ChildRecord>,
    release_failure: Option<Value>,
    release_succeeded: bool,
) -> Result<Output, Failure> {
    let lease = if release_succeeded {
        RepositoryLeaseView { state: RepositoryLeaseState::Released, ..view }
    } else {
        view
    };
    let text = views::leases(std::slice::from_ref(&lease));
    Output::new(
        RELEASE_COMMAND,
        &LeaseResult::Lease(Box::new(LeaseRecord { lease, command_reply, child, release_failure })),
        text,
    )
}

fn run_child(
    command: Vec<OsString>,
    handoff: &RepositoryLeaseHandoff,
    json: bool,
) -> Result<ChildRecord, Error> {
    let mut arguments = command.into_iter();
    let program =
        arguments.next().ok_or_else(|| Error::Validation { reason: CHILD_MISSING.to_owned() })?;
    let mut child = Command::new(program);
    child
        .args(arguments)
        .env(HANDOFF_FD_ENV, handoff.descriptor().to_string())
        .env(HANDOFF_FENCE_ENV, handoff.fence().to_string())
        .env(HANDOFF_COMMON_ENV, handoff.common());
    if json {
        let mut process = child
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| Error::Repo {
                operation: CHILD_OPERATION,
                path: None,
                detail: error.to_string(),
            })?;
        let capture = with_child_setup(&mut process, |process| {
            capture_child(
                process,
                ChildCaptureOptions {
                    input: None,
                    max_output_bytes: MAX_CHILD_OUTPUT_BYTES,
                    truncate: true,
                    timeout: None,
                    drain_timeout: CHILD_DRAIN_TIMEOUT,
                    cancelled: None,
                },
            )
            .map_err(|error| match error {
                ChildCaptureError::Cancelled
                | ChildCaptureError::TimedOut
                | ChildCaptureError::OutputLimit
                | ChildCaptureError::DrainExpired
                | ChildCaptureError::Io(_) => Error::Repo {
                    operation: CHILD_OPERATION,
                    path: None,
                    detail: error.to_string(),
                },
            })
        })?;
        Ok(ChildRecord {
            exit_code: child_exit_code(capture.status)?,
            stdout: String::from_utf8_lossy(&capture.stdout.bytes).into_owned(),
            stderr: String::from_utf8_lossy(&capture.stderr.bytes).into_owned(),
            stdout_truncated: capture.stdout.truncated,
            stderr_truncated: capture.stderr.truncated,
        })
    } else {
        let status = child.status().map_err(|error| Error::Repo {
            operation: CHILD_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
        Ok(ChildRecord {
            exit_code: child_exit_code(status)?,
            stdout: String::new(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
        })
    }
}

#[doc(hidden)]
pub fn with_child_setup<T>(
    process: &mut std::process::Child,
    setup: impl FnOnce(&mut std::process::Child) -> Result<T, Error>,
) -> Result<T, Error> {
    match setup(process) {
        Ok(value) => Ok(value),
        Err(primary) => {
            let kill = process.kill().map_err(child_io_error);
            let wait = process.wait().map_err(child_io_error);
            match (kill, wait) {
                (_, Ok(_)) => Err(primary),
                (Ok(()), Err(cleanup)) => Err(Error::LeaseSettlement {
                    operation: CHILD_SETUP_OPERATION,
                    primary: Box::new(primary),
                    cleanup: Box::new(cleanup),
                }),
                (Err(kill), Err(wait)) => Err(Error::LeaseSettlement {
                    operation: CHILD_SETUP_OPERATION,
                    primary: Box::new(primary),
                    cleanup: Box::new(Error::LeaseSettlement {
                        operation: CHILD_SETUP_OPERATION,
                        primary: Box::new(kill),
                        cleanup: Box::new(wait),
                    }),
                }),
            }
        }
    }
}

fn child_io_error(error: std::io::Error) -> Error {
    Error::Repo { operation: CHILD_OPERATION, path: None, detail: error.to_string() }
}

fn child_exit_code(status: ExitStatus) -> Result<u8, Error> {
    if let Some(code) = status.code() {
        return u8::try_from(code).map_err(|error| Error::Repo {
            operation: CHILD_OPERATION,
            path: None,
            detail: error.to_string(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return u8::try_from(SIGNAL_EXIT_BASE + signal).map_err(|error| Error::Repo {
                operation: CHILD_OPERATION,
                path: None,
                detail: error.to_string(),
            });
        }
    }
    Err(Error::Repo { operation: CHILD_OPERATION, path: None, detail: status.to_string() })
}

fn write_early(output: &Output, json: bool) -> Result<(), Error> {
    if json {
        let line = format!("{}\n", Reply::from_output(output).to_json()?);
        write_output(std::io::stdout().lock(), line)
    } else {
        write_output(std::io::stdout().lock(), &output.text)
    }
}

async fn wait_for_stdin_eof() -> Result<(), Error> {
    let mut stdin = tokio::io::stdin();
    let mut buffer = [0; STDIN_DRAIN_BUFFER_BYTES];
    loop {
        let bytes_read = stdin.read(&mut buffer).await.map_err(|error| Error::Repo {
            operation: STDIN_WAIT_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
        if bytes_read == 0 {
            return Ok(());
        }
    }
}
