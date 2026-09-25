use crate::reply::{Failure, Output, Reply};
use crate::target::Target;
use crate::views;
use crate::GlobalArgs;
use clap::{CommandFactory, Subcommand};
use serde::Serialize;
use shared_errors::Error;
use std::ffi::OsString;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command as AsyncCommand};
use workspace_runtime::repository_lease_admin::{
    break_repository_lease, hold_repository_lease, inspect_repository_lease, RepositoryLeaseHold,
    RepositoryLeaseState, RepositoryLeaseView,
};
use workspace_runtime::repository_leases::{
    RepositoryLeaseHandoff, HANDOFF_COMMON_ENV, HANDOFF_FD_ENV, HANDOFF_FENCE_ENV,
};

const LIST_ABOUT: &str = "Show the lease held on this repository, if any";
const TAKE_ABOUT: &str = "Hold this repository's lease until stdin closes or a command exits";
const BREAK_ABOUT: &str = "Forcibly break a lease by id";
const LIST_COMMAND: &str = "lease.list";
const TAKE_COMMAND: &str = "lease.take";
const BREAK_COMMAND: &str = "lease.break";
const RELEASE_COMMAND: &str = "lease.release";
const TAKE_OPERATION: &str = "cli_lease_take";
const EARLY_WRITE_OPERATION: &str = "cli_lease_take_early_write";
const STDIN_WAIT_OPERATION: &str = "cli_lease_take_stdin_wait";
const CHILD_OPERATION: &str = "cli_lease_take_child";
const CHILD_MISSING: &str = "lease child command is missing";
const CHILD_FAILED: &str = "lease child command failed";
const MCP_TAKE_REQUIRES_COMMAND: &str =
    "gv mcp lease.take requires a trailing -- COMMAND; empty argv would block the MCP transport";
const MCP_TAKE_COMMAND_WORD_MCP: &str = "mcp";
const MCP_TAKE_COMMAND_WORD_LEASE: &str = "lease";
const MCP_TAKE_COMMAND_FLAG_PREFIX: &str = "-";
const MCP_TAKE_COMMAND_NOT_UTF8: &str = "gv mcp lease.take command must be valid UTF-8";
const MCP_TAKE_COMMAND_REJECTED: &str =
    "gv mcp lease.take command must name a known gv subcommand, not mcp, lease, a flag, or an unrecognized word";
const MCP_CHILD_CURRENT_EXE_OPERATION: &str = "cli_mcp_lease_take_current_exe";
const MCP_CHILD_SPAWN_OPERATION: &str = "cli_mcp_lease_take_child_spawn";
const MCP_CHILD_PIPE_OPERATION: &str = "cli_mcp_lease_take_child_pipe";
const MCP_CHILD_WAIT_OPERATION: &str = "cli_mcp_lease_take_child_wait";
const MCP_CHILD_READ_OPERATION: &str = "cli_mcp_lease_take_child_read";
const MCP_CHILD_KILL_OPERATION: &str = "cli_mcp_lease_take_child_kill";
const MCP_CHILD_TIMEOUT_OPERATION: &str = "cli_mcp_lease_take_child_timeout";
const MCP_CHILD_TIMED_OUT: &str =
    "gv mcp lease.take command exceeded its runtime budget and was killed";
const MCP_CHILD_OUTPUT_LIMIT_BYTES: usize = 64 * 1024;
const MCP_CHILD_READ_CHUNK_BYTES: usize = 4096;
const MCP_CHILD_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LeaseCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = TAKE_ABOUT)]
    Take {
        #[arg(long, value_parser = crate::parse_text)]
        owner: String,
        #[arg(long, value_parser = crate::parse_text)]
        task: String,
        #[arg(last = true, num_args = 1.., value_name = "COMMAND")]
        command: Vec<OsString>,
    },
    #[command(about = BREAK_ABOUT)]
    Break {
        #[arg(value_parser = crate::parse_text)]
        lease_id: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct McpCommandOutput {
    exit_code: Option<i32>,
    stdout: String,
    stdout_truncated: bool,
    stderr: String,
    stderr_truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReleasedLease {
    #[serde(flatten)]
    lease: RepositoryLeaseView,
    #[serde(skip_serializing_if = "Option::is_none")]
    command_output: Option<McpCommandOutput>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase")]
enum LeaseResult {
    Leases(Vec<RepositoryLeaseView>),
    Lease(ReleasedLease),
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
    let view = inspect_repository_lease(local.scope(), admission)?;
    let leases: Vec<RepositoryLeaseView> = view.into_iter().collect();
    let result = LeaseResult::Leases(leases.clone());
    Output::new(LIST_COMMAND, &result, views::leases(&leases))
}

async fn break_lease(target: &Target, lease_id: &str) -> Result<Output, Failure> {
    let local = target.local()?;
    let admission = local.admission()?;
    let view = break_repository_lease(local.scope(), admission, lease_id)?;
    let result = LeaseResult::Lease(ReleasedLease { lease: view.clone(), command_output: None });
    Output::new(BREAK_COMMAND, &result, views::leases(std::slice::from_ref(&view)))
}

async fn take(
    target: &Target,
    owner: &str,
    task: &str,
    command: Vec<OsString>,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    if global.mcp_invocation {
        validate_mcp_command(&command)?;
    }
    let local = target.local()?;
    let admission = local.admission()?;
    let hold = hold_repository_lease(local.scope(), admission, owner, task)?;
    let view = hold.view().clone();
    let result = LeaseResult::Lease(ReleasedLease { lease: view.clone(), command_output: None });
    let output = Output::new(TAKE_COMMAND, &result, views::leases(std::slice::from_ref(&view)))?;
    let outcome = announce_and_wait(&output, global, command, &hold).await;
    let released = hold.release();
    let (command_output, waited) = match outcome {
        Ok(command_output) => (command_output, Ok(())),
        Err(primary) => (None, Err(primary)),
    };
    match (waited, released) {
        (Ok(()), Ok(())) => {}
        (Err(primary), Ok(())) => return Err(primary.into()),
        (Ok(()), Err(cleanup)) => return Err(cleanup.into()),
        (Err(primary), Err(cleanup)) => {
            return Err(Error::LeaseSettlement {
                operation: TAKE_OPERATION,
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            }
            .into())
        }
    }
    let released_view = RepositoryLeaseView { state: RepositoryLeaseState::Released, ..view };
    let text = views::leases(std::slice::from_ref(&released_view));
    let result = LeaseResult::Lease(ReleasedLease { lease: released_view, command_output });
    Output::new(RELEASE_COMMAND, &result, text)
}

fn validate_mcp_command(command: &[OsString]) -> Result<(), Error> {
    let Some(first) = command.first() else {
        return Err(Error::Validation { reason: MCP_TAKE_REQUIRES_COMMAND.to_owned() });
    };
    let word = first
        .to_str()
        .ok_or_else(|| Error::Validation { reason: MCP_TAKE_COMMAND_NOT_UTF8.to_owned() })?;
    let disallowed = word == MCP_TAKE_COMMAND_WORD_MCP
        || word == MCP_TAKE_COMMAND_WORD_LEASE
        || word.starts_with(MCP_TAKE_COMMAND_FLAG_PREFIX)
        || !is_known_gv_subcommand(word);
    if disallowed {
        return Err(Error::Validation { reason: MCP_TAKE_COMMAND_REJECTED.to_owned() });
    }
    Ok(())
}

fn is_known_gv_subcommand(word: &str) -> bool {
    <crate::Cli as CommandFactory>::command().get_subcommands().any(|sub| sub.get_name() == word)
}

async fn announce_and_wait(
    output: &Output,
    global: &GlobalArgs,
    command: Vec<OsString>,
    hold: &RepositoryLeaseHold,
) -> Result<Option<McpCommandOutput>, Error> {
    if !global.mcp_invocation {
        write_early(output, global.json)?;
    }
    if command.is_empty() {
        wait_for_stdin_eof().await?;
        return Ok(None);
    }
    let handoff = hold.handoff()?;
    if global.mcp_invocation {
        run_mcp_child(command, &handoff).await.map(Some)
    } else {
        run_cli_child(command, &handoff)?;
        Ok(None)
    }
}

fn run_cli_child(command: Vec<OsString>, handoff: &RepositoryLeaseHandoff) -> Result<(), Error> {
    let mut arguments = command.into_iter();
    let program =
        arguments.next().ok_or_else(|| Error::Validation { reason: CHILD_MISSING.to_owned() })?;
    let status = Command::new(program)
        .args(arguments)
        .env(HANDOFF_FD_ENV, handoff.descriptor().to_string())
        .env(HANDOFF_FENCE_ENV, handoff.fence().to_string())
        .env(HANDOFF_COMMON_ENV, handoff.common())
        .status()
        .map_err(|error| Error::Repo {
            operation: CHILD_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Repo {
            operation: CHILD_OPERATION,
            path: None,
            detail: format!("{CHILD_FAILED}: {status}"),
        })
    }
}

async fn run_mcp_child(
    command: Vec<OsString>,
    handoff: &RepositoryLeaseHandoff,
) -> Result<McpCommandOutput, Error> {
    let program = std::env::current_exe().map_err(|error| Error::Repo {
        operation: MCP_CHILD_CURRENT_EXE_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    let mut child = AsyncCommand::new(program)
        .args(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env(HANDOFF_FD_ENV, handoff.descriptor().to_string())
        .env(HANDOFF_FENCE_ENV, handoff.fence().to_string())
        .env(HANDOFF_COMMON_ENV, handoff.common())
        .spawn()
        .map_err(|error| Error::Repo {
            operation: MCP_CHILD_SPAWN_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
    match tokio::time::timeout(MCP_CHILD_TIMEOUT, capture_mcp_child(&mut child)).await {
        Ok(result) => result,
        Err(_) => Err(kill_timed_out_child(&mut child).await),
    }
}

async fn capture_mcp_child(child: &mut Child) -> Result<McpCommandOutput, Error> {
    let stdout = child.stdout.take().ok_or_else(missing_pipe)?;
    let stderr = child.stderr.take().ok_or_else(missing_pipe)?;
    let stdout_task = tokio::spawn(read_bounded(
        stdout,
        MCP_CHILD_OUTPUT_LIMIT_BYTES,
        MCP_CHILD_READ_CHUNK_BYTES,
    ));
    let stderr_task = tokio::spawn(read_bounded(
        stderr,
        MCP_CHILD_OUTPUT_LIMIT_BYTES,
        MCP_CHILD_READ_CHUNK_BYTES,
    ));
    let status = child.wait().await.map_err(|error| Error::Repo {
        operation: MCP_CHILD_WAIT_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    let (stdout_bytes, stdout_truncated) =
        stdout_task.await.map_err(join_error)?.map_err(read_error)?;
    let (stderr_bytes, stderr_truncated) =
        stderr_task.await.map_err(join_error)?.map_err(read_error)?;
    Ok(McpCommandOutput {
        exit_code: status.code(),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stdout_truncated,
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        stderr_truncated,
    })
}

async fn kill_timed_out_child(child: &mut Child) -> Error {
    match child.kill().await {
        Ok(()) => match child.wait().await {
            Ok(_) => Error::Repo {
                operation: MCP_CHILD_TIMEOUT_OPERATION,
                path: None,
                detail: MCP_CHILD_TIMED_OUT.to_owned(),
            },
            Err(error) => Error::Repo {
                operation: MCP_CHILD_WAIT_OPERATION,
                path: None,
                detail: error.to_string(),
            },
        },
        Err(error) => Error::Repo {
            operation: MCP_CHILD_KILL_OPERATION,
            path: None,
            detail: error.to_string(),
        },
    }
}

fn missing_pipe() -> Error {
    Error::Repo {
        operation: MCP_CHILD_PIPE_OPERATION,
        path: None,
        detail: "child stdio pipe was not available".to_owned(),
    }
}

fn join_error(error: tokio::task::JoinError) -> Error {
    Error::Repo { operation: MCP_CHILD_READ_OPERATION, path: None, detail: error.to_string() }
}

fn read_error(error: std::io::Error) -> Error {
    Error::Repo { operation: MCP_CHILD_READ_OPERATION, path: None, detail: error.to_string() }
}

async fn read_bounded(
    mut stream: impl AsyncRead + Unpin,
    limit: usize,
    chunk_size: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut chunk = vec![0u8; chunk_size];
    loop {
        let count = stream.read(&mut chunk).await?;
        if count == 0 {
            return Ok((bytes, false));
        }
        bytes.extend_from_slice(&chunk[..count]);
        if bytes.len() >= limit {
            bytes.truncate(limit);
            return Ok((bytes, true));
        }
    }
}

fn write_early(output: &Output, json: bool) -> Result<(), Error> {
    let mut stdout = std::io::stdout();
    let write_result = if json {
        let line = format!("{}\n", Reply::success(output).to_json()?);
        stdout.write_all(line.as_bytes())
    } else {
        stdout.write_all(output.text.as_bytes())
    };
    write_result.and_then(|()| stdout.flush()).map_err(|error| Error::Repo {
        operation: EARLY_WRITE_OPERATION,
        path: None,
        detail: error.to_string(),
    })
}

async fn wait_for_stdin_eof() -> Result<(), Error> {
    let mut sink = Vec::new();
    tokio::io::stdin().read_to_end(&mut sink).await.map_err(|error| Error::Repo {
        operation: STDIN_WAIT_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    Ok(())
}
