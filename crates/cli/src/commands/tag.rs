use super::git::loss_text;
use super::transport::TokenArgs;
use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, Output, expect_mutation, expect_read, expect_variant};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_types::{
    DeleteRemoteBranchRequest, DestructiveOperation, TagAnnotation, TagCreateRequest,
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
const TAG_REF_PREFIX: &str = "refs/tags/";
const REF_NOT_FOUND_CODE: &str = "git_ref_not_found";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TagCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(help = "Tag to delete", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "Delete the tag at this remote too", long, value_name = "REMOTE", value_parser = crate::parse_text)]
        remote: Option<String>,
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
            Output::new(LIST_COMMAND, &result, views::tags(tags))
        }
        TagCommand::Delete { name, remote, token } => delete(target, name, remote, &token).await,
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
    remote: Option<String>,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let reference = format!("{TAG_REF_PREFIX}{name}");
    let at_remote = match remote {
        Some(remote_name) => Some(DeleteRemoteBranchRequest {
            expected_remote_oid: Some(tip(target, &remote_name, &reference, token).await?),
            remote_name,
            branch_name: reference.clone(),
        }),
        None => None,
    };
    let loss = loss_text(target, DestructiveOperation::DeleteTag { name: name.clone() }).await;
    let result = target.mutate(MutationOperation::DeleteTag { name: name.clone() }).await?;
    expect_mutation!(&result, DeleteTag(()), DELETE_COMMAND);
    let note = match at_remote {
        Some(request) => {
            let remote_name = request.remote_name.clone();
            target.transport(TransportOperation::DeleteRemoteBranch { request }, token).await?;
            format!("Deleted {reference} at {remote_name} too.")
        }
        None => kept_at_remotes(target, &reference, token).await?,
    };
    let output = Output::new(DELETE_COMMAND, &result, views::tag_deleted(&name))?;
    Ok(output.with_warning(Some(format!("{loss}\n{note}").trim_end().to_owned())))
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

async fn kept_at_remotes(
    target: &Target,
    reference: &str,
    token: &TokenArgs,
) -> Result<String, Failure> {
    let result = target.read(ReadOperation::Remotes {}).await?;
    expect_read!(&result, Remotes(remotes), DELETE_COMMAND);
    let mut note = String::new();
    for remote in remotes {
        let name = views::sanitize(&remote.name);
        match tip(target, &remote.name, reference, token).await {
            Ok(_) => note.push_str(&format!(
                "{name} still has this tag and the next fetch brings it back; --remote {name} deletes it there too.\n"
            )),
            Err(failure) if failure.code() == REF_NOT_FOUND_CODE => {}
            Err(failure) => {
                note.push_str(&format!("{name} could not be asked: {}\n", failure.message()))
            }
        }
    }
    Ok(note)
}
