use std::collections::HashSet;

use shared_errors::Error;
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotStatus};

use crate::pull_request_snapshot::{
    SnapshotFuture, pin_pull_request_snapshot, unpin_pull_request_snapshot,
};

const REPOSITORY_NOT_CACHED: &str = "repository is not in the local cache";
const PULL_REQUEST_NOT_CACHED: &str = "pull request is not in the local cache";
const NUMBER_INVALID: &str = "pull request number is not representable";
const EMPTY_SELECTION: &str = "no pull requests selected for offline review";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfflinePullRequestRef {
    RemoteId(String),
    Number(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineSelection {
    pub provider_account_id: String,
    pub repository_remote_id: String,
    pub pull_request: OfflinePullRequestRef,
}

impl From<ProviderPrIdentity> for OfflineSelection {
    fn from(identity: ProviderPrIdentity) -> Self {
        Self {
            provider_account_id: identity.provider_account_id,
            repository_remote_id: identity.repository_remote_id,
            pull_request: OfflinePullRequestRef::RemoteId(identity.remote_pull_request_id),
        }
    }
}

pub struct OfflineFailure {
    pub selection: OfflineSelection,
    pub error: Error,
}

pub struct OfflineReport {
    pub synced: Vec<PullRequestSnapshotStatus>,
    pub failed: Vec<OfflineFailure>,
}

pub struct OfflineRelease {
    pub released: usize,
    pub failed: Vec<OfflineFailure>,
}

pub trait OfflineSyncer: Send + Sync {
    fn sync(
        &self,
        provider_account_id: &str,
        key: PullRequestSnapshotKey,
    ) -> SnapshotFuture<'_, PullRequestSnapshotStatus>;
}

fn not_cached(table: &'static str, detail: &str) -> Error {
    Error::RecordNotFound { table, detail: detail.to_owned() }
}

pub async fn resolve_offline_key(
    store: &store::SqlStore,
    selection: &OfflineSelection,
) -> Result<PullRequestSnapshotKey, Error> {
    let repository = store
        .find_provider_repository_by_remote_id(
            store::RecordId::parse(&selection.provider_account_id)?,
            selection.repository_remote_id.clone(),
        )
        .await?
        .ok_or_else(|| not_cached(store::PROVIDER_REPOSITORY_TABLE, REPOSITORY_NOT_CACHED))?;
    let number = match &selection.pull_request {
        OfflinePullRequestRef::Number(number) => *number,
        OfflinePullRequestRef::RemoteId(remote_id) => {
            let record = store
                .find_pull_request_by_provider_repository_and_remote_id(
                    repository.id.clone(),
                    remote_id.clone(),
                )
                .await?
                .ok_or_else(|| not_cached(store::PULL_REQUEST_TABLE, PULL_REQUEST_NOT_CACHED))?;
            u64::try_from(record.number)
                .map_err(|_| Error::Validation { reason: NUMBER_INVALID.to_owned() })?
        }
    };
    Ok(PullRequestSnapshotKey { provider_repository_id: repository.id.as_str().to_owned(), number })
}

async fn pin_and_sync(
    store: &store::SqlStore,
    syncer: &dyn OfflineSyncer,
    selection: &OfflineSelection,
    now: i64,
) -> Result<(PullRequestSnapshotKey, PullRequestSnapshotStatus), Error> {
    let key = resolve_offline_key(store, selection).await?;
    pin_pull_request_snapshot(store, key.clone(), selection.provider_account_id.clone(), now)
        .await?;
    let status = syncer.sync(&selection.provider_account_id, key.clone()).await?;
    Ok((key, status))
}

fn require_selection(selections: &[OfflineSelection]) -> Result<(), Error> {
    if selections.is_empty() {
        return Err(Error::Validation { reason: EMPTY_SELECTION.to_owned() });
    }
    Ok(())
}

pub async fn take_offline(
    store: &store::SqlStore,
    syncer: &dyn OfflineSyncer,
    selections: Vec<OfflineSelection>,
    now: i64,
) -> Result<OfflineReport, Error> {
    require_selection(&selections)?;
    let mut seen = HashSet::new();
    let mut report = OfflineReport { synced: Vec::new(), failed: Vec::new() };
    for selection in selections {
        match pin_and_sync(store, syncer, &selection, now).await {
            Ok((key, status)) => {
                if seen.insert(key) {
                    report.synced.push(status);
                }
            }
            Err(error) => report.failed.push(OfflineFailure { selection, error }),
        }
    }
    Ok(report)
}

pub async fn release_offline(
    store: &store::SqlStore,
    selections: Vec<OfflineSelection>,
) -> Result<OfflineRelease, Error> {
    require_selection(&selections)?;
    let mut release = OfflineRelease { released: 0, failed: Vec::new() };
    for selection in selections {
        let removed = match resolve_offline_key(store, &selection).await {
            Ok(key) => unpin_pull_request_snapshot(store, key).await,
            Err(error) => Err(error),
        };
        match removed {
            Ok(removed) => release.released += usize::from(removed),
            Err(error) => release.failed.push(OfflineFailure { selection, error }),
        }
    }
    Ok(release)
}
