use crate::provider_service::ProviderService;
use providers::issue_tracker::validate_issue_id;
use shared_errors::Error;
use shared_types::pull_request_issue_links::PullRequestIssueScope;

const PULL_REQUEST_NUMBER_INVALID: &str = "pull request number is not representable";
const PULL_REQUEST_NOT_FOUND: &str = "pull request is not in the local cache";
const REPOSITORY_NOT_FOUND: &str = "pull request repository is not in the local cache";

pub async fn local_pull_request_scope(
    store: &store::SqlStore,
    pull_request_id: &str,
) -> Result<PullRequestIssueScope, Error> {
    let id = store::RecordId::parse(pull_request_id)?;
    let record = store.find_pull_request(id).await?.ok_or_else(|| Error::RecordNotFound {
        table: store::PULL_REQUEST_TABLE,
        detail: PULL_REQUEST_NOT_FOUND.to_owned(),
    })?;
    let repository = store
        .find_provider_repository(record.provider_repository_id)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PULL_REQUEST_TABLE,
            detail: REPOSITORY_NOT_FOUND.to_owned(),
        })?;
    let number = u64::try_from(record.number)
        .map_err(|_| Error::Validation { reason: PULL_REQUEST_NUMBER_INVALID.to_owned() })?;
    Ok(pull_request_issue_scope(
        &repository.provider_account_id,
        repository.remote_repository_id,
        number,
    ))
}

pub fn pull_request_issue_scope(
    provider_account_id: &store::RecordId,
    remote_id: String,
    number: u64,
) -> PullRequestIssueScope {
    PullRequestIssueScope {
        provider_account_id: provider_account_id.as_str().to_owned(),
        remote_id,
        number,
    }
}

pub async fn connected_pull_request_scope(
    provider: &ProviderService,
    connection_id: &str,
    remote_id: String,
    number: u64,
) -> Result<PullRequestIssueScope, Error> {
    let (_, provider_account_id) =
        provider.registered_connected_account_identity(connection_id).await?;
    Ok(pull_request_issue_scope(&provider_account_id, remote_id, number))
}

pub async fn link_pull_request_issue_impl(
    store: &store::SqlStore,
    scope: PullRequestIssueScope,
    issue_key: &str,
) -> Result<Vec<String>, Error> {
    validate_issue_id(issue_key)?;
    store.link_pull_request_issue(scope, issue_key.to_owned()).await
}

pub async fn unlink_pull_request_issue_impl(
    store: &store::SqlStore,
    scope: PullRequestIssueScope,
    issue_key: &str,
) -> Result<Vec<String>, Error> {
    validate_issue_id(issue_key)?;
    store.unlink_pull_request_issue(scope, issue_key.to_owned()).await
}

pub async fn list_pull_request_issues_impl(
    store: &store::SqlStore,
    scope: PullRequestIssueScope,
) -> Result<Vec<String>, Error> {
    store.list_pull_request_issues(scope).await
}
