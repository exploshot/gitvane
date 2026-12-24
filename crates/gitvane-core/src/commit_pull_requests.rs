use providers::contract::capability::CapabilityOutcome;
use providers::contract::commit_pull_requests::CommitPullRequest;
use shared_errors::Error;

use crate::provider_commands::repository_identity_from_parts;
use crate::provider_environment::ProviderEnvironment;
use crate::provider_pull_request_lookup::resolve_provider_repository;

pub async fn commit_pull_requests(
    environment: &ProviderEnvironment,
    provider_account_id: &str,
    repository_remote_id: String,
    commit_oid: &str,
) -> Result<CapabilityOutcome<Vec<CommitPullRequest>>, Error> {
    let (account, repository) =
        resolve_provider_repository(environment, provider_account_id, repository_remote_id).await?;
    let connection = environment.provider().connection(&account.connection_id).await?;
    let adapter = &connection.adapter;
    let repository = repository_identity_from_parts(
        adapter.scope(),
        &repository.remote_repository_id,
        &repository.full_path,
    )?;
    match adapter {
        crate::provider_adapter::Adapter::GitHub(adapter) => {
            adapter.commit_pull_requests(&repository, commit_oid).await
        }
        crate::provider_adapter::Adapter::GitLab(adapter) => {
            adapter.commit_pull_requests(&repository, commit_oid).await
        }
        crate::provider_adapter::Adapter::Forgejo(adapter) => {
            adapter.commit_pull_requests(&repository, commit_oid).await
        }
    }
}
