use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, PullRequestSnapshotStatus,
    SnapshotResource, SnapshotResourceState,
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

async fn cached_pull_request(
    store: &store::SqlStore,
    key: &PullRequestSnapshotKey,
) -> Result<Option<store::PullRequestRecord>, Error> {
    let number = i32::try_from(key.number)
        .map_err(|_| Error::Validation { reason: PULL_REQUEST_NUMBER_INVALID.to_owned() })?;
    store
        .find_pull_request_by_provider_repository_and_number(
            store::RecordId::parse(&key.provider_repository_id)?,
            number,
        )
        .await
}

async fn status_of(
    store: &store::SqlStore,
    manifest: PullRequestSnapshotManifest,
) -> Result<PullRequestSnapshotStatus, Error> {
    let cached = cached_pull_request(store, &manifest.key).await?;
    let available_offline =
        cached.is_some_and(|record| manifest.available_offline(record.head_oid.as_str()));
    Ok(PullRequestSnapshotStatus { manifest, available_offline })
}

pub async fn pin_pull_request_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<PullRequestSnapshotStatus, Error> {
    let key = snapshot_key(linked, store, number).await?;
    let record = cached_pull_request(store, &key).await?.ok_or_else(|| Error::RecordNotFound {
        table: store::PULL_REQUEST_TABLE,
        detail: PULL_REQUEST_NOT_FOUND.to_owned(),
    })?;
    let resources = SnapshotResource::ALL
        .into_iter()
        .map(|resource| match resource {
            SnapshotResource::Metadata => SnapshotResourceState {
                fetched_at: Some(record.fetched_at),
                complete: true,
                ..SnapshotResourceState::pending(resource)
            },
            _ => SnapshotResourceState::pending(resource),
        })
        .collect();
    let manifest = store
        .pin_pull_request_snapshot(PullRequestSnapshotManifest {
            key,
            provider_account_id: linked.account.id.as_str().to_owned(),
            head_oid: record.head_oid.as_str().to_owned(),
            base_oid: record.base_oid.map(|oid| oid.as_str().to_owned()),
            pinned_at: SystemClock.unix_seconds()?,
            resources,
        })
        .await?;
    status_of(store, manifest).await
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
) -> Result<Option<PullRequestSnapshotStatus>, Error> {
    let key = snapshot_key(linked, store, number).await?;
    match store.read_pull_request_snapshot(key).await? {
        Some(manifest) => Ok(Some(status_of(store, manifest).await?)),
        None => Ok(None),
    }
}

pub async fn list_snapshot_manifests_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
) -> Result<Vec<PullRequestSnapshotStatus>, Error> {
    let repository = linked.cached_repository(store).await?;
    let manifests = store.list_pull_request_snapshots(repository.id.as_str().to_owned()).await?;
    let mut statuses = Vec::with_capacity(manifests.len());
    for manifest in manifests {
        statuses.push(status_of(store, manifest).await?);
    }
    Ok(statuses)
}
