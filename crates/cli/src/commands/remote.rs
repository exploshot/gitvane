use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::Error;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List configured remotes";
const LIST_COMMAND: &str = "remote.list";
const SHOW_ABOUT: &str = "Show one remote's URLs, branches, and configuration";
const SHOW_COMMAND: &str = "remote.show";
const SHOW_OPERATION: &str = "remote_show";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RemoteCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(value_parser = crate::parse_text)]
        name: String,
    },
}

pub async fn run(command: RemoteCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        RemoteCommand::List => list(target).await,
        RemoteCommand::Show { name } => show(target, name).await,
    }
}

async fn show(target: &Target, name: String) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::RemoteShow { name }).await?;
    let ReadResult::RemoteShow(outcome) = &result else {
        return Err(result_mismatch(SHOW_COMMAND));
    };
    if outcome.exit_code != crate::reply::EXIT_SUCCESS {
        return Err(Failure::GitProcess {
            error: Box::new(Error::Git {
                operation: SHOW_OPERATION,
                detail: outcome.stderr.trim().to_owned(),
            }),
            exit_code: outcome.exit_code,
            stdout: outcome.stdout.clone(),
            stderr: outcome.stderr.clone(),
        });
    }
    Ok(Output::new(SHOW_COMMAND, &result, outcome.stdout.clone())?
        .with_stderr(outcome.stderr.clone()))
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Remotes {}).await?;
    let ReadResult::Remotes(remotes) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    Output::new(LIST_COMMAND, &result, views::remotes(remotes))
}
