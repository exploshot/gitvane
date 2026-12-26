use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use shared_errors::{Error, ReviewRepositoryRejection};
use shared_types::CommitNode;
use shared_types::provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment};
use shared_types::pull_request_snapshot::{
    DELTA_WIRE_VERSION, PullRequestSnapshotKey, PullRequestSnapshotManifest,
    PullRequestSnapshotStatus, SnapshotDelta, SnapshotMark, SnapshotResource,
    SnapshotResourceState, SnapshotUpsert,
};
use store::SnapshotBody;
use tokio::sync::{Mutex, mpsc};

use crate::jobs::{GitScheduler, JobContext, named_job_for_request};

const SYNC_JOB_NAME: &str = "pr-snapshot-sync";
const PULL_REQUEST_NOT_FOUND: &str = "pull request is not in the local cache";
const PULL_REQUEST_NUMBER_INVALID: &str = "pull request number is not representable";
const NOT_CACHED: &str = "pull request snapshot is not cached";
const MANIFEST_RESOURCE_MISSING: &str = "snapshot manifest lacks a resource";
const SNAPSHOT_STREAM_CLOSED: &str = "snapshot stream receiver is closed";
const SNAPSHOT_PAGE_CURSOR_REPEATED: &str = "snapshot page cursor repeated";
const SNAPSHOT_PAGE_LIMIT: &str = "snapshot page limit exceeded";
const MAX_SNAPSHOT_PAGES: usize = 10_000;
const SKIPPING_WALK_VALIDATOR: &str = "skipping-walk";
const SYNC_STEPS: u32 = 6;
pub const CURSOR_OVERLAP_SECONDS: i64 = 120;
pub const THREAD_SWEEP_INTERVAL_SECONDS: i64 = 600;
pub const SNAPSHOT_METADATA_ID: &str = "metadata";

pub type SnapshotFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotMetadata {
    pub head_oid: String,
    pub base_oid: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotPriority {
    pub selected: Option<String>,
    pub group: Vec<String>,
}

impl SnapshotPriority {
    fn covered_by(&self, seen: &HashSet<String>) -> bool {
        self.selected.iter().chain(&self.group).all(|path| seen.contains(path))
    }
}

#[derive(Default)]
struct FilesWalk {
    visited: HashSet<String>,
    seen: HashSet<String>,
    stored: HashMap<String, ProviderChangedFile>,
}

impl FilesWalk {
    fn skip_unchanged(&self, delta: &mut SnapshotDelta<ProviderChangedFile>, last_page: bool) {
        delta.replace = false;
        delta.upserts.retain(|upsert| self.stored.get(&upsert.id) != Some(&upsert.body));
        if last_page {
            delta
                .deletes
                .extend(self.stored.keys().filter(|path| !self.seen.contains(*path)).cloned());
        } else {
            delta.mark.validator = Some(SKIPPING_WALK_VALIDATOR.to_owned());
        }
    }
}

#[derive(Debug, Clone)]
pub struct SnapshotStreamEvent {
    pub wire_version: u32,
    pub manifest: PullRequestSnapshotManifest,
}

pub fn snapshot_delta<T: SnapshotBody>(
    synced_head: &str,
    items: Vec<T>,
    mark: SnapshotMark,
    replace: bool,
) -> SnapshotDelta<T> {
    SnapshotDelta {
        resource: T::RESOURCE,
        synced_head: synced_head.to_owned(),
        mark,
        upserts: items
            .into_iter()
            .map(|body| SnapshotUpsert {
                id: body.stable_id().to_owned(),
                provider_version: body.provider_version(),
                body,
            })
            .collect(),
        deletes: Vec::new(),
        replace,
    }
}

pub trait DeltaSource: Send + Sync {
    fn health(&self) -> SnapshotFuture<'_, ()>;

    fn metadata(
        &self,
        head_oid: String,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<SnapshotMetadata>>;

    fn files_page(
        &self,
        head_oid: String,
        base_oid: Option<String>,
        mark: Option<SnapshotMark>,
        page: Option<String>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderChangedFile>>;

    fn threads_since(
        &self,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderReviewComment>>;

    fn checks(
        &self,
        head_oid: String,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderCheck>>;

    fn commits_since(
        &self,
        from: Option<String>,
        head_oid: String,
        base_oid: String,
    ) -> SnapshotFuture<'_, SnapshotDelta<CommitNode>>;
}

pub struct FallbackSource {
    primary: Option<Arc<dyn DeltaSource>>,
    direct: Arc<dyn DeltaSource>,
    primary_down: AtomicBool,
    primary_failure: Mutex<Option<Error>>,
    seen: Mutex<HashSet<(SnapshotResource, String, String)>>,
}

impl FallbackSource {
    pub fn new(primary: Option<Arc<dyn DeltaSource>>, direct: Arc<dyn DeltaSource>) -> Self {
        Self {
            primary,
            direct,
            primary_down: AtomicBool::new(false),
            primary_failure: Mutex::new(None),
            seen: Mutex::new(HashSet::new()),
        }
    }

    pub async fn take_fallback_reason(&self) -> Option<Error> {
        self.primary_failure.lock().await.take()
    }

    async fn route<R, F>(&self, call: F) -> Result<R, Error>
    where
        F: for<'a> Fn(&'a dyn DeltaSource) -> SnapshotFuture<'a, R>,
    {
        let live = self.primary.as_ref().filter(|_| !self.primary_down.load(Ordering::Acquire));
        let Some(primary) = live else {
            return call(self.direct.as_ref()).await;
        };
        match call(primary.as_ref()).await {
            Ok(value) => Ok(value),
            Err(failure) => {
                self.primary_down.store(true, Ordering::Release);
                let mut reported = self.primary_failure.lock().await;
                if reported.is_none() {
                    *reported = Some(failure);
                }
                drop(reported);
                call(self.direct.as_ref()).await
            }
        }
    }

    async fn deduplicated<T>(&self, mut delta: SnapshotDelta<T>) -> SnapshotDelta<T> {
        let resource = delta.resource;
        let replace = delta.replace;
        let mut seen = self.seen.lock().await;
        delta.upserts.retain(|upsert| match &upsert.provider_version {
            Some(version) => seen.insert((resource, upsert.id.clone(), version.clone())) || replace,
            None => true,
        });
        delta
    }
}

impl FallbackSource {
    fn delta<T, F>(&self, call: F) -> SnapshotFuture<'_, SnapshotDelta<T>>
    where
        T: Send + 'static,
        F: for<'a> Fn(&'a dyn DeltaSource) -> SnapshotFuture<'a, SnapshotDelta<T>> + Send + 'static,
    {
        Box::pin(async move {
            let delta = self.route(call).await?;
            Ok(self.deduplicated(delta).await)
        })
    }
}

impl DeltaSource for FallbackSource {
    fn health(&self) -> SnapshotFuture<'_, ()> {
        Box::pin(self.route(|source| source.health()))
    }

    fn metadata(
        &self,
        head_oid: String,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<SnapshotMetadata>> {
        self.delta(move |source| source.metadata(head_oid.clone(), mark.clone()))
    }

    fn files_page(
        &self,
        head_oid: String,
        base_oid: Option<String>,
        mark: Option<SnapshotMark>,
        page: Option<String>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderChangedFile>> {
        self.delta(move |source| {
            source.files_page(head_oid.clone(), base_oid.clone(), mark.clone(), page.clone())
        })
    }

    fn threads_since(
        &self,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderReviewComment>> {
        self.delta(move |source| source.threads_since(mark.clone()))
    }

    fn checks(
        &self,
        head_oid: String,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderCheck>> {
        self.delta(move |source| source.checks(head_oid.clone(), mark.clone()))
    }

    fn commits_since(
        &self,
        from: Option<String>,
        head_oid: String,
        base_oid: String,
    ) -> SnapshotFuture<'_, SnapshotDelta<CommitNode>> {
        self.delta(move |source| {
            source.commits_since(from.clone(), head_oid.clone(), base_oid.clone())
        })
    }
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

pub async fn open_pull_request_snapshot(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
    provider_account_id: String,
    now: i64,
) -> Result<PullRequestSnapshotStatus, Error> {
    let record = cached_pull_request(store, &key).await?.ok_or_else(|| Error::RecordNotFound {
        table: store::PULL_REQUEST_TABLE,
        detail: PULL_REQUEST_NOT_FOUND.to_owned(),
    })?;
    if store.read_pull_request_snapshot(key.clone()).await?.is_none() {
        store
            .cache_pull_request_snapshot(PullRequestSnapshotManifest {
                key: key.clone(),
                provider_account_id,
                head_oid: record.head_oid.as_str().to_owned(),
                base_oid: record.base_oid.map(|oid| oid.as_str().to_owned()),
                pinned_at: now,
                resources: initial_resources(record.fetched_at),
                pinned: false,
                opened_at: now,
            })
            .await?;
    }
    let manifest = store.touch_pull_request_snapshot(key, now).await?;
    status_of(store, manifest).await
}

pub async fn pin_pull_request_snapshot(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
    provider_account_id: String,
    pinned_at: i64,
) -> Result<PullRequestSnapshotStatus, Error> {
    open_pull_request_snapshot(store, key.clone(), provider_account_id, pinned_at).await?;
    let manifest = store.set_pull_request_snapshot_pinned(key, true).await?;
    status_of(store, manifest).await
}

pub async fn unpin_pull_request_snapshot(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
) -> Result<bool, Error> {
    match store.read_pull_request_snapshot(key.clone()).await? {
        Some(manifest) if manifest.pinned => {
            store.set_pull_request_snapshot_pinned(key, false).await?;
            Ok(true)
        }
        _ => Ok(false),
    }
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

fn completed(resource: SnapshotResource, now: i64) -> SnapshotResourceState {
    SnapshotResourceState {
        fetched_at: Some(now),
        complete: true,
        ..SnapshotResourceState::pending(resource)
    }
}

fn metadata_state(head_oid: &str, mark: &SnapshotMark) -> SnapshotResourceState {
    SnapshotResourceState {
        validator: mark.validator.clone(),
        fetched_at: Some(mark.server_at),
        complete: true,
        synced_head: Some(head_oid.to_owned()),
        server_cursor_at: Some(mark.server_at),
        ..SnapshotResourceState::pending(SnapshotResource::Metadata)
    }
}

fn resume_mark(state: &SnapshotResourceState) -> Option<SnapshotMark> {
    state.server_cursor_at.map(|server_at| SnapshotMark {
        validator: state.validator.clone(),
        cursor: state.cursor.clone(),
        server_at: server_at.saturating_sub(CURSOR_OVERLAP_SECONDS),
    })
}

fn head_bound_mark(state: &SnapshotResourceState, head_oid: &str) -> Option<SnapshotMark> {
    if state.synced_head.as_deref() == Some(head_oid) { resume_mark(state) } else { None }
}

fn is_current(state: &SnapshotResourceState, head_oid: &str) -> bool {
    state.complete && state.synced_head.as_deref() == Some(head_oid)
}

async fn record_state(
    store: &store::SqlStore,
    key: &PullRequestSnapshotKey,
    head_oid: &str,
    state: SnapshotResourceState,
) -> Result<PullRequestSnapshotManifest, Error> {
    store.record_pull_request_snapshot_resource(key.clone(), state, head_oid.to_owned()).await
}

async fn emit(
    sink: Option<&mpsc::Sender<SnapshotStreamEvent>>,
    manifest: &PullRequestSnapshotManifest,
) -> Result<(), Error> {
    match sink {
        Some(sink) => sink
            .send(SnapshotStreamEvent {
                wire_version: DELTA_WIRE_VERSION,
                manifest: manifest.clone(),
            })
            .await
            .map_err(|_| Error::Validation { reason: SNAPSHOT_STREAM_CLOSED.to_owned() }),
        None => Ok(()),
    }
}

async fn commit_delta<T: SnapshotBody + Send + 'static>(
    store: &store::SqlStore,
    key: &PullRequestSnapshotKey,
    delta: SnapshotDelta<T>,
    swept_at: Option<i64>,
    sink: Option<&mpsc::Sender<SnapshotStreamEvent>>,
) -> Result<PullRequestSnapshotManifest, Error> {
    let manifest = store.commit_snapshot_delta(key.clone(), delta, swept_at).await?;
    emit(sink, &manifest).await?;
    Ok(manifest)
}

async fn refresh_metadata(
    store: &store::SqlStore,
    source: &dyn DeltaSource,
    manifest: PullRequestSnapshotManifest,
    now: i64,
    sink: Option<&mpsc::Sender<SnapshotStreamEvent>>,
) -> Result<PullRequestSnapshotManifest, Error> {
    let previous = resource_state(&manifest, SnapshotResource::Metadata)?;
    let mut delta = source
        .metadata(manifest.head_oid.clone(), head_bound_mark(&previous, &manifest.head_oid))
        .await?;
    let refreshed = match delta.upserts.pop().map(|upsert| upsert.body) {
        Some(observed)
            if observed.head_oid != manifest.head_oid || observed.base_oid != manifest.base_oid =>
        {
            align_cached_pull_request(store, &manifest.key, &observed, now).await?;
            let mut resources = Vec::with_capacity(SnapshotResource::ALL.len());
            for resource in SnapshotResource::ALL {
                resources.push(match resource {
                    SnapshotResource::Metadata => metadata_state(&observed.head_oid, &delta.mark),
                    SnapshotResource::Threads => resource_state(&manifest, resource)?,
                    _ => SnapshotResourceState::pending(resource),
                });
            }
            store
                .cache_pull_request_snapshot(PullRequestSnapshotManifest {
                    key: manifest.key,
                    provider_account_id: manifest.provider_account_id,
                    head_oid: observed.head_oid,
                    base_oid: observed.base_oid,
                    pinned_at: manifest.pinned_at,
                    resources,
                    pinned: manifest.pinned,
                    opened_at: manifest.opened_at,
                })
                .await?
        }
        _ => {
            let state = metadata_state(&manifest.head_oid, &delta.mark);
            record_state(store, &manifest.key, &manifest.head_oid, state).await?
        }
    };
    emit(sink, &refreshed).await?;
    Ok(refreshed)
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

fn not_cached() -> Error {
    Error::RecordNotFound {
        table: store::PULL_REQUEST_SNAPSHOT_TABLE,
        detail: NOT_CACHED.to_owned(),
    }
}

fn first_files_page(state: &SnapshotResourceState, head_oid: &str) -> Option<Option<String>> {
    if is_current(state, head_oid) {
        return None;
    }
    Some(if holds_only(state, head_oid) { state.cursor.clone() } else { None })
}

fn holds_only(state: &SnapshotResourceState, head_oid: &str) -> bool {
    state.synced_head.as_deref() == Some(head_oid)
        && state.validator.as_deref() != Some(SKIPPING_WALK_VALIDATOR)
}

pub async fn stored_files_at_head(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
    head_oid: String,
) -> Result<Vec<ProviderChangedFile>, Error> {
    store
        .read_pull_request_snapshot_bodies_when(key, move |manifest| {
            manifest.is_some_and(|manifest| {
                manifest.head_oid == head_oid
                    && manifest.resources.iter().any(|state| {
                        state.resource == SnapshotResource::FilesAndDiff
                            && holds_only(state, &head_oid)
                    })
            })
        })
        .await
}

pub(crate) fn files_complete(
    manifest: Option<&PullRequestSnapshotManifest>,
    head_oid: &str,
) -> bool {
    manifest.is_some_and(|manifest| {
        manifest.head_oid == head_oid
            && manifest.resources.iter().any(|state| {
                state.resource == SnapshotResource::FilesAndDiff
                    && is_current(state, head_oid)
                    && holds_only(state, head_oid)
            })
    })
}

pub async fn complete_files_at_head(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
    head_oid: String,
) -> Result<Option<Vec<ProviderChangedFile>>, Error> {
    store
        .read_admitted_pull_request_snapshot_bodies(key, move |manifest| {
            files_complete(manifest, &head_oid)
        })
        .await
}

pub async fn complete_file_at_head(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
    head_oid: String,
    path: String,
) -> Result<Option<Option<ProviderChangedFile>>, Error> {
    store
        .read_admitted_pull_request_snapshot_body(key, path, move |manifest| {
            files_complete(manifest, &head_oid)
        })
        .await
}

pub async fn commits_at_head(
    store: &store::SqlStore,
    key: PullRequestSnapshotKey,
    head_oid: String,
) -> Result<Option<Vec<CommitNode>>, Error> {
    let read = store
        .read_admitted_pull_request_snapshot_bodies::<CommitNode>(key, move |manifest| {
            manifest.is_some_and(|manifest| {
                manifest.head_oid == head_oid
                    && manifest.resources.iter().any(|state| {
                        state.resource == SnapshotResource::Commits && is_current(state, &head_oid)
                    })
            })
        })
        .await?;
    Ok(read.map(parents_first))
}

fn parents_first(mut commits: Vec<CommitNode>) -> Vec<CommitNode> {
    commits.sort_by(|a, b| (b.committer.timestamp, &b.sha).cmp(&(a.committer.timestamp, &a.sha)));
    let mut waiting: HashMap<String, CommitNode> =
        commits.iter().map(|commit| (commit.sha.clone(), commit.clone())).collect();
    let mut ordered = Vec::with_capacity(waiting.len());
    let mut pending: Vec<String> = commits.into_iter().map(|commit| commit.sha).collect();
    while let Some(sha) = pending.pop() {
        let Some(commit) = waiting.get(&sha) else {
            continue;
        };
        let parents: Vec<String> =
            commit.parents.iter().filter(|parent| waiting.contains_key(*parent)).cloned().collect();
        if parents.is_empty() {
            ordered.extend(waiting.remove(&sha));
        } else {
            pending.push(sha);
            pending.extend(parents.into_iter().rev());
        }
    }
    ordered
}

async fn fetch_files_page(
    store: &store::SqlStore,
    source: &dyn DeltaSource,
    manifest: &PullRequestSnapshotManifest,
    page: Option<String>,
    walk: &mut FilesWalk,
    sink: Option<&mpsc::Sender<SnapshotStreamEvent>>,
) -> Result<(PullRequestSnapshotManifest, Option<String>), Error> {
    let state = resource_state(manifest, SnapshotResource::FilesAndDiff)?;
    let mut delta = source
        .files_page(
            manifest.head_oid.clone(),
            manifest.base_oid.clone(),
            head_bound_mark(&state, &manifest.head_oid),
            page,
        )
        .await?;
    let next = delta.mark.cursor.clone();
    walk.seen.extend(delta.upserts.iter().map(|upsert| upsert.id.clone()));
    if !walk.stored.is_empty() {
        walk.skip_unchanged(&mut delta, next.is_none());
    }
    Ok((commit_delta(store, &manifest.key, delta, None, sink).await?, next))
}

async fn fetch_files_until(
    store: &store::SqlStore,
    source: &dyn DeltaSource,
    mut manifest: PullRequestSnapshotManifest,
    mut next: Option<String>,
    walk: &mut FilesWalk,
    covered: impl Fn(&HashSet<String>) -> Result<bool, Error>,
    sink: Option<&mpsc::Sender<SnapshotStreamEvent>>,
) -> Result<(PullRequestSnapshotManifest, Option<String>), Error> {
    while !covered(&walk.seen)? {
        let Some(cursor) = next.take() else { break };
        if !walk.visited.insert(cursor.clone()) {
            return Err(Error::Validation { reason: SNAPSHOT_PAGE_CURSOR_REPEATED.to_owned() });
        }
        if walk.visited.len() > MAX_SNAPSHOT_PAGES {
            return Err(Error::Validation { reason: SNAPSHOT_PAGE_LIMIT.to_owned() });
        }
        (manifest, next) =
            fetch_files_page(store, source, &manifest, Some(cursor), walk, sink).await?;
    }
    Ok((manifest, next))
}

async fn refresh_threads(
    store: &store::SqlStore,
    source: &dyn DeltaSource,
    manifest: PullRequestSnapshotManifest,
    now: i64,
    sink: Option<&mpsc::Sender<SnapshotStreamEvent>>,
) -> Result<PullRequestSnapshotManifest, Error> {
    let state = resource_state(&manifest, SnapshotResource::Threads)?;
    let sweep_due = state
        .swept_at
        .is_none_or(|swept_at| now.saturating_sub(swept_at) >= THREAD_SWEEP_INTERVAL_SECONDS);
    let mark = if sweep_due { None } else { resume_mark(&state) };
    let mut delta = source.threads_since(mark).await?;
    delta.synced_head = manifest.head_oid.clone();
    commit_delta(store, &manifest.key, delta, sweep_due.then_some(now), sink).await
}

pub async fn refresh_pull_request_threads(
    store: &store::SqlStore,
    source: &dyn DeltaSource,
    key: &PullRequestSnapshotKey,
    now: i64,
) -> Result<(), Error> {
    let manifest = store.read_pull_request_snapshot(key.clone()).await?.ok_or_else(not_cached)?;
    let mut delta = source.threads_since(None).await?;
    delta.synced_head = manifest.head_oid;
    commit_delta(store, key, delta, Some(now), None).await.map(drop)
}

pub async fn sync_pull_request_snapshot(
    store: &store::SqlStore,
    source: &dyn DeltaSource,
    key: &PullRequestSnapshotKey,
    now: i64,
    job: &JobContext,
    sink: Option<&mpsc::Sender<SnapshotStreamEvent>>,
) -> Result<PullRequestSnapshotStatus, Error> {
    sync_pull_request_snapshot_reporting(
        store,
        source,
        key,
        now,
        |step| job.report(step, Some(SYNC_STEPS)),
        || Ok(SnapshotPriority::default()),
        sink,
    )
    .await
}

pub async fn sync_pull_request_snapshot_reporting(
    store: &store::SqlStore,
    source: &dyn DeltaSource,
    key: &PullRequestSnapshotKey,
    now: i64,
    report: impl Fn(u32) -> Result<(), Error>,
    priority: impl Fn() -> Result<SnapshotPriority, Error>,
    sink: Option<&mpsc::Sender<SnapshotStreamEvent>>,
) -> Result<PullRequestSnapshotStatus, Error> {
    let stored = store.read_pull_request_snapshot(key.clone()).await?.ok_or_else(not_cached)?;
    let commits_before = resource_state(&stored, SnapshotResource::Commits)?;
    let commits_from = commits_before.complete.then_some(commits_before.synced_head).flatten();
    let base_before = stored.base_oid.clone();
    report(0)?;
    source.health().await?;

    let manifest = refresh_metadata(store, source, stored, now, sink).await?;
    let head_oid = manifest.head_oid.clone();
    report(1)?;

    let files = resource_state(&manifest, SnapshotResource::FilesAndDiff)?;
    let mut walk = FilesWalk::default();
    let first_page = first_files_page(&files, &head_oid);
    match &first_page {
        Some(Some(_)) => {
            let stored: Vec<ProviderChangedFile> =
                store.read_pull_request_snapshot_bodies(key.clone()).await?;
            walk.seen.extend(stored.into_iter().map(|file| file.path));
        }
        Some(None) => {
            let stored: Vec<ProviderChangedFile> =
                store.read_pull_request_snapshot_bodies(key.clone()).await?;
            walk.stored = stored.into_iter().map(|file| (file.path.clone(), file)).collect();
        }
        None => {}
    }
    let (manifest, files_next) = match first_page {
        Some(page) => fetch_files_page(store, source, &manifest, page, &mut walk, sink).await?,
        None => (manifest, None),
    };
    let skipping = !walk.stored.is_empty();
    let (manifest, files_next) = fetch_files_until(
        store,
        source,
        manifest,
        files_next,
        &mut walk,
        |seen| Ok(!skipping && priority()?.covered_by(seen)),
        sink,
    )
    .await?;
    report(2)?;

    let manifest = refresh_threads(store, source, manifest, now, sink).await?;
    report(3)?;

    let (manifest, _) =
        fetch_files_until(store, source, manifest, files_next, &mut walk, |_| Ok(false), sink)
            .await?;
    report(4)?;

    let checks = resource_state(&manifest, SnapshotResource::CiChecks)?;
    let delta = source.checks(head_oid.clone(), head_bound_mark(&checks, &head_oid)).await?;
    let manifest = commit_delta(store, key, delta, None, sink).await?;
    report(5)?;

    let commits = resource_state(&manifest, SnapshotResource::Commits)?;
    if !is_current(&commits, &head_oid) {
        let base_oid = manifest.base_oid.clone().ok_or_else(missing_base)?;
        let from = if manifest.base_oid == base_before { commits_from } else { None };
        let delta = source.commits_since(from, head_oid.clone(), base_oid).await?;
        commit_delta(store, key, delta, None, sink).await?;
    }
    let contents = completed(SnapshotResource::FileContents, now);
    let recorded = record_state(store, key, &head_oid, contents).await?;
    emit(sink, &recorded).await?;
    report(SYNC_STEPS)?;

    let synced = store.read_pull_request_snapshot(key.clone()).await?.ok_or_else(not_cached)?;
    status_of(store, synced).await
}

pub async fn run_pull_request_snapshot_sync(
    scheduler: &GitScheduler,
    scope: &Path,
    store: Arc<store::SqlStore>,
    source: Arc<dyn DeltaSource>,
    key: PullRequestSnapshotKey,
    now: i64,
    sink: Option<mpsc::Sender<SnapshotStreamEvent>>,
) -> Result<PullRequestSnapshotStatus, Error> {
    let job = named_job_for_request(SYNC_JOB_NAME, scope, &key)?;
    scheduler
        .run_background_async(job, move |context| async move {
            sync_pull_request_snapshot(&store, source.as_ref(), &key, now, &context, sink.as_ref())
                .await
        })
        .await
}
