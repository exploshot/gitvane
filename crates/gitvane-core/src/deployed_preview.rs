use providers::contract::identity::ProviderKind;
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::preview::DeployedPreview;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_inbox::PullRequestSyncFailure;

use crate::pr_fact_refresh::FORBIDDEN_STATUS;
use crate::provider_adapter::Adapter;
use crate::provider_commands::resolve_provider_review_read_target;
use crate::provider_service::ProviderService;
use crate::pull_request_sync::classify_error_to_sync_failure;

pub fn quiet_lookup_failure(error: &Error) -> bool {
    matches!(
        classify_error_to_sync_failure(error),
        PullRequestSyncFailure::Authentication
            | PullRequestSyncFailure::Offline
            | PullRequestSyncFailure::RateLimited { .. }
    ) || matches!(
        error.root_cause(),
        Error::ProviderAccountNotConnected
            | Error::ProviderAccountDisconnected
            | Error::ProviderReconnectRequired { .. }
            | Error::MissingCredential { .. }
    )
}

pub async fn deployed_preview(
    service: &ProviderService,
    repository: &ProviderRepository,
    number: u64,
) -> Result<Option<DeployedPreview>> {
    let (connection, identity) = resolve_provider_review_read_target(service, repository).await?;
    if connection.scope().instance().kind() == ProviderKind::Forgejo {
        return Ok(None);
    }
    let head = connection.request(&identity, number).await?.head_oid;
    let concrete = service.connection(&repository.connection_id).await?;
    let found = match &concrete.adapter {
        Adapter::GitHub(adapter) => adapter.deployed_preview(&identity, &head).await,
        Adapter::GitLab(adapter) => adapter.deployed_preview(&identity, &head).await,
        Adapter::Forgejo(_) => Ok(None),
    };
    match found {
        Err(Error::ProviderResponse {
            status_code: FORBIDDEN_STATUS | PROVIDER_NOT_FOUND_STATUS,
            ..
        }) => Ok(None),
        found => found,
    }
}
