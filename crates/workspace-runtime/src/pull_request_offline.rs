use std::collections::HashSet;

use shared_errors::Error;
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::provider::{ProviderCommentKind, ProviderReviewComment};
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotStatus};

use crate::pull_request_snapshot::{
    SnapshotFuture, pin_pull_request_snapshot, unpin_pull_request_snapshot,
};

const REPOSITORY_NOT_CACHED: &str = "repository is not in the local cache";
const PULL_REQUEST_NOT_CACHED: &str = "pull request is not in the local cache";
const NUMBER_INVALID: &str = "pull request number is not representable";
const COMMENT_TIME_INVALID: &str = "stored review comment has an invalid timestamp";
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

pub struct OfflineReport {
    pub failed: Vec<Error>,
    pub budget_failed: Vec<Error>,
    pub mirror_failed: Vec<Error>,
    pub fallback: Vec<Error>,
}

pub struct OfflineSync {
    pub status: PullRequestSnapshotStatus,
    pub budget_failure: Option<Error>,
    pub fallback_reason: Option<Error>,
    pub mirror_failure: Option<Error>,
}

pub struct OfflineRelease {
    pub released: usize,
    pub failed: Vec<Error>,
}

pub trait OfflineSyncer: Send + Sync {
    fn sync(
        &self,
        provider_account_id: &str,
        key: PullRequestSnapshotKey,
    ) -> SnapshotFuture<'_, OfflineSync>;
}

fn not_cached(table: &'static str, detail: &str) -> Error {
    Error::RecordNotFound { table, detail: detail.to_owned() }
}

pub async fn find_offline_repository(
    store: &store::SqlStore,
    provider_account_id: &str,
    repository_remote_id: &str,
) -> Result<store::ProviderRepositoryRecord, Error> {
    store
        .find_provider_repository_by_remote_id(
            store::RecordId::parse(provider_account_id)?,
            repository_remote_id.to_owned(),
        )
        .await?
        .ok_or_else(|| not_cached(store::PROVIDER_REPOSITORY_TABLE, REPOSITORY_NOT_CACHED))
}

pub async fn stored_review_comments(
    store: &store::SqlStore,
    provider_account_id: &str,
    repository_remote_id: &str,
    number: u64,
) -> Result<Vec<ProviderReviewComment>, Error> {
    let repository = store
        .find_provider_repository_by_remote_id(
            store::RecordId::parse(provider_account_id)?,
            repository_remote_id.to_owned(),
        )
        .await?;
    let Some(repository) = repository else { return Ok(Vec::new()) };
    let key = PullRequestSnapshotKey {
        provider_repository_id: repository.id.as_str().to_owned(),
        number,
    };
    let mut dated = store
        .read_pull_request_snapshot_bodies::<ProviderReviewComment>(key)
        .await?
        .into_iter()
        .map(|mut comment| {
            let written = comment.created_at.parse::<jiff::Timestamp>().map_err(|error| {
                Error::Validation { reason: format!("{COMMENT_TIME_INVALID}: {error}") }
            })?;
            if comment.kind.is_none() && comment.path.is_none() {
                comment.kind = Some(ProviderCommentKind::IssueComment);
            }
            Ok((written, comment))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    dated.sort_by_key(|(written, _)| *written);
    Ok(dated.into_iter().map(|(_, comment)| comment).collect())
}

pub async fn resolve_offline_key(
    store: &store::SqlStore,
    selection: &OfflineSelection,
) -> Result<PullRequestSnapshotKey, Error> {
    let repository = find_offline_repository(
        store,
        &selection.provider_account_id,
        &selection.repository_remote_id,
    )
    .await?;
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

pub async fn repository_offline_selections(
    store: &store::SqlStore,
    provider_account_id: &str,
    repository_remote_id: &str,
) -> Result<Vec<OfflineSelection>, Error> {
    let repository =
        find_offline_repository(store, provider_account_id, repository_remote_id).await?;
    store
        .list_open_pull_request_numbers(repository.id)
        .await?
        .into_iter()
        .map(|number| {
            let number = u64::try_from(number)
                .map_err(|_| Error::Validation { reason: NUMBER_INVALID.to_owned() })?;
            Ok(OfflineSelection {
                provider_account_id: provider_account_id.to_owned(),
                repository_remote_id: repository_remote_id.to_owned(),
                pull_request: OfflinePullRequestRef::Number(number),
            })
        })
        .collect()
}

async fn pin_and_sync(
    store: &store::SqlStore,
    syncer: &dyn OfflineSyncer,
    selection: &OfflineSelection,
    key: PullRequestSnapshotKey,
    now: i64,
) -> Result<OfflineSync, Error> {
    pin_pull_request_snapshot(store, key.clone(), selection.provider_account_id.clone(), now)
        .await?;
    syncer.sync(&selection.provider_account_id, key).await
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
    let mut report = OfflineReport {
        failed: Vec::new(),
        budget_failed: Vec::new(),
        mirror_failed: Vec::new(),
        fallback: Vec::new(),
    };
    for selection in selections {
        let outcome = match resolve_offline_key(store, &selection).await {
            Ok(key) if seen.insert(key.clone()) => {
                pin_and_sync(store, syncer, &selection, key, now).await.map(Some)
            }
            Ok(_) => Ok(None),
            Err(error) => Err(error),
        };
        match outcome {
            Ok(Some(synced)) => {
                report.budget_failed.extend(synced.budget_failure);
                report.fallback.extend(synced.fallback_reason);
                report.mirror_failed.extend(synced.mirror_failure);
            }
            Ok(None) => {}
            Err(error) => report.failed.push(error),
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
            Err(error) => release.failed.push(error),
        }
    }
    Ok(release)
}
