use super::git::loss_text;
use super::transport::TokenArgs;
use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, Output, expect_mutation, expect_read, expect_variant};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_types::{
    DeleteRemoteBranchRequest, DestructiveOperation, TAG_REF_PREFIX, TagAnnotation,
    TagCreateRequest,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::{TransportOperation, TransportResult};

const LIST_ABOUT: &str = "List tags";
const DELETE_ABOUT: &str = "Delete a tag";
const CREATE_ABOUT: &str = "Create a tag";
const LIST_COMMAND: &str = "tag.list";
const DELETE_COMMAND: &str = "tag.delete";
const CREATE_COMMAND: &str = "tag.create";
const DEFAULT_TARGET: &str = "HEAD";
const REF_NOT_FOUND_CODE: &str = "git_ref_not_found";
const KEPT_AT_REMOTES: &str = "A remote that has this tag brings it back with the next fetch; --remote-name deletes it there too.";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TagCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(help = "Tag to delete", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "Delete the tag at this remote too", long, value_name = "REMOTE", value_parser = crate::parse_text)]
        remote_name: Option<String>,
        #[command(flatten)]
        token: TokenArgs,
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
            expect_read!(&result, Tags(tags), LIST_COMMAND);
            let truncated = tags.len() == git_engine::TAG_LIST_LIMIT;
            let output = Output::new(LIST_COMMAND, &result, views::tags(tags))?;
            Ok(output.with_warning(truncated.then(|| git_engine::TAGS_TRUNCATED_NOTICE.to_owned())))
        }
        TagCommand::Delete { name, remote_name, token } => {
            delete(target, name, remote_name, &token).await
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
    expect_mutation!(&result, CreateTag(outcome), CREATE_COMMAND);
    Output::new(CREATE_COMMAND, &result, views::tag_created(outcome))
}

async fn delete(
    target: &Target,
    name: String,
    remote_name: Option<String>,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let note = match remote_name {
        Some(remote) => delete_at_remote(target, &name, remote, token).await?,
        None => KEPT_AT_REMOTES.to_owned(),
    };
    let loss = loss_text(target, DestructiveOperation::DeleteTag { name: name.clone() }).await;
    let result = target.mutate(MutationOperation::DeleteTag { name: name.clone() }).await.map_err(
        |failure| match failure {
            Failure::Local(error) => {
                Failure::LocalWithWarning { error: Box::new(error), warning: note.clone() }
            }
            other => other,
        },
    )?;
    expect_mutation!(&result, DeleteTag(_), DELETE_COMMAND);
    let output = Output::new(DELETE_COMMAND, &result, views::tag_deleted(&name))?;
    Ok(output.with_warning(Some(format!("{loss}\n{note}"))))
}

async fn delete_at_remote(
    target: &Target,
    name: &str,
    remote_name: String,
    token: &TokenArgs,
) -> Result<String, Failure> {
    let result = target.read(ReadOperation::TagObject { name: name.to_owned() }).await?;
    expect_read!(&result, TagObject(local), DELETE_COMMAND);
    let reference = format!("{TAG_REF_PREFIX}{name}");
    let at_remote = match tip(target, &remote_name, &reference, token).await {
        Ok(object) => object,
        Err(failure) if failure.code() == REF_NOT_FOUND_CODE => {
            return Ok(format!("{remote_name} had no tag {name}."));
        }
        Err(failure) => return Err(failure),
    };
    if at_remote != *local {
        let reason = format!(
            "the tag {name} at {remote_name} is another object ({at_remote}) than the local one ({local}); nothing was deleted"
        );
        return Err(shared_errors::Error::Validation { reason }.into());
    }
    let done = format!("Deleted {reference} at {remote_name} too.");
    let request = DeleteRemoteBranchRequest {
        remote_name,
        branch_name: reference,
        expected_remote_oid: Some(at_remote),
    };
    target.transport(TransportOperation::DeleteRemoteBranch { request }, token).await?;
    Ok(done)
}

async fn tip(
    target: &Target,
    remote_name: &str,
    reference: &str,
    token: &TokenArgs,
) -> Result<String, Failure> {
    let operation = TransportOperation::RemoteTip {
        remote_name: remote_name.to_owned(),
        branch_name: reference.to_owned(),
    };
    let response = target.transport(operation, token).await?;
    expect_variant!(&response.result, TransportResult::RemoteTip(oid), DELETE_COMMAND);
    Ok(oid.clone())
}
