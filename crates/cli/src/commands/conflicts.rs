use crate::parse_text;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::{Args, Subcommand};
use shared_errors::Error;
use shared_types::{ConflictResolution, ConflictResolutionChoice};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List unresolved merge conflicts";
const RESOLVE_ABOUT: &str = "Resolve a conflicted path with ours or theirs";
const LIST_COMMAND: &str = "conflicts.list";
const RESOLVE_COMMAND: &str = "conflicts.resolve";
const PATH_HELP: &str = "Conflicted path relative to the current directory";
const OURS_HELP: &str = "Resolve using our side of the conflict";
const THEIRS_HELP: &str = "Resolve using their side of the conflict";
const CHOICE_REQUIRED: &str = "pass exactly one of --ours or --theirs";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ConflictsCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = RESOLVE_ABOUT)]
    Resolve {
        #[command(flatten)]
        args: ResolveArgs,
    },
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ResolveArgs {
    #[arg(value_name = "PATH", help = PATH_HELP, value_parser = parse_text)]
    pub path: String,
    #[arg(long, help = OURS_HELP, conflicts_with = "theirs")]
    pub ours: bool,
    #[arg(long, help = THEIRS_HELP)]
    pub theirs: bool,
}

pub async fn run(command: ConflictsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        ConflictsCommand::List => list(target).await,
        ConflictsCommand::Resolve { args } => resolve(target, args).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::MergeConflicts {}).await?;
    let ReadResult::MergeConflicts(conflicts) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    let text = views::conflicts_list(conflicts, &target.path_display()?)?;
    Output::new(LIST_COMMAND, &result, text)
}

async fn resolve(target: &Target, args: ResolveArgs) -> Result<Output, Failure> {
    let choice = match (args.ours, args.theirs) {
        (true, false) => ConflictResolutionChoice::Ours,
        (false, true) => ConflictResolutionChoice::Theirs,
        _ => return Err(Error::Validation { reason: CHOICE_REQUIRED.to_owned() }.into()),
    };
    let path = target.path_argument(&args.path)?;
    let resolutions = vec![ConflictResolution { path: path.clone(), choice }];
    let result = target.mutate(MutationOperation::ResolveConflicts { resolutions }).await?;
    let MutationResult::ResolveConflicts(()) = &result else {
        return Err(result_mismatch(RESOLVE_COMMAND));
    };
    let text = views::conflicts_resolve(&path);
    Output::new(RESOLVE_COMMAND, &result, text)
}
