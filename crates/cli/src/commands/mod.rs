pub mod branch;
pub mod checkout;
pub mod schema;
pub mod stash;
pub mod status;
pub mod tag;
pub mod worktree;

use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::GlobalArgs;
use clap::Subcommand;

const SCHEMA_ABOUT: &str = "Describe the JSON envelope, exit codes and error codes";
const STATUS_ABOUT: &str = "Show the working tree status";
const WORKTREE_ABOUT: &str = "Inspect and manage worktrees";
const BRANCH_ABOUT: &str = "Inspect and manage branches";
const CHECKOUT_ABOUT: &str = "Check out a branch or revision";
const TAG_ABOUT: &str = "Inspect and manage tags";
const STASH_ABOUT: &str = "Inspect and manage stashes";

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
    #[command(about = BRANCH_ABOUT)]
    Branch {
        #[command(subcommand)]
        command: branch::BranchCommand,
    },
    #[command(about = CHECKOUT_ABOUT)]
    Checkout {
        #[arg(value_parser = crate::parse_text)]
        revision: String,
    },
    #[command(about = TAG_ABOUT)]
    Tag {
        #[command(subcommand)]
        command: tag::TagCommand,
    },
    #[command(about = STASH_ABOUT)]
    Stash {
        #[command(subcommand)]
        command: stash::StashCommand,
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
        Command::Branch { command } => branch::run(command, target).await,
        Command::Checkout { revision } => checkout::run(target, revision).await,
        Command::Tag { command } => tag::run(command, target).await,
        Command::Stash { command } => stash::run(command, target).await,
    }
}
