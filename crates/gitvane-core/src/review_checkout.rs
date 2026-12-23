use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use providers::contract::time::SystemClock;
use providers::git_config_credentials::GitConfigCredentials;
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderRepository};
use shared_types::review_draft_ipc::{
    ReviewDraftDto, ReviewDraftVerdictDto, SubmitReviewDraftRequest,
};
use shared_types::{FetchOutcome, FetchRequest, RemoteEntry};
use store::SqlStore;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::pull_request_checkout::{
    PullRequestCheckoutInput, PullRequestCheckoutPlan, plan_pull_request_checkout,
};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::TransportOperation;

use crate::cli_provider::require_draft_for_checkout_impl;
use crate::provider_service::ProviderService;
use crate::review_drafts::{
    REVIEW_DRAFT_CHANGED, review_draft_request, save_review_draft_impl,
    submit_review_draft_at_revision,
};
use crate::stack_journal::block_on;

const DEFAULT_REMOTE: &str = "origin";
pub const PR_CHECKOUT_NO_REMOTE: &str =
    "This repository has no remote to fetch the pull request from";

pub fn default_remote_name<'a>(
    remotes: &'a [RemoteEntry],
    remembered: Option<&str>,
) -> Option<&'a str> {
    let named = |name: &str| remotes.iter().find(|remote| remote.name == name);
    if let Some(remembered) = remembered.and_then(named) {
        return Some(&remembered.name);
    }
    if let Some(origin) = named(DEFAULT_REMOTE) {
        return Some(&origin.name);
    }
    match remotes {
        [only] => Some(&only.name),
        _ => None,
    }
}

pub async fn fetch_pull_request(
    session: &DashboardSession,
    path: PathBuf,
    request: FetchRequest,
) -> Result<FetchOutcome> {
    let settlement = session
        .transport(
            path,
            TransportOperation::Fetch { request },
            Arc::new(GitConfigCredentials),
            Arc::new(crate::team_document_endpoint::local_key_vault()),
            None,
        )
        .await;
    settlement.result?.into_fetch_remote()
}

pub async fn resolve_revision(
    session: &DashboardSession,
    path: PathBuf,
    revision: String,
) -> Result<String> {
    session.read(path, ReadOperation::ResolveRevision { revision }).await?.into_resolve_revision()
}

pub async fn plan_pull_request_fetch(
    session: &DashboardSession,
    path: &Path,
    provider: ProviderKind,
    number: u64,
    head_branch: Option<String>,
    expected_head: String,
) -> Result<PullRequestCheckoutPlan> {
    let remotes =
        session.read(path.to_path_buf(), ReadOperation::Remotes {}).await?.into_list_remotes()?;
    let remote_name = default_remote_name(&remotes, None)
        .ok_or_else(|| Error::Validation { reason: PR_CHECKOUT_NO_REMOTE.to_owned() })?
        .to_owned();
    plan_pull_request_checkout(PullRequestCheckoutInput {
        provider,
        remote_name,
        number,
        head_branch,
        expected_head,
    })
}

pub async fn ensure_pull_request_head(
    session: &DashboardSession,
    path: PathBuf,
    number: u64,
    head: String,
    provider: impl Future<Output = Result<ProviderKind>>,
) -> Result<()> {
    match resolve_revision(session, path.clone(), head.clone()).await {
        Ok(_) => return Ok(()),
        Err(Error::RevisionNotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    let plan = plan_pull_request_fetch(session, &path, provider.await?, number, None, head).await?;
    fetch_pull_request(session, path.clone(), plan.fetch).await?;
    resolve_revision(session, path, plan.expected_head).await.map(drop)
}

pub struct DraftSubmission {
    pub path: PathBuf,
    pub draft: ReviewDraftDto,
    pub verdict: ReviewDraftVerdictDto,
    pub body: String,
    pub repository: ProviderRepository,
    pub number: u64,
}

pub async fn submit_review_draft_for_checkout(
    session: &DashboardSession,
    store: Arc<SqlStore>,
    provider: Arc<ProviderService>,
    submission: DraftSubmission,
    admit: impl FnOnce() -> Result<()> + Send + 'static,
) -> Result<bool> {
    let DraftSubmission { path, draft, verdict, body, repository, number } = submission;
    let request = review_draft_request(draft, verdict, body, &SystemClock)?;
    let saved = save_review_draft_impl(&store, request).await?;
    let saved_revision = saved
        .revision
        .ok_or_else(|| Error::Validation { reason: REVIEW_DRAFT_CHANGED.to_owned() })?;
    let common = session.stack_identity(&path)?;
    let request = SubmitReviewDraftRequest { review_draft_id: saved.id, repository, number };
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |_, _| {
            block_on(async {
                require_draft_for_checkout_impl(&store, &common, &request.review_draft_id).await?;
                admit()?;
                let receipt = submit_review_draft_at_revision(
                    &store,
                    &*provider,
                    &SystemClock,
                    request,
                    saved_revision,
                )
                .await?;
                Ok(receipt.confirmed)
            })
        })
        .await
}
