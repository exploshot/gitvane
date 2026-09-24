pub mod commit;
pub mod conflicts;
pub mod rebase;
pub mod reset;
pub mod schema;
pub mod stage;
pub mod status;
pub mod worktree;

use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::GlobalArgs;
use clap::Subcommand;

const SCHEMA_ABOUT: &str = "Describe the JSON envelope, exit codes and error codes";
const STATUS_ABOUT: &str = "Show the working tree status";
const WORKTREE_ABOUT: &str = "Inspect and manage worktrees";
const STAGE_ABOUT: &str = "Stage one or more paths";
const UNSTAGE_ABOUT: &str = "Unstage one or more paths";
const COMMIT_ABOUT: &str = "Create or amend a commit from the staged tree";
const RESET_ABOUT: &str = "Reset a branch to a commit";
const REVERT_ABOUT: &str = "Revert a commit onto HEAD";
const REBASE_ABOUT: &str = "Plan, run and recover a rebase";
const CONFLICTS_ABOUT: &str = "Inspect and resolve merge conflicts";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    #[command(about = SCHEMA_ABOUT)]
    Schema,
    #[command(about = STATUS_ABOUT)]
    Status,
    #[command(about = WORKTREE_ABOUT)]
    Worktree {
        #[command(subcommand)]
        command: worktree::WorktreeCommand,
    },
    #[command(about = STAGE_ABOUT)]
    Stage {
        #[command(flatten)]
        args: stage::PathsArgs,
    },
    #[command(about = UNSTAGE_ABOUT)]
    Unstage {
        #[command(flatten)]
        args: stage::PathsArgs,
    },
    #[command(about = COMMIT_ABOUT)]
    Commit {
        #[command(flatten)]
        args: commit::CommitArgs,
    },
    #[command(about = RESET_ABOUT)]
    Reset {
        #[command(flatten)]
        args: reset::ResetArgs,
    },
    #[command(about = REVERT_ABOUT)]
    Revert {
        #[command(flatten)]
        args: reset::RevertArgs,
    },
    #[command(about = REBASE_ABOUT)]
    Rebase {
        #[command(subcommand)]
        command: rebase::RebaseCommand,
    },
    #[command(about = CONFLICTS_ABOUT)]
    Conflicts {
        #[command(subcommand)]
        command: conflicts::ConflictsCommand,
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
        Command::Status => status::run(target).await,
        Command::Worktree { command } => worktree::run(command, target).await,
        Command::Stage { args } => stage::stage(args, target).await,
        Command::Unstage { args } => stage::unstage(args, target).await,
        Command::Commit { args } => commit::run(args, target).await,
        Command::Reset { args } => reset::reset(args, target).await,
        Command::Revert { args } => reset::revert(args, target).await,
        Command::Rebase { command } => rebase::run(command, target).await,
        Command::Conflicts { command } => conflicts::run(command, target).await,
    }
}
