use crate::reply::{Failure, Output, Reply};
use crate::target::Target;
use crate::views;
use crate::GlobalArgs;
use clap::Subcommand;
use serde::Serialize;
use shared_errors::Error;
use std::ffi::OsString;
use std::io::Write;
use std::process::Command;
use tokio::io::AsyncReadExt;
use workspace_runtime::repository_lease_admin::{
    break_repository_lease, hold_repository_lease, inspect_repository_lease, RepositoryLeaseState,
    RepositoryLeaseView,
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

#[derive(Debug, Serialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase")]
enum LeaseResult {
    Leases(Vec<RepositoryLeaseView>),
    Lease(RepositoryLeaseView),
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
    let result = LeaseResult::Lease(view.clone());
    Output::new(BREAK_COMMAND, &result, views::leases(std::slice::from_ref(&view)))
}

async fn take(
    target: &Target,
    owner: &str,
    task: &str,
    command: Vec<OsString>,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    if global.mcp_invocation && command.is_empty() {
        return Err(Error::Validation { reason: MCP_TAKE_REQUIRES_COMMAND.to_owned() }.into());
    }
    let local = target.local()?;
    let admission = local.admission()?;
    let hold = hold_repository_lease(local.scope(), admission, owner, task)?;
    let view = hold.view().clone();
    let result = LeaseResult::Lease(view.clone());
    let output = Output::new(TAKE_COMMAND, &result, views::leases(std::slice::from_ref(&view)))?;
    let waited = announce_and_wait(&output, global, command, &hold).await;
    let released = hold.release();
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
    let released = RepositoryLeaseView { state: RepositoryLeaseState::Released, ..view };
    let result = LeaseResult::Lease(released.clone());
    Output::new(RELEASE_COMMAND, &result, views::leases(std::slice::from_ref(&released)))
}

async fn announce_and_wait(
    output: &Output,
    global: &GlobalArgs,
    command: Vec<OsString>,
    hold: &workspace_runtime::repository_lease_admin::RepositoryLeaseHold,
) -> Result<(), Error> {
    if !global.mcp_invocation {
        write_early(output, global.json)?;
    }
    if command.is_empty() {
        wait_for_stdin_eof().await
    } else {
        let handoff = hold.handoff()?;
        run_child(command, &handoff)
    }
}

fn run_child(command: Vec<OsString>, handoff: &RepositoryLeaseHandoff) -> Result<(), Error> {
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
