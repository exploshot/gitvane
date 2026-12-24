use providers::contract::identity::RepositoryLocator;
use shared_errors::Error;
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::provider::{ProviderAccountView, ProviderKind};

use crate::provider_commands::{account_instance, repository_browser_url};
use crate::provider_environment::ProviderEnvironment;

const PULL_REQUEST_NOT_SYNCED: &str = "The pull request is not synced on this device";
const PULL_REQUEST_NUMBER_NEGATIVE: &str = "The pull request number is negative";

pub struct ResolvedProviderPullRequest {
    pub connection_id: String,
    pub kind: ProviderKind,
    pub full_path: String,
    pub web_url: String,
    pub number: u64,
    pub title: String,
}

pub async fn resolve_provider_pull_request(
    environment: &ProviderEnvironment,
    identity: ProviderPrIdentity,
) -> Result<ResolvedProviderPullRequest, Error> {
    let not_synced = || Error::Validation { reason: PULL_REQUEST_NOT_SYNCED.to_owned() };
    let (account, repository) = resolve_provider_repository(
        environment,
        &identity.provider_account_id,
        identity.repository_remote_id,
    )
    .await?;
    let store = environment.store();
    let record = store
        .find_pull_request_by_provider_repository_and_remote_id(
            repository.id,
            identity.remote_pull_request_id,
        )
        .await?
        .ok_or_else(not_synced)?;
    let number = u64::try_from(record.number)
        .map_err(|_| Error::Validation { reason: PULL_REQUEST_NUMBER_NEGATIVE.to_owned() })?;
    let web_url = repository_browser_url(
        &account_instance(&account)?,
        &RepositoryLocator::parse(&repository.full_path)?,
    )?;
    Ok(ResolvedProviderPullRequest {
        connection_id: account.connection_id,
        kind: account.kind,
        full_path: repository.full_path,
        web_url,
        number,
        title: record.title,
    })
}

pub(crate) async fn resolve_provider_repository(
    environment: &ProviderEnvironment,
    provider_account_id: &str,
    repository_remote_id: String,
) -> Result<(ProviderAccountView, store::ProviderRepositoryRecord), Error> {
    let account = environment
        .provider()
        .accounts()
        .await?
        .accounts
        .into_iter()
        .find(|account| account.provider_account_id == provider_account_id)
        .ok_or(Error::ProviderAccountNotConnected)?;
    let repository = environment
        .store()
        .find_provider_repository_by_remote_id(
            store::RecordId::parse(provider_account_id)?,
            repository_remote_id,
        )
        .await?
        .ok_or(Error::RepositoryProviderNotLinked)?;
    Ok((account, repository))
}
