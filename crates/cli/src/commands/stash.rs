use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::{Error, StashMutationRefusal};
use shared_types::{StashApplyRequest, StashDropRequest, StashPopRequest, StashSaveRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List stashes";
const SAVE_ABOUT: &str = "Save the working tree to a new stash";
const APPLY_ABOUT: &str = "Apply a stash without removing it";
const POP_ABOUT: &str = "Apply a stash and remove it";
const DROP_ABOUT: &str = "Remove a stash without applying it";

const LIST_COMMAND: &str = "stash.list";
const SAVE_COMMAND: &str = "stash.save";
const APPLY_COMMAND: &str = "stash.apply";
const POP_COMMAND: &str = "stash.pop";
const DROP_COMMAND: &str = "stash.drop";

const APPLY_OPERATION: &str = "stash_apply";
const POP_OPERATION: &str = "stash_pop";
const DROP_OPERATION: &str = "stash_drop";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum StashCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = SAVE_ABOUT)]
    Save {
        #[arg(short, long, value_parser = crate::parse_text)]
        message: Option<String>,
        #[arg(long)]
        include_untracked: bool,
    },
    #[command(about = APPLY_ABOUT)]
    Apply { index: usize },
    #[command(about = POP_ABOUT)]
    Pop { index: usize },
    #[command(about = DROP_ABOUT)]
    Drop { index: usize },
}

pub async fn run(command: StashCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        StashCommand::List => list(target).await,
        StashCommand::Save { message, include_untracked } => {
            save(target, message, include_untracked).await
        }
        StashCommand::Apply { index } => apply(target, index).await,
        StashCommand::Pop { index } => pop(target, index).await,
        StashCommand::Drop { index } => drop_stash(target, index).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Stashes {}).await?;
    let ReadResult::Stashes(listing) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    Output::new(LIST_COMMAND, &result, views::stashes(listing))
}

async fn save(
    target: &Target,
    message: Option<String>,
    include_untracked: bool,
) -> Result<Output, Failure> {
    let request = StashSaveRequest { message, include_untracked, keep_index: false };
    let result = target.mutate(MutationOperation::SaveStash { request }).await?;
    let MutationResult::SaveStash(entry) = &result else {
        return Err(result_mismatch(SAVE_COMMAND));
    };
    Output::new(SAVE_COMMAND, &result, views::stash_saved(entry))
}

async fn apply(target: &Target, index: usize) -> Result<Output, Failure> {
    let oid = resolve_oid(target, index, APPLY_OPERATION).await?;
    let request = StashApplyRequest { index, oid, reinstate_index: false };
    let result = target.mutate(MutationOperation::ApplyStash { request }).await?;
    let MutationResult::ApplyStash(listing) = &result else {
        return Err(result_mismatch(APPLY_COMMAND));
    };
    Output::new(APPLY_COMMAND, &result, views::stashes(listing))
}

async fn pop(target: &Target, index: usize) -> Result<Output, Failure> {
    let oid = resolve_oid(target, index, POP_OPERATION).await?;
    let request = StashPopRequest { index, oid, reinstate_index: false };
    let result = target.mutate(MutationOperation::PopStash { request }).await?;
    let MutationResult::PopStash(listing) = &result else {
        return Err(result_mismatch(POP_COMMAND));
    };
    Output::new(POP_COMMAND, &result, views::stashes(listing))
}

async fn drop_stash(target: &Target, index: usize) -> Result<Output, Failure> {
    let oid = resolve_oid(target, index, DROP_OPERATION).await?;
    let request = StashDropRequest { index, oid };
    let result = target.mutate(MutationOperation::DropStash { request }).await?;
    let MutationResult::DropStash(listing) = &result else {
        return Err(result_mismatch(DROP_COMMAND));
    };
    Output::new(DROP_COMMAND, &result, views::stashes(listing))
}

async fn resolve_oid(
    target: &Target,
    index: usize,
    operation: &'static str,
) -> Result<String, Failure> {
    let result = target.read(ReadOperation::Stashes {}).await?;
    let ReadResult::Stashes(listing) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    let entry = listing.entries.iter().find(|entry| entry.index == index).ok_or_else(|| {
        Error::StashMutationRefused {
            operation,
            reason: StashMutationRefusal::IndexOutOfRange { index, count: listing.entries.len() },
        }
    })?;
    Ok(entry.oid.clone())
}
