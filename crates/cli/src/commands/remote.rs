use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List configured remotes";
const LIST_COMMAND: &str = "remote.list";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RemoteCommand {
    #[command(about = LIST_ABOUT)]
    List,
}

pub async fn run(command: RemoteCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        RemoteCommand::List => list(target).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Remotes {}).await?;
    let ReadResult::Remotes(remotes) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    Output::new(LIST_COMMAND, &result, views::remotes(remotes))
}
