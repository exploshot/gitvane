use crate::commands::revision::resolve_revision;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_types::{TagAnnotation, TagCreateRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List tags";
const DELETE_ABOUT: &str = "Delete a tag";
const CREATE_ABOUT: &str = "Create a tag";
const LIST_COMMAND: &str = "tag.list";
const DELETE_COMMAND: &str = "tag.delete";
const CREATE_COMMAND: &str = "tag.create";
const DEFAULT_TARGET: &str = "HEAD";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TagCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(help = "Tag to delete", value_parser = crate::parse_text)]
        name: String,
    },
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(help = "Name of the new tag", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "Revision to tag (defaults to HEAD)", long, value_parser = crate::parse_text)]
        target: Option<String>,
        #[arg(help = "Create an annotated tag with this message", short, long, value_parser = crate::parse_text)]
        message: Option<String>,
        #[arg(help = "Sign the annotated tag", short, long)]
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
            let MutationResult::DeleteTag(()) = &result else {
                return Err(result_mismatch(DELETE_COMMAND));
            };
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
