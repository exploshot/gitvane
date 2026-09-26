use crate::reply::{to_value, Failure, Output, Reply};
use crate::target::Target;
use crate::views;
use crate::GlobalArgs;
use clap::Subcommand;
use serde::Serialize;
use serde_json::Value;
use shared_errors::Error;
use std::ffi::OsString;
use std::future::Future;
use std::io::Write;
use std::process::Command;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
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
}

#[derive(Debug, Serialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase")]
enum LeaseResult {
    Leases(Vec<RepositoryLeaseView>),
    Lease(LeaseRecord),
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
    let result = LeaseResult::Lease(LeaseRecord { lease: view.clone(), command_reply: None });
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
    let result = LeaseResult::Lease(LeaseRecord { lease: view.clone(), command_reply: None });
    let output = Output::new(TAKE_COMMAND, &result, views::leases(std::slice::from_ref(&view)))?;
    let waited = announce_and_wait(&output, global.json, command, &hold).await;
    settle(waited.map_err(Failure::from), hold.release())?;
    released(view, None)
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
    let output = settle(outcome, hold.release())?;
    let reply = to_value(&Reply::from_output(&output))?;
    Ok(released(view, Some(reply))?.inherit_exit_class(&output))
}

fn settle<T>(outcome: Result<T, Failure>, released: Result<(), Error>) -> Result<T, Failure> {
    match (outcome, released) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(primary), Ok(())) => Err(primary),
        (Ok(_), Err(cleanup)) => Err(cleanup.into()),
        (Err(primary), Err(cleanup)) => Err(Error::LeaseSettlement {
            operation: TAKE_OPERATION,
            primary: Box::new(failure_error(primary)),
            cleanup: Box::new(cleanup),
        }
        .into()),
    }
}

fn failure_error(failure: Failure) -> Error {
    match failure {
        Failure::Local(error) => error,
        Failure::LocalWithWarning { error, .. } => *error,
        Failure::GitProcess { error, .. } => *error,
        Failure::Remote { code, message, .. } => {
            Error::Repo { operation: code, path: None, detail: message }
        }
    }
}

fn released(view: RepositoryLeaseView, command_reply: Option<Value>) -> Result<Output, Failure> {
    let lease = RepositoryLeaseView { state: RepositoryLeaseState::Released, ..view };
    let text = views::leases(std::slice::from_ref(&lease));
    Output::new(RELEASE_COMMAND, &LeaseResult::Lease(LeaseRecord { lease, command_reply }), text)
}

async fn announce_and_wait(
    output: &Output,
    json: bool,
    command: Vec<OsString>,
    hold: &RepositoryLeaseHold,
) -> Result<(), Error> {
    write_early(output, json)?;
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
        let line = format!("{}\n", Reply::from_output(output).to_json()?);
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
