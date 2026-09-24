pub mod branch;
pub mod checkout;
pub mod diff;
pub mod log;
pub mod remote;
pub mod schema;
pub mod stash;
pub mod status;
pub mod tag;
pub mod worktree;

use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::GlobalArgs;
use clap::Subcommand;
use shared_types::GraphCursor;

const SCHEMA_ABOUT: &str = "Describe the JSON envelope, exit codes and error codes";
const STATUS_ABOUT: &str = "Show the working tree status";
const WORKTREE_ABOUT: &str = "Inspect and manage worktrees";
const LOG_ABOUT: &str = "Show the commit graph as a page";
const LOG_LIMIT_HELP: &str = "Maximum number of commits in this page";
const LOG_CURSOR_HELP: &str = "Continue a previous page (SNAPSHOT:POSITION); same process only";
const LOG_REF_HELP: &str = "A fully-qualified ref to start from, or '^ref' to hide it";
const DIFF_ABOUT: &str = "Show a diff";
const DIFF_STAGED_HELP: &str = "Diff the index against HEAD";
const DIFF_COMMIT_HELP: &str = "Diff the working tree against this commit";
const DIFF_RANGE_HELP: &str = "Diff OLD..NEW commits";
const DIFF_STAT_HELP: &str = "Show added and deleted line counts for the given paths (1 to 32)";
const DIFF_NAME_ONLY_HELP: &str = "Show only the changed paths";
const DIFF_PATH_HELP: &str = "Limit the diff to this path";
const REMOTE_ABOUT: &str = "Inspect configured remotes";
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
    #[command(about = LOG_ABOUT)]
    Log {
        #[arg(
            long,
            value_name = "N",
            help = LOG_LIMIT_HELP,
            value_parser = log::parse_limit,
            default_value_t = log::DEFAULT_LIMIT
        )]
        limit: u32,
        #[arg(
            long,
            value_name = "SNAPSHOT:POSITION",
            help = LOG_CURSOR_HELP,
            value_parser = log::parse_cursor
        )]
        cursor: Option<GraphCursor>,
        #[arg(value_name = "REF", help = LOG_REF_HELP)]
        refs: Vec<String>,
    },
    #[command(about = DIFF_ABOUT)]
    Diff {
        #[arg(long, help = DIFF_STAGED_HELP, conflicts_with_all = ["commit", "range"])]
        staged: bool,
        #[arg(
            long,
            value_name = "SHA",
            help = DIFF_COMMIT_HELP,
            value_parser = crate::parse_text,
            conflicts_with = "range"
        )]
        commit: Option<String>,
        #[arg(
            long,
            value_name = "OLD..NEW",
            help = DIFF_RANGE_HELP,
            value_parser = diff::parse_range
        )]
        range: Option<diff::DiffRange>,
        #[arg(long, help = DIFF_STAT_HELP, conflicts_with = "name_only")]
        stat: bool,
        #[arg(long = "name-only", help = DIFF_NAME_ONLY_HELP)]
        name_only: bool,
        #[arg(value_name = "PATH", help = DIFF_PATH_HELP)]
        paths: Vec<String>,
    },
    #[command(about = REMOTE_ABOUT)]
    Remote {
        #[command(subcommand)]
        command: remote::RemoteCommand,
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
        Command::Log { limit, cursor, refs } => log::run(target, limit, cursor, refs).await,
        Command::Diff { staged, commit, range, stat, name_only, paths } => {
            diff::run(target, staged, commit, range, stat, name_only, paths).await
        }
        Command::Remote { command } => remote::run(command, target).await,
        Command::Branch { command } => branch::run(command, target).await,
        Command::Checkout { revision } => checkout::run(target, revision).await,
        Command::Tag { command } => tag::run(command, target).await,
        Command::Stash { command } => stash::run(command, target).await,
    }
}
