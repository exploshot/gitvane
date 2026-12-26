use crate::interrupted;
use std::path::PathBuf;
use std::sync::Arc;

use clap::Args;
use gitvane_core::guarded_pull_request::{PreparedPullRequest, PullRequestProposal};
use gitvane_core::new_pull_request::PullRequestRequests;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, ErrorClass};
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::reads::ReadOperation;

use crate::commands::git::read_text_file;
use crate::commands::pr::linked_account;
use crate::commands::pr_action::CONFIRM_HELP;
use crate::commands::review_provider::{
    ProviderWritePreview, confirmation_token, require_confirmation,
};
use crate::commands::stack::stack_parent_branch;
use crate::commands::transport::TokenArgs;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;

const LOCAL_REF_PREFIX: &str = "refs/heads";
const CREATE_COMMAND: &str = "pr.create";
const PREVIEW_COMMAND: &str = "pr.create-preview";
const BODY_FILE_MAX_BYTES: usize = 262_144;
const DETACHED_HEAD: &str = "the head is detached; pass --head with a branch name";
const UNBORN_HEAD: &str = "the repository has no commits; pass --head with a branch name";
const BODY_FILE_UNREADABLE: &str = "the pull request body file could not be read";
const HEAD_HELP: &str = "Branch to open the pull request from; defaults to the current branch";
const BASE_HELP: &str =
    "Branch to merge into; defaults to the stack parent, else the default branch";
const TITLE_HELP: &str = "Pull request title";
const BODY_HELP: &str = "Pull request description";
const BODY_FILE_HELP: &str = "Read the pull request description from this file";
const DRAFT_HELP: &str = "Open the pull request as a draft";
const TEMPLATE_HELP: &str =
    "Describe from the repository's template, else from the commit messages";
const TEMPLATE_NAME_HELP: &str =
    "Describe from the template of this name in the repository's template folder";
const REVIEWER_HELP: &str = "Request this reviewer; repeat for several";
const LABEL_HELP: &str = "Set this label; repeat for several";
const REMOTE_HELP: &str = "Git remote that holds the head branch";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PullRequestCreateBinding {
    head_branch: String,
    base_branch: String,
    head_oid: String,
    draft: bool,
    repository: String,
    content_digest: String,
    reviewers: Vec<String>,
    labels: Vec<String>,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PullRequestCreateWriteArgs {
    #[arg(long, value_parser = crate::parse_text, help = BASE_HELP)]
    pub base: Option<String>,
    #[arg(long, default_value = "", help = BODY_HELP)]
    pub body: String,
    #[arg(long, help = DRAFT_HELP)]
    pub draft: bool,
    #[arg(long, value_parser = crate::parse_text, help = REMOTE_HELP)]
    pub remote_name: Option<String>,
    #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
    pub confirm: Option<String>,
    #[command(flatten)]
    pub token: TokenArgs,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PullRequestCreateArgs {
    #[arg(long, value_parser = crate::parse_text, help = HEAD_HELP)]
    pub head: Option<String>,
    #[arg(long, value_parser = crate::parse_text, help = TITLE_HELP)]
    pub title: String,
    #[arg(long, value_parser = crate::parse_path, conflicts_with = "body", help = BODY_FILE_HELP)]
    pub body_file: Option<PathBuf>,
    #[arg(long, conflicts_with_all = ["body", "body_file"], help = TEMPLATE_HELP)]
    pub template: bool,
    #[arg(long, value_parser = crate::parse_text, help = TEMPLATE_NAME_HELP)]
    #[arg(conflicts_with_all = ["body", "body_file"])]
    pub template_name: Option<String>,
    #[arg(long = "reviewer", value_parser = crate::parse_text, help = REVIEWER_HELP)]
    pub reviewers: Vec<String>,
    #[arg(long = "label", value_parser = crate::parse_text, help = LABEL_HELP)]
    pub labels: Vec<String>,
    #[command(flatten)]
    pub write: PullRequestCreateWriteArgs,
}

fn body_text(args: &PullRequestCreateArgs) -> Result<String, Failure> {
    let Some(path) = &args.body_file else {
        return Ok(args.write.body.clone());
    };
    read_text_file(path, BODY_FILE_MAX_BYTES, BODY_FILE_UNREADABLE)
}

fn content_digest(title: &str, body: &str) -> String {
    let mut hasher = Sha256::new();
    for part in [title, body] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

async fn head_branch(target: &Target, head: Option<String>) -> Result<String, Failure> {
    if let Some(head) = head {
        return Ok(head);
    }
    let status = target.read(ReadOperation::Status {}).await?.into_status()?;
    match (status.head.filter(|_| status.head_sha.is_some()), status.detached) {
        (Some(head), false) => Ok(head),
        (None, false) => Err(Error::Validation { reason: UNBORN_HEAD.to_owned() }.into()),
        _ => Err(Error::Validation { reason: DETACHED_HEAD.to_owned() }.into()),
    }
}

pub async fn run(
    target: &Target,
    local: &Local,
    sql: &Arc<store::SqlStore>,
    args: PullRequestCreateArgs,
) -> Result<Output, Failure> {
    let body = body_text(&args)?;
    let head_branch = head_branch(target, args.head.clone()).await?;
    let head_oid = target
        .read(ReadOperation::ResolveRevision {
            revision: format!("{LOCAL_REF_PREFIX}/{head_branch}"),
        })
        .await?
        .into_resolve_revision()?;
    let linked = linked_account(sql, local).await?;
    let token = args.write.token.provider_token(&linked.profile)?;
    let stack_parent = match args.write.base {
        Some(_) => None,
        None => stack_parent_branch(local, sql, &head_branch).await?,
    };
    let proposal = PullRequestProposal {
        head_branch,
        head_oid,
        base_branch: args.write.base,
        stack_parent,
        remote_name: args.write.remote_name,
        title: args.title,
        body,
        draft: args.write.draft,
    };
    let canonical_git_dir = local.admission()?.common().to_path_buf();
    let mut prepared =
        PreparedPullRequest::prepare(sql, linked, token, canonical_git_dir, None, proposal).await?;
    if args.template || args.template_name.is_some() {
        prepared.describe_from_repository(local.path(), args.template_name).await?;
    }
    let requests = PullRequestRequests { reviewers: args.reviewers, labels: args.labels };
    let confirm = args.write.confirm;
    preview_or_create(PREVIEW_COMMAND, CREATE_COMMAND, local, sql, prepared, requests, confirm)
        .await
}

pub(crate) async fn preview_or_create(
    preview_command: &'static str,
    create_command: &'static str,
    local: &Local,
    sql: &Arc<store::SqlStore>,
    prepared: PreparedPullRequest,
    requests: PullRequestRequests,
    confirm: Option<String>,
) -> Result<Output, Failure> {
    let creation = prepared.creation();
    let binding = PullRequestCreateBinding {
        head_branch: creation.head_branch.clone(),
        base_branch: creation.base_branch.clone(),
        head_oid: creation.head_oid.clone(),
        draft: creation.draft,
        repository: prepared.repository().to_owned(),
        content_digest: content_digest(&creation.title, &creation.body),
        reviewers: requests.reviewers.clone(),
        labels: requests.labels.clone(),
    };
    let Some(token) = confirm else {
        let token = confirmation_token(&binding)?;
        let text = format!(
            "{} -> {}\t{}\nconfirm\t{token}\n",
            views::sanitize(&binding.head_branch),
            views::sanitize(&binding.base_branch),
            views::sanitize(&creation.title),
        );
        let preview = ProviderWritePreview { request: binding, confirmation_token: token };
        return Output::new(preview_command, &preview, text);
    };
    require_confirmation(&token, &binding)?;
    interrupted::reaching(interrupted::PROVIDER);
    let created = prepared
        .with_requests(requests)
        .create(sql, |operation| local.stack_mutation(MutationInterruption::Unsupported, operation))
        .await?;
    let confirmed = created.confirmed;
    let mut text = match (&created.number, &created.web_url) {
        (Some(number), Some(url)) => format!("#{number}\t{}\n", views::sanitize(url)),
        _ => String::new(),
    };
    for line in created.detail.iter().chain(created.sync_error.iter()) {
        text.push_str(&format!("{}\n", views::sanitize(line)));
    }
    let output = Output::new(create_command, &created, text)?;
    if confirmed { Ok(output) } else { Ok(output.with_exit_class(ErrorClass::Conflict)) }
}
