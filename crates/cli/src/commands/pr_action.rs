use std::sync::Arc;

use clap::Args;
use gitvane_core::provider_commands::run_provider_pull_request_action_impl;
use gitvane_core::provider_service::{
    ProviderService, merge_options_on_provider, reviewer_candidates_on_provider,
};
use gitvane_core::review_checkout::{PullRequestToCheckOut, plan_pull_request_for_checkout};
use serde::Serialize;
use shared_errors::Error;
use shared_types::provider::{
    ProviderKind, ProviderMergeMethod, ProviderMergeMode, ProviderPullRequestAction,
    ProviderPullRequestActionRequest, ProviderRepository,
};
use shared_types::{
    CheckoutRefusalReason, CheckoutRequest, FetchOutcome, FetchRequest, PullRequestBranch,
    PullRequestBranchRequest,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::pull_request_checkout::{
    PullRequestCheckoutHost, run_pull_request_checkout,
};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::TransportOperation;

use crate::commands::pr::{linked_account, provider_service};
use crate::commands::review::parse_payload;
use crate::commands::review_provider::{
    confirmed_provider_write, confirmed_receipt_output, linked_write_link, numbered_write_preview,
    require_confirmation, require_current_head,
};
use crate::commands::transport::TokenArgs;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;

const INVALID_REPOSITORY: &str = "pull request repository is invalid";
const CHECKOUT_COMMAND: &str = "pr.checkout";
const MERGE_OPTIONS_COMMAND: &str = "pr.merge-options";
const PAST_TRAIN_WARNING: &str = "GitLab merges at once, without testing this change together \
                                  with the changes on the merge train. The target branch may break.";
const REVIEWERS_COMMAND: &str = "pr.reviewers";
const CHECKOUT_DIRTY: &str = "pull request checkout refused: the working tree has local changes";
const REPOSITORY_HELP: &str = "Provider repository as JSON";
const NUMBER_HELP: &str = "Pull request number";
const EXPECTED_HEAD_HELP: &str = "Commit expected at the pull request head";
pub(crate) const CONFIRM_HELP: &str = "Confirmation token from the preview";
const REMOTE_NAME_HELP: &str =
    "Git remote that serves the pull request refs; by default the base repository's";

#[derive(Debug, Clone, Copy)]
pub struct ActionNames {
    pub command: &'static str,
    pub preview: &'static str,
}

pub const MERGE_NAMES: ActionNames =
    ActionNames { command: "pr.merge", preview: "pr.merge-preview" };
pub const ENABLE_AUTO_MERGE_NAMES: ActionNames =
    ActionNames { command: "pr.enable-auto-merge", preview: "pr.enable-auto-merge-preview" };
pub const DISABLE_AUTO_MERGE_NAMES: ActionNames =
    ActionNames { command: "pr.disable-auto-merge", preview: "pr.disable-auto-merge-preview" };
pub const ENQUEUE_NAMES: ActionNames =
    ActionNames { command: "pr.enqueue", preview: "pr.enqueue-preview" };
pub const DEQUEUE_NAMES: ActionNames =
    ActionNames { command: "pr.dequeue", preview: "pr.dequeue-preview" };
pub const CLOSE_NAMES: ActionNames =
    ActionNames { command: "pr.close", preview: "pr.close-preview" };
pub const REOPEN_NAMES: ActionNames =
    ActionNames { command: "pr.reopen", preview: "pr.reopen-preview" };
pub const READY_NAMES: ActionNames =
    ActionNames { command: "pr.ready", preview: "pr.ready-preview" };
pub const DRAFT_NAMES: ActionNames =
    ActionNames { command: "pr.draft", preview: "pr.draft-preview" };
pub const RERUN_CHECKS_NAMES: ActionNames =
    ActionNames { command: "pr.rerun-checks", preview: "pr.rerun-checks-preview" };
pub const RERUN_JOB_NAMES: ActionNames =
    ActionNames { command: "pr.rerun-job", preview: "pr.rerun-job-preview" };
pub const REQUEST_REVIEWERS_NAMES: ActionNames =
    ActionNames { command: "pr.request-reviewers", preview: "pr.request-reviewers-preview" };
pub const REMOVE_REVIEWERS_NAMES: ActionNames =
    ActionNames { command: "pr.remove-reviewers", preview: "pr.remove-reviewers-preview" };
pub const LABELS_NAMES: ActionNames =
    ActionNames { command: "pr.labels", preview: "pr.labels-preview" };

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PullRequestWriteArgs {
    #[arg(long, value_parser = crate::parse_text, help = REPOSITORY_HELP)]
    pub repository: String,
    #[arg(long, help = NUMBER_HELP)]
    pub number: u64,
    #[arg(long, value_parser = crate::parse_text, help = EXPECTED_HEAD_HELP)]
    pub expected_head: String,
    #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
    pub confirm: Option<String>,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PullRequestMergeOptionsArgs {
    #[arg(long, value_parser = crate::parse_text, help = REPOSITORY_HELP)]
    pub repository: String,
    #[arg(long, help = NUMBER_HELP)]
    pub number: u64,
    #[arg(long, value_parser = crate::parse_text, help = EXPECTED_HEAD_HELP)]
    pub expected_head: String,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PullRequestReviewersArgs {
    #[arg(long, value_parser = crate::parse_text, help = REPOSITORY_HELP)]
    pub repository: String,
    #[arg(value_parser = crate::parse_text, help = "Part of a login or name")]
    pub query: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct MergeOptionsReport {
    state: &'static str,
    methods: Vec<ProviderMergeMethod>,
    admin_direct: bool,
    fast_forward: bool,
    read_only: bool,
}

async fn linked_service(
    local: &Local,
    sql: &Arc<store::SqlStore>,
    repository: &ProviderRepository,
) -> Result<ProviderService, Failure> {
    let linked = linked_account(sql, local).await?;
    let cached = linked.cached_repository(sql).await?;
    linked_write_link(sql, local, &linked, &cached, repository).await?;
    let service = provider_service(sql)?;
    service.restore().await?;
    Ok(service)
}

pub async fn run_reviewers(
    local: &Local,
    sql: &Arc<store::SqlStore>,
    args: PullRequestReviewersArgs,
) -> Result<Output, Failure> {
    let repository: ProviderRepository = parse_payload(&args.repository, INVALID_REPOSITORY)?;
    let service = linked_service(local, sql, &repository).await?;
    let candidates = reviewer_candidates_on_provider(&service, repository, &args.query).await?;
    let text = candidates
        .iter()
        .map(|candidate| match &candidate.name {
            Some(name) => {
                format!("{}\t{}\n", views::sanitize(&candidate.login), views::sanitize(name))
            }
            None => format!("{}\n", views::sanitize(&candidate.login)),
        })
        .collect::<String>();
    Output::new(REVIEWERS_COMMAND, &candidates, text)
}

pub async fn run_merge_options(
    local: &Local,
    sql: &Arc<store::SqlStore>,
    args: PullRequestMergeOptionsArgs,
) -> Result<Output, Failure> {
    let repository: ProviderRepository = parse_payload(&args.repository, INVALID_REPOSITORY)?;
    let service = linked_service(local, sql, &repository).await?;
    let options =
        merge_options_on_provider(&service, repository, args.number, &args.expected_head).await?;
    let text = views::merge_options(&options);
    let report = MergeOptionsReport {
        state: views::merge_state(options.mode),
        methods: options.methods,
        admin_direct: options.admin_direct,
        fast_forward: options.fast_forward,
        read_only: options.read_only,
    };
    Output::new(MERGE_OPTIONS_COMMAND, &report, text)
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PullRequestCheckoutArgs {
    #[arg(long, value_parser = crate::parse_text, help = REPOSITORY_HELP)]
    pub repository: String,
    #[arg(long, help = NUMBER_HELP)]
    pub number: u64,
    #[arg(long, value_parser = crate::parse_text, help = EXPECTED_HEAD_HELP)]
    pub expected_head: String,
    #[arg(long, value_parser = crate::parse_text, help = REMOTE_NAME_HELP)]
    pub remote_name: Option<String>,
    #[command(flatten)]
    pub token: TokenArgs,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PullRequestCheckoutReport {
    branch_name: String,
    head_oid: String,
    note: Option<String>,
}

pub async fn run_action(
    local: &Local,
    sql: &Arc<store::SqlStore>,
    args: PullRequestWriteArgs,
    action: ProviderPullRequestAction,
    names: ActionNames,
) -> Result<Output, Failure> {
    let repository: ProviderRepository = parse_payload(&args.repository, INVALID_REPOSITORY)?;
    let request = ProviderPullRequestActionRequest {
        repository,
        number: args.number,
        expected_head: args.expected_head,
        action,
    };
    if let Some(token) = &args.confirm {
        require_confirmation(token, &request)?;
    }
    let service = Arc::new(provider_service(sql)?);
    service.restore().await?;
    let linked = linked_account(sql, local).await?;
    let cached = linked.cached_repository(sql).await?;
    let expected_link =
        linked_write_link(sql, local, &linked, &cached, &request.repository).await?;
    let detail =
        require_current_head(&service, &request.repository, request.number, &request.expected_head)
            .await?;
    let past_train = past_merge_train(&service, linked.profile.account.kind, &request).await?;
    if args.confirm.is_none() {
        let (number, title) = (detail.request.number, &detail.request.title);
        let preview = numbered_write_preview(names.preview, request, number, title)?;
        return Ok(preview.with_warning(past_train));
    }
    let receipt =
        confirmed_provider_write(
            Arc::clone(sql),
            local,
            expected_link,
            cached,
            move || async move {
                run_provider_pull_request_action_impl(service.as_ref(), request).await
            },
        )
        .await?;
    let output =
        confirmed_receipt_output(names.command, &receipt, receipt.confirmed, &receipt.detail)?;
    Ok(output.with_warning(past_train))
}

async fn past_merge_train(
    service: &ProviderService,
    kind: ProviderKind,
    request: &ProviderPullRequestActionRequest,
) -> Result<Option<String>, Failure> {
    if !matches!(request.action, ProviderPullRequestAction::Merge { .. })
        || kind != ProviderKind::GitLab
    {
        return Ok(None);
    }
    let repository = request.repository.clone();
    let options =
        merge_options_on_provider(service, repository, request.number, &request.expected_head)
            .await?;
    Ok((options.mode == ProviderMergeMode::Enqueue).then(|| PAST_TRAIN_WARNING.to_owned()))
}

struct CliCheckoutHost<'a> {
    target: &'a Target,
    token: &'a TokenArgs,
}

impl PullRequestCheckoutHost for CliCheckoutHost<'_> {
    type Failure = Failure;

    async fn fetch(&self, request: FetchRequest) -> Result<FetchOutcome, Failure> {
        let response =
            self.target.transport(TransportOperation::Fetch { request }, self.token).await?;
        Ok(response.result.into_fetch_remote()?)
    }

    async fn resolve(&self, revision: String) -> Result<String, Failure> {
        let result = self.target.read(ReadOperation::ResolveRevision { revision }).await?;
        Ok(result.into_resolve_revision()?)
    }

    async fn prepare_branch(
        &self,
        request: PullRequestBranchRequest,
    ) -> Result<PullRequestBranch, Failure> {
        let operation = MutationOperation::PreparePullRequestBranch { request };
        Ok(self.target.mutate(operation).await?.into_prepare_pull_request_branch()?)
    }

    async fn checkout(&self, request: CheckoutRequest) -> Result<(), Failure> {
        let outcome = self
            .target
            .mutate(MutationOperation::Checkout { request })
            .await?
            .into_checkout_branch()?;
        match outcome.refusal_reason {
            None => Ok(()),
            Some(CheckoutRefusalReason::DirtyWorktree) => {
                Err(Error::Validation { reason: CHECKOUT_DIRTY.to_owned() }.into())
            }
        }
    }
}

pub async fn run_checkout(
    target: &Target,
    local: &Local,
    sql: &Arc<store::SqlStore>,
    args: PullRequestCheckoutArgs,
) -> Result<Output, Failure> {
    let repository: ProviderRepository = parse_payload(&args.repository, INVALID_REPOSITORY)?;
    let service = provider_service(sql)?;
    service.restore().await?;
    let linked = linked_account(sql, local).await?;
    let cached = linked.cached_repository(sql).await?;
    linked_write_link(sql, local, &linked, &cached, &repository).await?;
    let detail =
        require_current_head(&service, &repository, args.number, &args.expected_head).await?;
    let remotes = target.read(ReadOperation::Remotes {}).await?.into_list_remotes()?;
    let checkout = PullRequestToCheckOut {
        provider: linked.profile.account.kind,
        repository,
        number: args.number,
        expected_head: detail.request.head_oid,
        remote_name: args.remote_name,
    };
    let plan = plan_pull_request_for_checkout(&service, &remotes, checkout).await?;
    let host = CliCheckoutHost { target, token: &args.token };
    let checked_out = run_pull_request_checkout(&host, &plan).await?;
    let note = checked_out.note();
    let mut text = format!(
        "{}\t{}\n",
        views::sanitize(&checked_out.branch.branch_name),
        plan.request.head_oid
    );
    if let Some(note) = &note {
        text.push_str(&format!("{}\n", views::sanitize(note)));
    }
    let report = PullRequestCheckoutReport {
        branch_name: checked_out.branch.branch_name,
        head_oid: plan.request.head_oid,
        note,
    };
    Output::new(CHECKOUT_COMMAND, &report, text)
}
