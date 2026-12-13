use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::{Error, ReviewRepositoryRejection};
use shared_types::CommitNode;
use shared_types::provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, PullRequestSnapshotStatus,
    SnapshotResource, SnapshotResourceState,
};
use store::SnapshotBody;

use crate::jobs::{GitScheduler, JobContext, named_job_for_request};

const SYNC_JOB_NAME: &str = "pr-snapshot-sync";
const PULL_REQUEST_NOT_FOUND: &str = "pull request is not in the local cache";
const PULL_REQUEST_NUMBER_INVALID: &str = "pull request number is not representable";
const NOT_PINNED: &str = "pull request snapshot is not pinned";
const MANIFEST_RESOURCE_MISSING: &str = "snapshot manifest lacks a resource";
const SYNC_STEPS: u32 = 5;

pub type SnapshotFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

pub enum SnapshotFetch<T> {
    NotModified,
    Fresh { value: T, validator: Option<String> },
}

pub struct SnapshotMetadata {
    pub head_oid: String,
    pub base_oid: Option<String>,
}

pub trait SnapshotSource: Send + Sync {
    fn metadata(
        &self,
        validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<SnapshotMetadata>>;

    fn files(
        &self,
        head_oid: &str,
        validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<Vec<ProviderChangedFile>>>;

    fn threads(
        &self,
        validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<Vec<ProviderReviewComment>>>;

    fn checks(&self, head_oid: &str) -> SnapshotFuture<'_, Vec<ProviderCheck>>;

    fn commits(&self, head_oid: &str, base_oid: &str) -> SnapshotFuture<'_, Vec<CommitNode>>;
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
    let available_offline = manifest.pinned
        && cached.is_some_and(|record| manifest.available_offline(record.head_oid.as_str()));
    Ok(PullRequestSnapshotStatus { manifest, available_offline })
}

fn initial_resources(head_fetched_at: i64) -> Vec<SnapshotResourceState> {
    SnapshotResource::ALL
        .into_iter()
        .map(|resource| match resource {
            SnapshotResource::Metadata => SnapshotResourceState {
                fetched_at: Some(head_fetched_at),
                complete: true,
                ..SnapshotResourceState::pending(resource)
            },
            _ => SnapshotResourceState::pending(resource),
        })
        .collect()
}

pub async fn pin_pull_request_snapshot(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
    provider_account_id: String,
    pinned_at: i64,
) -> Result<PullRequestSnapshotStatus, Error> {
    let record = cached_pull_request(store, &key).await?.ok_or_else(|| Error::RecordNotFound {
        table: store::PULL_REQUEST_TABLE,
        detail: PULL_REQUEST_NOT_FOUND.to_owned(),
    })?;
    let manifest = store
        .pin_pull_request_snapshot(PullRequestSnapshotManifest {
            key,
            provider_account_id,
            head_oid: record.head_oid.as_str().to_owned(),
            base_oid: record.base_oid.map(|oid| oid.as_str().to_owned()),
            pinned_at,
            resources: initial_resources(record.fetched_at),
            pinned: true,
            opened_at: pinned_at,
        })
        .await?;
    status_of(store, manifest).await
}

pub async fn unpin_pull_request_snapshot(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
) -> Result<bool, Error> {
    store.unpin_pull_request_snapshot(key).await
}

pub async fn read_pull_request_snapshot(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
) -> Result<Option<PullRequestSnapshotStatus>, Error> {
    match store.read_pull_request_snapshot(key).await? {
        Some(manifest) => Ok(Some(status_of(store, manifest).await?)),
        None => Ok(None),
    }
}

pub async fn list_pull_request_snapshots(
    store: &store::SqlStore,
    provider_repository_id: String,
) -> Result<Vec<PullRequestSnapshotStatus>, Error> {
    let manifests = store.list_pull_request_snapshots(provider_repository_id).await?;
    let mut statuses = Vec::with_capacity(manifests.len());
    for manifest in manifests {
        statuses.push(status_of(store, manifest).await?);
    }
    Ok(statuses)
}

fn resource_state(
    manifest: &PullRequestSnapshotManifest,
    resource: SnapshotResource,
) -> Result<SnapshotResourceState, Error> {
    manifest.resources.iter().find(|state| state.resource == resource).cloned().ok_or_else(|| {
        Error::Validation { reason: format!("{MANIFEST_RESOURCE_MISSING}: {}", resource.as_str()) }
    })
}

fn completed(
    resource: SnapshotResource,
    validator: Option<String>,
    now: i64,
) -> SnapshotResourceState {
    SnapshotResourceState {
        validator,
        fetched_at: Some(now),
        complete: true,
        ..SnapshotResourceState::pending(resource)
    }
}

async fn record_state(
    store: &store::SqlStore,
    key: &PullRequestSnapshotKey,
    head_oid: &str,
    state: SnapshotResourceState,
) -> Result<PullRequestSnapshotManifest, Error> {
    store.record_pull_request_snapshot_resource(key.clone(), state, head_oid.to_owned()).await
}

async fn refresh_bodies<T: SnapshotBody + Send + 'static>(
    store: &store::SqlStore,
    key: &PullRequestSnapshotKey,
    head_oid: &str,
    resource: SnapshotResource,
    previous: &SnapshotResourceState,
    fetch: SnapshotFetch<Vec<T>>,
    now: i64,
) -> Result<(), Error> {
    let state = match fetch {
        SnapshotFetch::NotModified => {
            SnapshotResourceState { fetched_at: Some(now), complete: true, ..previous.clone() }
        }
        SnapshotFetch::Fresh { value, validator } => {
            let listed: HashSet<String> =
                value.iter().map(|body| body.stable_id().to_owned()).collect();
            store
                .upsert_pull_request_snapshot_bodies(key.clone(), head_oid.to_owned(), value)
                .await?;
            store
                .prune_pull_request_snapshot_bodies::<T>(key.clone(), head_oid.to_owned(), listed)
                .await?;
            completed(resource, validator, now)
        }
    };
    record_state(store, key, head_oid, state).await?;
    Ok(())
}

async fn refresh_metadata(
    store: &store::SqlStore,
    source: &dyn SnapshotSource,
    manifest: PullRequestSnapshotManifest,
    now: i64,
) -> Result<PullRequestSnapshotManifest, Error> {
    let previous = resource_state(&manifest, SnapshotResource::Metadata)?;
    match source.metadata(previous.validator.as_deref()).await? {
        SnapshotFetch::NotModified => {
            let state = SnapshotResourceState { fetched_at: Some(now), complete: true, ..previous };
            record_state(store, &manifest.key, &manifest.head_oid, state).await
        }
        SnapshotFetch::Fresh { value, validator }
            if value.head_oid == manifest.head_oid && value.base_oid == manifest.base_oid =>
        {
            let state = completed(SnapshotResource::Metadata, validator, now);
            record_state(store, &manifest.key, &manifest.head_oid, state).await
        }
        SnapshotFetch::Fresh { value, validator } => {
            align_cached_pull_request(store, &manifest.key, &value, now).await?;
            let mut resources = initial_resources(now);
            resources.retain(|state| state.resource != SnapshotResource::Metadata);
            resources.push(completed(SnapshotResource::Metadata, validator, now));
            store
                .cache_pull_request_snapshot(PullRequestSnapshotManifest {
                    key: manifest.key,
                    provider_account_id: manifest.provider_account_id,
                    head_oid: value.head_oid,
                    base_oid: value.base_oid,
                    pinned_at: manifest.pinned_at,
                    resources,
                    pinned: manifest.pinned,
                    opened_at: manifest.opened_at,
                })
                .await
        }
    }
}

async fn align_cached_pull_request(
    store: &store::SqlStore,
    key: &PullRequestSnapshotKey,
    metadata: &SnapshotMetadata,
    now: i64,
) -> Result<(), Error> {
    let number = i32::try_from(key.number)
        .map_err(|_| Error::Validation { reason: PULL_REQUEST_NUMBER_INVALID.to_owned() })?;
    store
        .align_pull_request_observation(
            store::RecordId::parse(&key.provider_repository_id)?,
            number,
            store::CommitOid::parse(&metadata.head_oid)?,
            metadata.base_oid.as_deref().map(store::CommitOid::parse).transpose()?,
            now,
        )
        .await?;
    Ok(())
}

fn missing_base() -> Error {
    Error::ReviewRepository { reason: ReviewRepositoryRejection::MissingCommit }
}

pub async fn sync_pull_request_snapshot(
    store: &store::SqlStore,
    source: &dyn SnapshotSource,
    key: &PullRequestSnapshotKey,
    now: i64,
    job: &JobContext,
) -> Result<PullRequestSnapshotStatus, Error> {
    let pinned = store.read_pull_request_snapshot(key.clone()).await?.ok_or_else(|| {
        Error::RecordNotFound {
            table: store::PULL_REQUEST_SNAPSHOT_TABLE,
            detail: NOT_PINNED.to_owned(),
        }
    })?;
    job.report(0, Some(SYNC_STEPS))?;
    let manifest = refresh_metadata(store, source, pinned, now).await?;
    let head_oid = manifest.head_oid.clone();
    job.report(1, Some(SYNC_STEPS))?;

    let previous = resource_state(&manifest, SnapshotResource::FilesAndDiff)?;
    let files = source.files(&head_oid, previous.validator.as_deref()).await?;
    refresh_bodies(store, key, &head_oid, SnapshotResource::FilesAndDiff, &previous, files, now)
        .await?;
    job.report(2, Some(SYNC_STEPS))?;

    let previous = resource_state(&manifest, SnapshotResource::Threads)?;
    let threads = source.threads(previous.validator.as_deref()).await?;
    refresh_bodies(store, key, &head_oid, SnapshotResource::Threads, &previous, threads, now)
        .await?;
    job.report(3, Some(SYNC_STEPS))?;

    let previous = resource_state(&manifest, SnapshotResource::CiChecks)?;
    let checks = SnapshotFetch::Fresh { value: source.checks(&head_oid).await?, validator: None };
    refresh_bodies(store, key, &head_oid, SnapshotResource::CiChecks, &previous, checks, now)
        .await?;
    job.report(4, Some(SYNC_STEPS))?;

    let commits_state = resource_state(&manifest, SnapshotResource::Commits)?;
    let base_oid = manifest.base_oid.as_deref().ok_or_else(missing_base)?;
    let commits =
        SnapshotFetch::Fresh { value: source.commits(&head_oid, base_oid).await?, validator: None };
    refresh_bodies(store, key, &head_oid, SnapshotResource::Commits, &commits_state, commits, now)
        .await?;
    record_state(store, key, &head_oid, completed(SnapshotResource::FileContents, None, now))
        .await?;
    job.report(SYNC_STEPS, Some(SYNC_STEPS))?;

    let synced = store.read_pull_request_snapshot(key.clone()).await?.ok_or_else(|| {
        Error::RecordNotFound {
            table: store::PULL_REQUEST_SNAPSHOT_TABLE,
            detail: NOT_PINNED.to_owned(),
        }
    })?;
    status_of(store, synced).await
}

pub async fn run_pull_request_snapshot_sync(
    scheduler: &GitScheduler,
    scope: &Path,
    store: Arc<store::SqlStore>,
    source: Arc<dyn SnapshotSource>,
    key: PullRequestSnapshotKey,
    now: i64,
) -> Result<PullRequestSnapshotStatus, Error> {
    let job = named_job_for_request(SYNC_JOB_NAME, scope, &key)?;
    scheduler
        .run_background_async(job, move |context| async move {
            sync_pull_request_snapshot(&store, source.as_ref(), &key, now, &context).await
        })
        .await
}
