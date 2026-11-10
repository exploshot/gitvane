use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_types::{RefDeleteRequest, RefSetRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const SET_ABOUT: &str = "Create or update a reference";
const DELETE_ABOUT: &str = "Delete a reference";
const SET_COMMAND: &str = "ref.set";
const DELETE_COMMAND: &str = "ref.delete";
const REF_HELP: &str = "Full reference name, such as refs/backup/main";
const REVISION_HELP: &str = "Revision the reference should point at";
const OLD_HELP: &str =
    "Refuse unless the reference currently has this object id (all zeros: must not exist)";
const ALLOW_PROTECTED_HELP: &str = "Allow HEAD, refs/heads/* and refs/tags/*";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RefCommand {
    #[command(about = SET_ABOUT)]
    Set {
        #[arg(help = REF_HELP, value_parser = crate::parse_text)]
        name: String,
        #[arg(help = REVISION_HELP, value_parser = crate::parse_text)]
        revision: String,
        #[arg(help = OLD_HELP, long, value_parser = crate::parse_text)]
        old: Option<String>,
        #[arg(help = ALLOW_PROTECTED_HELP, long)]
        allow_protected: bool,
    },
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(help = REF_HELP, value_parser = crate::parse_text)]
        name: String,
        #[arg(help = OLD_HELP, long, value_parser = crate::parse_text)]
        old: Option<String>,
        #[arg(help = ALLOW_PROTECTED_HELP, long)]
        allow_protected: bool,
    },
}

pub async fn run(command: RefCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        RefCommand::Set { name, revision, old, allow_protected } => {
            let new_oid = resolve_revision(target, SET_COMMAND, &revision).await?;
            let request =
                RefSetRequest { ref_name: name, new_oid, expected_old_oid: old, allow_protected };
            let result = target.mutate(MutationOperation::SetRef { request }).await?;
            let MutationResult::SetRef(outcome) = &result else {
                return Err(result_mismatch(SET_COMMAND));
            };
            Output::new(SET_COMMAND, &result, views::ref_set(outcome))
        }
        RefCommand::Delete { name, old, allow_protected } => {
            let request =
                RefDeleteRequest { ref_name: name, expected_old_oid: old, allow_protected };
            let result = target.mutate(MutationOperation::DeleteRef { request }).await?;
            let MutationResult::DeleteRef(outcome) = &result else {
                return Err(result_mismatch(DELETE_COMMAND));
            };
            Output::new(DELETE_COMMAND, &result, views::ref_deleted(outcome))
        }
    }
}
