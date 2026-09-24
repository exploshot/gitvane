use crate::commands::revision::resolve_revision;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_types::{TagAnnotation, TagCreateRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const CREATE_ABOUT: &str = "Create a tag";
const CREATE_COMMAND: &str = "tag.create";
const DEFAULT_TARGET: &str = "HEAD";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TagCommand {
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(value_parser = crate::parse_text)]
        name: String,
        #[arg(long, value_parser = crate::parse_text)]
        target: Option<String>,
        #[arg(short, long, value_parser = crate::parse_text)]
        message: Option<String>,
    },
}

pub async fn run(command: TagCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        TagCommand::Create { name, target: revision, message } => {
            create(target, name, revision, message).await
        }
    }
}

async fn create(
    target: &Target,
    name: String,
    revision: Option<String>,
    message: Option<String>,
) -> Result<Output, Failure> {
    let target_rev = match revision.as_deref() {
        Some(revision) => revision,
        None => DEFAULT_TARGET,
    };
    let target_oid = resolve_revision(target, CREATE_COMMAND, target_rev).await?;
    let annotation = message.map(|message| TagAnnotation { message });
    let request = TagCreateRequest { tag_name: name, target_oid, annotation };
    let result = target.mutate(MutationOperation::CreateTag { request }).await?;
    let MutationResult::CreateTag(outcome) = &result else {
        return Err(result_mismatch(CREATE_COMMAND));
    };
    Output::new(CREATE_COMMAND, &result, views::tag_created(outcome))
}
