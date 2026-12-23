use std::path::{Path, PathBuf};
use std::sync::Arc;

use providers::git_config_credentials::GitConfigCredentials;
use shared_errors::{Error, Result};
use shared_types::provider::ProviderKind;
use shared_types::{
    BranchCreateRequest, CheckoutRequest, FetchOutcome, FetchRequest, RefKind, SwitchChangesChoice,
    SwitchWithChangesRequest,
};
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::pull_request_checkout::{
    PullRequestCheckoutHost, PullRequestCheckoutInput, PullRequestCheckoutPlan,
    plan_pull_request_checkout, run_pull_request_checkout,
};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::TransportOperation;

use crate::copy;
use crate::model::{PullRequestCheckoutTarget, default_remote_name};

struct SessionCheckoutHost {
    session: Arc<DashboardSession>,
    path: PathBuf,
}

impl PullRequestCheckoutHost for SessionCheckoutHost {
    type Failure = Error;

    async fn fetch(&self, request: FetchRequest) -> Result<FetchOutcome> {
        let settlement = self
            .session
            .transport(
                self.path.clone(),
                TransportOperation::Fetch { request },
                Arc::new(GitConfigCredentials),
                Arc::new(gitvane_core::team_document_endpoint::local_key_vault()),
                None,
            )
            .await;
        settlement.result?.into_fetch_remote()
    }

    async fn resolve(&self, revision: String) -> Result<String> {
        self.session
            .read(self.path.clone(), ReadOperation::ResolveRevision { revision })
            .await?
            .into_resolve_revision()
    }

    async fn local_branch_tip(&self, branch_name: String) -> Result<Option<String>> {
        let branches = self
            .session
            .read(self.path.clone(), ReadOperation::BranchRefs {})
            .await?
            .into_branches()?;
        Ok(branches
            .into_iter()
            .find(|branch| {
                matches!(branch.kind, RefKind::LocalBranch) && branch.name == branch_name
            })
            .map(|branch| branch.target_sha))
    }

    async fn create_branch(&self, request: BranchCreateRequest) -> Result<()> {
        self.session
            .mutate(self.path.clone(), MutationOperation::CreateBranch { request })
            .await?
            .into_create_branch()
    }

    async fn checkout(&self, request: CheckoutRequest) -> Result<()> {
        let (expected_head_oid, expected_branch) = self
            .session
            .read(self.path.clone(), ReadOperation::ResolveHeadState {})
            .await?
            .into_resolve_head_state()?;
        self.session
            .mutate(
                self.path.clone(),
                MutationOperation::SwitchWithChanges {
                    request: SwitchWithChangesRequest {
                        target: request.target,
                        choice: SwitchChangesChoice::Unspecified,
                        include_untracked: false,
                        expected_head_oid,
                        expected_branch,
                    },
                },
            )
            .await?
            .into_switch_with_changes()?;
        Ok(())
    }
}

async fn plan_checkout(
    session: &DashboardSession,
    path: &Path,
    target: PullRequestCheckoutTarget,
) -> Result<PullRequestCheckoutPlan> {
    let provider = provider_kind(session, &target.connection_id).await?;
    let remotes =
        session.read(path.to_path_buf(), ReadOperation::Remotes {}).await?.into_list_remotes()?;
    let remote_name = default_remote_name(&remotes, None)
        .ok_or_else(|| Error::Validation { reason: copy::PR_CHECKOUT_NO_REMOTE.to_owned() })?
        .to_owned();
    plan_pull_request_checkout(PullRequestCheckoutInput {
        provider,
        remote_name,
        number: target.number,
        head_branch: target.head_branch,
        expected_head: target.expected_head,
    })
}

pub(super) async fn check_out_pull_request(
    session: Arc<DashboardSession>,
    path: PathBuf,
    target: PullRequestCheckoutTarget,
) -> Result<()> {
    let plan = plan_checkout(&session, &path, target).await?;
    run_pull_request_checkout(&SessionCheckoutHost { session, path }, &plan).await
}

pub(super) async fn ensure_pull_request_head(
    session: Arc<DashboardSession>,
    path: PathBuf,
    target: PullRequestCheckoutTarget,
) -> Result<()> {
    let host = SessionCheckoutHost { session, path };
    match host.resolve(target.expected_head.clone()).await {
        Ok(_) => return Ok(()),
        Err(Error::RevisionNotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    let plan = plan_checkout(&host.session, &host.path, target).await?;
    host.fetch(plan.fetch).await?;
    host.resolve(plan.expected_head).await.map(drop)
}

pub(super) async fn provider_kind(
    session: &DashboardSession,
    connection_id: &str,
) -> Result<ProviderKind> {
    let loaded = session.provider_accounts().await?;
    if let Some(failure) =
        loaded.unavailable.into_iter().find(|failure| failure.connection_id == connection_id)
    {
        return Err(failure.error);
    }
    loaded
        .accounts
        .into_iter()
        .find(|account| account.connection_id == connection_id)
        .map(|account| account.kind)
        .ok_or_else(|| Error::Validation {
            reason: copy::PROVIDER_ACCOUNT_NOT_CONNECTED.to_owned(),
        })
}
