pub mod lease;
pub mod schema;
pub mod status;
pub mod transport;
pub mod worktree;

use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::GlobalArgs;
use clap::Subcommand;

const SCHEMA_ABOUT: &str = "Describe the JSON envelope, exit codes and error codes";
const STATUS_ABOUT: &str = "Show the working tree status";
const WORKTREE_ABOUT: &str = "Inspect and manage worktrees";
const FETCH_ABOUT: &str = "Fetch refs from a remote";
const PULL_ABOUT: &str = "Pull the current branch's configured upstream";
const PUSH_ABOUT: &str = "Push a branch to a remote, or delete one there";
const LEASE_ABOUT: &str = "Inspect, hold or break this repository's lease";
const REMOTE_VALUE: &str = "REMOTE";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    #[command(about = SCHEMA_ABOUT)]
    Schema,
    #[command(about = STATUS_ABOUT)]
    Status,
    #[command(about = FETCH_ABOUT)]
    Fetch {
        #[arg(value_name = REMOTE_VALUE, value_parser = crate::parse_text)]
        remote_name: String,
        #[arg(long)]
        prune: bool,
    },
    #[command(about = PULL_ABOUT)]
    Pull {
        #[arg(long)]
        policy: transport::PullPolicyArg,
    },
    #[command(about = PUSH_ABOUT)]
    Push {
        #[arg(value_name = REMOTE_VALUE, value_parser = crate::parse_text)]
        remote_name: String,
        #[arg(value_parser = crate::parse_text)]
        branch: String,
        #[arg(long, conflicts_with = "delete")]
        set_upstream: bool,
        #[arg(long, requires = "expected_remote_oid")]
        delete: bool,
        #[arg(long, requires = "delete", value_parser = crate::parse_text)]
        expected_remote_oid: Option<String>,
    },
    #[command(about = LEASE_ABOUT)]
    Lease {
        #[command(subcommand)]
        command: lease::LeaseCommand,
    },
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
    let output = dispatch(command, &target, global).await;
    let closed = target.close().await;
    let output = output?;
    closed?;
    Ok(output)
}

async fn dispatch(
    command: Command,
    target: &Target,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    match command {
        Command::Schema => schema::run(),
        Command::Status => status::run(target).await,
        Command::Fetch { remote_name, prune } => transport::fetch(target, remote_name, prune).await,
        Command::Pull { policy } => transport::pull(target, policy).await,
        Command::Push { remote_name, branch, set_upstream, delete, expected_remote_oid } => {
            transport::push(target, remote_name, branch, set_upstream, delete, expected_remote_oid)
                .await
        }
        Command::Lease { command } => lease::run(command, target, global).await,
        Command::Worktree { command } => worktree::run(command, target).await,
    }
}
