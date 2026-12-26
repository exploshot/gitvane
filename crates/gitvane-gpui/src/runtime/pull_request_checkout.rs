use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::provider_service::ProviderService;
use gitvane_core::review_checkout::{
    self, PullRequestToCheckOut, fetch_pull_request, plan_pull_request_for_checkout,
    resolve_revision,
};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderKind;
use shared_types::{
    BranchCreateRequest, BranchRef, CheckoutRequest, FetchOutcome, FetchRequest,
    ForkTrackingRequest, RefKind, SwitchChangesChoice, SwitchWithChangesRequest,
};
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::pull_request_checkout::{
    PullRequestCheckedOut, PullRequestCheckoutHost, run_pull_request_checkout,
};
use workspace_runtime::reads::ReadOperation;

use crate::copy;
use crate::model::PullRequestCheckoutTarget;

struct SessionCheckoutHost {
    session: Arc<DashboardSession>,
    path: PathBuf,
}

impl PullRequestCheckoutHost for SessionCheckoutHost {
    type Failure = Error;

    async fn fetch(&self, request: FetchRequest) -> Result<FetchOutcome> {
        fetch_pull_request(&self.session, self.path.clone(), request).await
    }

    async fn resolve(&self, revision: String) -> Result<String> {
        resolve_revision(&self.session, self.path.clone(), revision).await
    }

    async fn local_branch(&self, branch_name: String) -> Result<Option<BranchRef>> {
        let branches = self
            .session
            .read(self.path.clone(), ReadOperation::BranchRefs {})
            .await?
            .into_branches()?;
        Ok(branches.into_iter().find(|branch| {
            matches!(branch.kind, RefKind::LocalBranch) && branch.name == branch_name
        }))
    }

    async fn track_fork(&self, request: ForkTrackingRequest) -> Result<String> {
        self.session
            .mutate(self.path.clone(), MutationOperation::TrackForkBranch { request })
            .await?
            .into_track_fork_branch()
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

pub(super) async fn check_out_pull_request(
    session: Arc<DashboardSession>,
    provider: Arc<ProviderService>,
    path: PathBuf,
    target: PullRequestCheckoutTarget,
) -> Result<PullRequestCheckedOut> {
    let remotes =
        session.read(path.clone(), ReadOperation::Remotes {}).await?.into_list_remotes()?;
    let checkout = PullRequestToCheckOut {
        provider: provider_kind(&session, &target.repository.connection_id).await?,
        repository: target.repository,
        number: target.number,
        expected_head: target.expected_head,
        remote_name: None,
    };
    let plan = plan_pull_request_for_checkout(provider.as_ref(), &remotes, checkout).await?;
    run_pull_request_checkout(&SessionCheckoutHost { session, path }, &plan).await
}

pub(super) async fn ensure_pull_request_head(
    session: Arc<DashboardSession>,
    path: PathBuf,
    connection_id: &str,
    number: u64,
    head: String,
) -> Result<()> {
    let provider = provider_kind(&session, connection_id);
    review_checkout::ensure_pull_request_head(&session, path, number, head, provider).await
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
