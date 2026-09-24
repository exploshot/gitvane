use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List worktrees";
const LIST_COMMAND: &str = "worktree.list";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum WorktreeCommand {
    #[command(about = LIST_ABOUT)]
    List,
}

pub async fn run(command: WorktreeCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        WorktreeCommand::List => list(target).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Worktrees {}).await?;
    let ReadResult::Worktrees(worktrees) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    Output::new(LIST_COMMAND, &result, views::worktrees(worktrees))
}
