pub mod schema;
pub mod stack;
pub mod status;
pub mod worktree;

use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::GlobalArgs;
use clap::Subcommand;

const SCHEMA_ABOUT: &str = "Describe the JSON envelope, exit codes and error codes";
const STACK_ABOUT: &str = "Inspect and manage stacked branches";
const STATUS_ABOUT: &str = "Show the working tree status";
const WORKTREE_ABOUT: &str = "Inspect and manage worktrees";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    #[command(about = SCHEMA_ABOUT)]
    Schema,
    #[command(about = STACK_ABOUT)]
    Stack {
        #[command(subcommand)]
        command: stack::StackCommand,
    },
    #[command(about = STATUS_ABOUT)]
    Status,
    #[command(about = WORKTREE_ABOUT)]
    Worktree {
        #[command(subcommand)]
        command: worktree::WorktreeCommand,
    },
}

pub async fn run(command: Command, global: &GlobalArgs) -> Result<Output, Failure> {
    if let Command::Schema = command {
        return schema::run();
    }
    let target = Target::open(global).await?;
    let output = dispatch(command, &target).await;
    let closed = target.close().await;
    let output = output?;
    closed?;
    Ok(output)
}

async fn dispatch(command: Command, target: &Target) -> Result<Output, Failure> {
    match command {
        Command::Schema => schema::run(),
        Command::Stack { command } => stack::run(command, target).await,
        Command::Status => status::run(target).await,
        Command::Worktree { command } => worktree::run(command, target).await,
    }
}
