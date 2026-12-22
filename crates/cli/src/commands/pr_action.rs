use std::sync::Arc;

use clap::Args;
use gitvane_core::provider_commands::run_provider_pull_request_action_impl;
use gitvane_core::provider_service::{
    ProviderService, merge_options_on_provider, reviewer_candidates_on_provider,
};
use serde::Serialize;
use shared_errors::{Error, ErrorClass};
use shared_types::provider::{
    ProviderMergeMethod, ProviderPullRequestAction, ProviderPullRequestActionReceipt,
    ProviderPullRequestActionRequest, ProviderRepository,
};
use shared_types::{
    BranchCreateRequest, CheckoutRefusalReason, CheckoutRequest, FetchOutcome, FetchRequest,
    RefKind,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::pull_request_checkout::{
    PullRequestCheckoutHost, PullRequestCheckoutInput, plan_pull_request_checkout,
    run_pull_request_checkout,
};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::TransportOperation;

use crate::commands::pr::{linked_account, provider_service};
use crate::commands::review::parse_payload;
use crate::commands::review_provider::{
    ProviderWritePreview, confirmation_token, confirmed_provider_write, linked_write_link,
    require_confirmation, require_current_head,
};
use crate::commands::transport::TokenArgs;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;

const INVALID_REPOSITORY: &str = "pull request repository is invalid";
const CHECKOUT_COMMAND: &str = "pr.checkout";
const MERGE_OPTIONS_COMMAND: &str = "pr.merge-options";
const REVIEWERS_COMMAND: &str = "pr.reviewers";
pub(crate) const DEFAULT_REMOTE_NAME: &str = "origin";
const CHECKOUT_DIRTY: &str = "pull request checkout refused: the working tree has local changes";
const REPOSITORY_HELP: &str = "Provider repository as JSON";
const NUMBER_HELP: &str = "Pull request number";
const EXPECTED_HEAD_HELP: &str = "Commit expected at the pull request head";
pub(crate) const CONFIRM_HELP: &str = "Confirmation token from the preview";
const REMOTE_NAME_HELP: &str = "Git remote that serves the pull request refs";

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
    #[arg(long, value_parser = crate::parse_text, default_value = DEFAULT_REMOTE_NAME, help = REMOTE_NAME_HELP)]
    pub remote_name: String,
    #[command(flatten)]
    pub token: TokenArgs,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PullRequestCheckoutReport {
    branch_name: String,
    head_oid: String,
}

fn receipt_output(
    command: &'static str,
    receipt: ProviderPullRequestActionReceipt,
) -> Result<Output, Failure> {
    let confirmed = receipt.confirmed;
    let output = Output::new(command, &receipt, format!("{}\n", views::sanitize(&receipt.detail)))?;
    if confirmed { Ok(output) } else { Ok(output.with_exit_class(ErrorClass::Conflict)) }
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
    if args.confirm.is_none() {
        let token = confirmation_token(&request)?;
        let preview = ProviderWritePreview { request, confirmation_token: token };
        return Output::new(
            names.preview,
            &preview,
            format!(
                "#{}\t{}\nconfirm\t{}\n",
                detail.request.number,
                views::sanitize(&detail.request.title),
                preview.confirmation_token
            ),
        );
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
    receipt_output(names.command, receipt)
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

    async fn local_branch_tip(&self, branch_name: String) -> Result<Option<String>, Failure> {
        let branches = self.target.read(ReadOperation::BranchRefs {}).await?.into_branches()?;
        Ok(branches
            .into_iter()
            .find(|branch| {
                matches!(branch.kind, RefKind::LocalBranch) && branch.name == branch_name
            })
            .map(|branch| branch.target_sha))
    }

    async fn create_branch(&self, request: BranchCreateRequest) -> Result<(), Failure> {
        let result = self.target.mutate(MutationOperation::CreateBranch { request }).await?;
        Ok(result.into_create_branch()?)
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
    let head_branch =
        if detail.request.from_fork { None } else { Some(detail.request.source_branch.clone()) };
    let plan = plan_pull_request_checkout(PullRequestCheckoutInput {
        provider: linked.profile.account.kind,
        remote_name: args.remote_name,
        number: args.number,
        head_branch,
        expected_head: args.expected_head,
    })?;
    run_pull_request_checkout(&CliCheckoutHost { target, token: &args.token }, &plan).await?;
    let report =
        PullRequestCheckoutReport { branch_name: plan.branch_name, head_oid: plan.expected_head };
    Output::new(
        CHECKOUT_COMMAND,
        &report,
        format!("{}\t{}\n", views::sanitize(&report.branch_name), report.head_oid),
    )
}
