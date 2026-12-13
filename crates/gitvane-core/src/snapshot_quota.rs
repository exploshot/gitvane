use std::collections::BTreeSet;
use std::path::PathBuf;

use shared_errors::Error;
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest};

const ACCOUNT_NOT_CACHED: &str = "Pinned snapshot provider account is not present in the cache";
const REPOSITORY_NOT_CACHED: &str =
    "Pinned snapshot provider repository is not present in the cache";
const ACCOUNT_TABLE: &str = "provider_account";
const REPOSITORY_TABLE: &str = "provider_repository";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct PullRequestSnapshotUsage {
    pub store_bytes: u64,
    pub sandbox_bytes: Option<u64>,
}

async fn managed_key(
    store: &store::SqlStore,
    manifest: &PullRequestSnapshotManifest,
) -> Result<git_engine::ManagedReviewKey, Error> {
    let account = store
        .find_provider_account(store::RecordId::parse(&manifest.provider_account_id)?)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: ACCOUNT_TABLE,
            detail: ACCOUNT_NOT_CACHED.to_owned(),
        })?;
    let repository = store
        .find_provider_repository(store::RecordId::parse(&manifest.key.provider_repository_id)?)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: REPOSITORY_TABLE,
            detail: REPOSITORY_NOT_CACHED.to_owned(),
        })?;
    git_engine::ManagedReviewKey::parse(account.host.as_str(), &repository.remote_repository_id)
}

pub async fn pinned_review_keys(
    store: &store::SqlStore,
) -> Result<BTreeSet<git_engine::ManagedReviewKey>, Error> {
    let mut keys = BTreeSet::new();
    for manifest in store
        .list_all_pull_request_snapshots()
        .await?
        .into_iter()
        .filter(|manifest| manifest.pinned)
    {
        keys.insert(managed_key(store, &manifest).await?);
    }
    Ok(keys)
}

pub fn offline_quota_bytes(store: &store::SqlStore) -> Result<u64, Error> {
    Ok(workspace_runtime::operational_settings::app_settings(store)?
        .performance
        .offline_quota_bytes)
}

pub async fn pull_request_snapshot_usage(
    store: &store::SqlStore,
    app_data_dir: PathBuf,
    key: PullRequestSnapshotKey,
) -> Result<Option<PullRequestSnapshotUsage>, Error> {
    let Some(manifest) = store.read_pull_request_snapshot(key.clone()).await? else {
        return Ok(None);
    };
    let managed = managed_key(store, &manifest).await?;
    let store_bytes = store.pull_request_snapshot_body_bytes(key).await?;
    let sandbox_bytes = tokio::task::spawn_blocking(move || {
        let root = git_engine::ManagedReviewRoot::open(&app_data_dir)?;
        git_engine::managed_review_repository_bytes(&root, &managed)
    })
    .await
    .map_err(|_| Error::ReviewRepository {
        reason: shared_errors::ReviewRepositoryRejection::PreparationPanicked,
    })??;
    Ok(Some(PullRequestSnapshotUsage { store_bytes, sandbox_bytes }))
}
