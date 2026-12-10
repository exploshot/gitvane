use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotResource, SnapshotResourceState,
};

use crate::cli_provider::LinkedAccount;

const PULL_REQUEST_NOT_FOUND: &str = "pull request is not in the local cache";
const PULL_REQUEST_NUMBER_INVALID: &str = "pull request number is not representable";

async fn snapshot_key(
    linked: &LinkedAccount,
    store: &store::SqlStore,
    number: u64,
) -> Result<PullRequestSnapshotKey, Error> {
    let repository = linked.cached_repository(store).await?;
    Ok(PullRequestSnapshotKey { provider_repository_id: repository.id.as_str().to_owned(), number })
}

pub async fn pin_pull_request_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<PullRequestSnapshotManifest, Error> {
    let key = snapshot_key(linked, store, number).await?;
    let cached_number = i32::try_from(number)
        .map_err(|_| Error::Validation { reason: PULL_REQUEST_NUMBER_INVALID.to_owned() })?;
    let record = store
        .find_pull_request_by_provider_repository_and_number(
            store::RecordId::parse(&key.provider_repository_id)?,
            cached_number,
        )
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PULL_REQUEST_TABLE,
            detail: PULL_REQUEST_NOT_FOUND.to_owned(),
        })?;
    let resources = SnapshotResource::ALL
        .into_iter()
        .map(|resource| match resource {
            SnapshotResource::Metadata => SnapshotResourceState {
                resource,
                cursor: None,
                fetched_at: Some(record.fetched_at),
                complete: true,
            },
            _ => SnapshotResourceState::pending(resource),
        })
        .collect();
    store
        .pin_pull_request_snapshot(PullRequestSnapshotManifest {
            key,
            provider_account_id: linked.account.id.as_str().to_owned(),
            head_oid: record.head_oid.as_str().to_owned(),
            base_oid: record.base_oid.map(|oid| oid.as_str().to_owned()),
            pinned_at: SystemClock.unix_seconds()?,
            resources,
        })
        .await
}

pub async fn unpin_pull_request_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<bool, Error> {
    store.unpin_pull_request_snapshot(snapshot_key(linked, store, number).await?).await
}

pub async fn read_snapshot_manifest_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<Option<PullRequestSnapshotManifest>, Error> {
    store.read_pull_request_snapshot(snapshot_key(linked, store, number).await?).await
}

pub async fn list_snapshot_manifests_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
) -> Result<Vec<PullRequestSnapshotManifest>, Error> {
    let repository = linked.cached_repository(store).await?;
    store.list_pull_request_snapshots(repository.id.as_str().to_owned()).await
}
