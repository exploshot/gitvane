use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_COMMAND: &str = "submodule.list";
const INSPECT_COMMAND: &str = "submodule.inspect";
const INIT_COMMAND: &str = "submodule.init";
const SYNC_URL_COMMAND: &str = "submodule.sync-url";
const UPDATE_COMMAND: &str = "submodule.update";
const REMOVE_COMMAND: &str = "submodule.remove";
const INIT_COMPLETE: &str = "Initialized submodule";
const SYNC_URL_COMPLETE: &str = "Synchronized submodule URL";
const UPDATE_COMPLETE: &str = "Updated submodule";
const REMOVE_COMPLETE: &str = "Removed submodule";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum SubmoduleCommand {
    #[command(about = "List submodules")]
    List,
    #[command(about = "Inspect a submodule")]
    Inspect {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = "Initialize a submodule")]
    Init {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = "Synchronize a submodule URL from .gitmodules")]
    SyncUrl {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = "Update a submodule to its recorded commit")]
    Update {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = "Remove a submodule")]
    Remove {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
}

pub async fn run(command: SubmoduleCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        SubmoduleCommand::List => {
            let result = target.read(ReadOperation::Submodules {}).await?;
            let ReadResult::Submodules(listing) = &result else {
                return Err(result_mismatch(LIST_COMMAND));
            };
            Output::new(LIST_COMMAND, &result, views::submodules(listing))
        }
        SubmoduleCommand::Inspect { path } => {
            let submodule_path = target.path_argument(&path)?;
            let result = target.read(ReadOperation::SubmoduleInspection { submodule_path }).await?;
            let ReadResult::SubmoduleInspection(inspection) = &result else {
                return Err(result_mismatch(INSPECT_COMMAND));
            };
            Output::new(INSPECT_COMMAND, &result, views::submodule_inspect(inspection))
        }
        SubmoduleCommand::Init { path } => {
            mutate(target, path, INIT_COMMAND, INIT_COMPLETE, |submodule_path| {
                MutationOperation::InitSubmodule { submodule_path }
            })
            .await
        }
        SubmoduleCommand::SyncUrl { path } => {
            mutate(target, path, SYNC_URL_COMMAND, SYNC_URL_COMPLETE, |submodule_path| {
                MutationOperation::SyncSubmoduleUrl { submodule_path }
            })
            .await
        }
        SubmoduleCommand::Update { path } => {
            mutate(target, path, UPDATE_COMMAND, UPDATE_COMPLETE, |submodule_path| {
                MutationOperation::UpdateSubmoduleToRecordedCommit { submodule_path }
            })
            .await
        }
        SubmoduleCommand::Remove { path } => {
            mutate(target, path, REMOVE_COMMAND, REMOVE_COMPLETE, |submodule_path| {
                MutationOperation::RemoveSubmodule { submodule_path }
            })
            .await
        }
    }
}

async fn mutate(
    target: &Target,
    path: String,
    command: &'static str,
    complete: &'static str,
    operation: impl FnOnce(String) -> MutationOperation,
) -> Result<Output, Failure> {
    let submodule_path = target.path_argument(&path)?;
    let result = target.mutate(operation(submodule_path.clone())).await?;
    let matched = matches!(
        (&result, command),
        (MutationResult::InitSubmodule(_), INIT_COMMAND)
            | (MutationResult::SyncSubmoduleUrl(_), SYNC_URL_COMMAND)
            | (MutationResult::UpdateSubmoduleToRecordedCommit(_), UPDATE_COMMAND)
            | (MutationResult::RemoveSubmodule(_), REMOVE_COMMAND)
    );
    if !matched {
        return Err(result_mismatch(command));
    }
    let human = format!("{complete} {}\n", views::sanitize(&submodule_path));
    Output::new(command, &result, human)
}
