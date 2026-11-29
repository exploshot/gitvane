use std::path::PathBuf;
use std::sync::Arc;

use clap::Args;
use gitvane_core::cli_provider::PullRequestCreation;
use gitvane_core::repository_provider_links::{
    RemoteBranchReviewSnapshotOutcome, ports_match, provider_origin_port,
    snapshot_remote_branch_review_at, start_refused,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, ErrorClass, PullRequestStartRejection};
use shared_types::RemoteBranchReviewUnavailableReason;
use workspace_runtime::reads::ReadOperation;

use crate::commands::git::read_bounded;
use crate::commands::pr::linked_account;
use crate::commands::pr_action::{CONFIRM_HELP, DEFAULT_REMOTE_NAME};
use crate::commands::review_provider::{
    ProviderWritePreview, confirmation_token, confirmed_provider_write, linked_repository_link,
    require_confirmation,
};
use crate::commands::stack::{blocking, stack_parent_branch};
use crate::commands::transport::TokenArgs;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;

const CREATE_COMMAND: &str = "pr.create";
const PREVIEW_COMMAND: &str = "pr.create-preview";
const REMOTE_REF_PREFIX: &str = "refs/remotes";
const LOCAL_REF_PREFIX: &str = "refs/heads";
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
const REMOTE_HELP: &str = "Git remote that holds the head branch";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PullRequestCreateBinding {
    head_branch: String,
    base_branch: String,
    head_oid: String,
    draft: bool,
    content_digest: String,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PullRequestCreateArgs {
    #[arg(long, value_parser = crate::parse_text, help = HEAD_HELP)]
    pub head: Option<String>,
    #[arg(long, value_parser = crate::parse_text, help = BASE_HELP)]
    pub base: Option<String>,
    #[arg(long, value_parser = crate::parse_text, help = TITLE_HELP)]
    pub title: String,
    #[arg(long, default_value = "", conflicts_with = "body_file", help = BODY_HELP)]
    pub body: String,
    #[arg(long, value_parser = crate::parse_path, help = BODY_FILE_HELP)]
    pub body_file: Option<PathBuf>,
    #[arg(long, help = DRAFT_HELP)]
    pub draft: bool,
    #[arg(long, value_parser = crate::parse_text, default_value = DEFAULT_REMOTE_NAME, help = REMOTE_HELP)]
    pub remote_name: String,
    #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
    pub confirm: Option<String>,
    #[command(flatten)]
    pub token: TokenArgs,
}

fn body_text(args: &PullRequestCreateArgs) -> Result<String, Failure> {
    let Some(path) = &args.body_file else {
        return Ok(args.body.clone());
    };
    let file = std::fs::File::open(path)
        .map_err(|_| Error::Validation { reason: BODY_FILE_UNREADABLE.to_owned() })?;
    read_bounded(file, BODY_FILE_MAX_BYTES)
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
    match (status.head, status.detached) {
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
    let connection = linked.connect(args.token.provider_token(&linked.profile)?)?;
    let base_branch = match args.base.clone() {
        Some(base) => base,
        None => match stack_parent_branch(local, sql, &head_branch).await? {
            Some(parent) => parent,
            None => linked.default_branch(sql, &connection).await?,
        },
    };
    if head_branch == base_branch {
        return Err(start_refused(PullRequestStartRejection::DefaultBranch));
    }
    let remote_ref = format!("{REMOTE_REF_PREFIX}/{}/{head_branch}", args.remote_name);
    let remotes = target.read(ReadOperation::Remotes {}).await?.into_list_remotes()?;
    if !remotes.iter().any(|remote| remote.name == args.remote_name) {
        return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
    }
    let common = local.admission()?.common().to_path_buf();
    let snapshot = blocking(move || snapshot_remote_branch_review_at(&common, remote_ref)).await?;
    let snapshot = match snapshot {
        RemoteBranchReviewSnapshotOutcome::Snapshot(snapshot) => snapshot,
        RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
        ) => return Err(start_refused(PullRequestStartRejection::StaleRemoteBranch)),
        RemoteBranchReviewSnapshotOutcome::Unavailable(_) => {
            return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
        }
    };
    if snapshot.observed_oid != head_oid {
        return Err(start_refused(PullRequestStartRejection::StaleRemoteBranch));
    }
    let remote = providers::parse_remote_repository_identity(&snapshot.remote_url)
        .map_err(|_| start_refused::<Failure>(PullRequestStartRejection::RemoteNotLinked))?;
    if store::ProviderHost::parse(remote.host())? != linked.account.host
        || !ports_match(
            remote.port(),
            provider_origin_port(&linked.account.origin)?,
            remote.is_ssh(),
        )
        || !remote.full_path().eq_ignore_ascii_case(&linked.full_path)
    {
        return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
    }
    let binding = PullRequestCreateBinding {
        head_branch: head_branch.clone(),
        base_branch: base_branch.clone(),
        head_oid: head_oid.clone(),
        draft: args.draft,
        content_digest: content_digest(&args.title, &body),
    };
    if let Some(token) = &args.confirm {
        require_confirmation(token, &binding)?;
    } else {
        let token = confirmation_token(&binding)?;
        let text = format!(
            "{} -> {}\t{}\nconfirm\t{token}\n",
            views::sanitize(&head_branch),
            views::sanitize(&base_branch),
            views::sanitize(&args.title),
        );
        let preview = ProviderWritePreview { request: binding, confirmation_token: token };
        return Output::new(PREVIEW_COMMAND, &preview, text);
    }
    let request = PullRequestCreation {
        head_branch,
        base_branch,
        head_oid,
        title: args.title,
        body,
        draft: args.draft,
    };
    let cached = linked.cached_repository(sql).await?;
    let expected_link = linked_repository_link(sql, local, &cached).await?;
    let created = confirmed_provider_write(Arc::clone(sql), local, expected_link, cached, {
        let sql = Arc::clone(sql);
        move || async move { linked.create_pull_request(&sql, &connection, &request).await }
    })
    .await?;
    let confirmed = created.confirmed;
    let mut text = match (&created.number, &created.web_url) {
        (Some(number), Some(url)) => format!("#{number}\t{}\n", views::sanitize(url)),
        _ => String::new(),
    };
    for line in created.detail.iter().chain(created.sync_error.iter()) {
        text.push_str(&format!("{}\n", views::sanitize(line)));
    }
    let output = Output::new(CREATE_COMMAND, &created, text)?;
    if confirmed { Ok(output) } else { Ok(output.with_exit_class(ErrorClass::Conflict)) }
}
