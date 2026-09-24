use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::Error;
use shared_types::{TagAnnotation, TagCreateRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const CREATE_ABOUT: &str = "Create a tag";
const CREATE_COMMAND: &str = "tag.create";
const DEFAULT_TARGET: &str = "HEAD";
const HEAD_COMMIT_MISSING: &str = "HEAD has no commit to tag";
const UNKNOWN_REVISION: &str = "unknown revision";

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
    let target_oid = resolve_rev(target, target_rev).await?;
    let annotation = message.map(|message| TagAnnotation { message });
    let request = TagCreateRequest { tag_name: name, target_oid, annotation };
    let result = target.mutate(MutationOperation::CreateTag { request }).await?;
    let MutationResult::CreateTag(outcome) = &result else {
        return Err(result_mismatch(CREATE_COMMAND));
    };
    Output::new(CREATE_COMMAND, &result, views::tag_created(outcome))
}

async fn resolve_rev(target: &Target, rev: &str) -> Result<String, Failure> {
    if is_full_oid(rev) {
        return Ok(rev.to_owned());
    }
    if rev == DEFAULT_TARGET {
        let result = target.read(ReadOperation::Status {}).await?;
        let ReadResult::Status(status) = &result else {
            return Err(result_mismatch(CREATE_COMMAND));
        };
        return status
            .head_sha
            .clone()
            .ok_or_else(|| Error::Validation { reason: HEAD_COMMIT_MISSING.to_owned() }.into());
    }
    let result = target.read(ReadOperation::Branches {}).await?;
    let ReadResult::Branches(branches) = &result else {
        return Err(result_mismatch(CREATE_COMMAND));
    };
    branches
        .iter()
        .find(|branch| branch.name == rev || branch.full_name == rev)
        .map(|branch| branch.target_sha.clone())
        .ok_or_else(|| Error::Validation { reason: format!("{UNKNOWN_REVISION}: {rev}") }.into())
}

fn is_full_oid(value: &str) -> bool {
    value.len() == 40 && value.chars().all(|character| character.is_ascii_hexdigit())
}
