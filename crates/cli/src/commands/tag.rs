use crate::commands::revision::resolve_revision;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::Error;
use shared_types::{TagAnnotation, TagCreateRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List tags";
const DELETE_ABOUT: &str = "Delete a tag";
const CREATE_ABOUT: &str = "Create a tag";
const LIST_COMMAND: &str = "tag.list";
const DELETE_COMMAND: &str = "tag.delete";
const DELETE_OPERATION: &str = "delete_tag";
const CREATE_COMMAND: &str = "tag.create";
const DEFAULT_TARGET: &str = "HEAD";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TagCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(value_parser = crate::parse_text)]
        name: String,
    },
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(value_parser = crate::parse_text)]
        name: String,
        #[arg(long, value_parser = crate::parse_text)]
        target: Option<String>,
        #[arg(short, long, value_parser = crate::parse_text)]
        message: Option<String>,
        #[arg(short, long)]
        sign: bool,
    },
}

pub async fn run(command: TagCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        TagCommand::List => {
            let result = target.read(ReadOperation::Tags {}).await?;
            let ReadResult::Tags(tags) = &result else {
                return Err(result_mismatch(LIST_COMMAND));
            };
            Output::new(LIST_COMMAND, &result, views::tags(tags))
        }
        TagCommand::Delete { name } => {
            let result = target.mutate(MutationOperation::DeleteTag { name: name.clone() }).await?;
            let MutationResult::DeleteTag(outcome) = &result else {
                return Err(result_mismatch(DELETE_COMMAND));
            };
            if outcome.exit_code != crate::reply::EXIT_SUCCESS {
                return Err(Failure::GitProcess {
                    error: Box::new(Error::Git {
                        operation: DELETE_OPERATION,
                        detail: outcome.stderr.trim().to_owned(),
                    }),
                    exit_code: outcome.exit_code,
                    stdout: outcome.stdout.clone(),
                    stderr: outcome.stderr.clone(),
                });
            }
            Output::new(DELETE_COMMAND, &result, views::tag_deleted(&name))
        }
        TagCommand::Create { name, target: revision, message, sign } => {
            create(target, name, revision, message, sign).await
        }
    }
}

async fn create(
    target: &Target,
    name: String,
    revision: Option<String>,
    message: Option<String>,
    sign: bool,
) -> Result<Output, Failure> {
    let target_rev = match revision.as_deref() {
        Some(revision) => revision,
        None => DEFAULT_TARGET,
    };
    let target_oid = resolve_revision(target, CREATE_COMMAND, target_rev).await?;
    let annotation = message.map(|message| TagAnnotation { message });
    let request = TagCreateRequest { tag_name: name, target_oid, annotation, sign };
    let result = target.mutate(MutationOperation::CreateTag { request }).await?;
    let MutationResult::CreateTag(outcome) = &result else {
        return Err(result_mismatch(CREATE_COMMAND));
    };
    Output::new(CREATE_COMMAND, &result, views::tag_created(outcome))
}
