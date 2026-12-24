use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const LIST_ABOUT: &str = "List discarded changes that can still be restored";
const RESTORE_ABOUT: &str = "Restore a discarded change";
const DELETE_ABOUT: &str = "Delete a discarded change for good";

const LIST_COMMAND: &str = "discard.list";
const RESTORE_COMMAND: &str = "discard.restore";
const DELETE_COMMAND: &str = "discard.delete";

const ID_HELP: &str = "Discard entry id, from `gv discard list`";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum DiscardCommand {
    #[command(about = LIST_ABOUT, long_flag = "list")]
    List,
    #[command(about = RESTORE_ABOUT)]
    Restore {
        #[arg(help = ID_HELP, value_parser = crate::parse_text)]
        id: String,
    },
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(help = ID_HELP, value_parser = crate::parse_text)]
        id: String,
    },
}

pub async fn run(command: DiscardCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        DiscardCommand::List => list(target).await,
        DiscardCommand::Restore { id } => restore(target, id).await,
        DiscardCommand::Delete { id } => delete(target, id).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Discards {}).await?;
    expect_read!(&result, Discards(listing), LIST_COMMAND);
    Output::new(LIST_COMMAND, &result, views::discards(listing))
}

async fn restore(target: &Target, id: String) -> Result<Output, Failure> {
    let result = target.mutate(MutationOperation::RestoreDiscard { id }).await?;
    expect_mutation!(&result, RestoreDiscard(outcome), RESTORE_COMMAND);
    Output::new(RESTORE_COMMAND, &result, views::discard_restored(outcome))
}

async fn delete(target: &Target, id: String) -> Result<Output, Failure> {
    let result = target.mutate(MutationOperation::DeleteDiscard { id: id.clone() }).await?;
    expect_mutation!(&result, DeleteDiscard(_), DELETE_COMMAND);
    Output::new(DELETE_COMMAND, &result, views::discard_deleted(&id))
}
