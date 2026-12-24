use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use shared_errors::Error;
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest};
use workspace_runtime::pull_request_snapshot_remote::{
    PullRequestSnapshotUsage, SnapshotEvictionReport,
};

const ACCOUNT_NOT_CACHED: &str = "Pinned snapshot provider account is not present in the cache";
const REPOSITORY_NOT_CACHED: &str =
    "Pinned snapshot provider repository is not present in the cache";
const ACCOUNT_TABLE: &str = "provider_account";
const REPOSITORY_TABLE: &str = "provider_repository";
const SHARING_MISSING: &str = "snapshot repository is missing from the sharing count";
const SNAPSHOT_NOT_CACHED: &str = "pull request snapshot is not cached";
const SNAPSHOT_ALREADY_EVICTED: &str = "pull request snapshot was already evicted";
const PLANNED_SNAPSHOT_MISSING: &str = "planned eviction is missing from the footprints";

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
    let origin = providers::transport::origin::InstanceOrigin::parse(&account.origin)?;
    git_engine::ManagedReviewKey::parse_with_port(
        account.host.as_str(),
        origin.port(),
        &repository.remote_repository_id,
    )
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

async fn with_review_root<T: Send + 'static>(
    app_data_dir: PathBuf,
    work: impl FnOnce(&git_engine::ManagedReviewRoot) -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(move || work(&git_engine::ManagedReviewRoot::open(&app_data_dir)?))
        .await
        .map_err(|_| Error::ReviewRepository {
            reason: shared_errors::ReviewRepositoryRejection::PreparationPanicked,
        })?
}

async fn sandbox_bytes(
    app_data_dir: PathBuf,
    managed: git_engine::ManagedReviewKey,
) -> Result<Option<u64>, Error> {
    with_review_root(app_data_dir, move |root| {
        git_engine::managed_review_repository_bytes(root, &managed)
    })
    .await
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
    let sandbox_bytes = sandbox_bytes(app_data_dir, managed).await?;
    Ok(Some(PullRequestSnapshotUsage { store_bytes, sandbox_bytes }))
}

#[derive(Debug, Clone)]
pub struct SnapshotFootprint {
    pub key: PullRequestSnapshotKey,
    pub repository: git_engine::ManagedReviewKey,
    pub pinned: bool,
    pub opened_at: i64,
    pub body_bytes: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SnapshotEviction {
    pub snapshots: Vec<PullRequestSnapshotKey>,
    pub repositories: Vec<git_engine::ManagedReviewKey>,
    pub remaining_bytes: u64,
}

fn over_budget(used_bytes: u64, budget_bytes: u64) -> Error {
    Error::SnapshotBudgetExceeded { used_bytes, budget_bytes }
}

fn charge(total: u64, bytes: u64, budget_bytes: u64) -> Result<u64, Error> {
    total.checked_add(bytes).ok_or_else(|| over_budget(u64::MAX, budget_bytes))
}

fn release(total: u64, bytes: u64, budget_bytes: u64) -> Result<u64, Error> {
    total.checked_sub(bytes).ok_or_else(|| over_budget(total, budget_bytes))
}

pub fn plan_eviction(
    footprints: &[SnapshotFootprint],
    sandbox_bytes: &BTreeMap<git_engine::ManagedReviewKey, u64>,
    open: &HashSet<PullRequestSnapshotKey>,
    budget_bytes: u64,
) -> Result<SnapshotEviction, Error> {
    let mut used = 0u64;
    for footprint in footprints {
        used = charge(used, footprint.body_bytes, budget_bytes)?;
        if open.contains(&footprint.key) {
            let alone = match sandbox_bytes.get(&footprint.repository) {
                Some(bytes) => charge(footprint.body_bytes, *bytes, budget_bytes)?,
                None => footprint.body_bytes,
            };
            if alone > budget_bytes {
                return Err(over_budget(alone, budget_bytes));
            }
        }
    }
    for bytes in sandbox_bytes.values() {
        used = charge(used, *bytes, budget_bytes)?;
    }
    let mut sharing: BTreeMap<&git_engine::ManagedReviewKey, usize> = BTreeMap::new();
    for footprint in footprints {
        *sharing.entry(&footprint.repository).or_default() += 1;
    }
    let mut candidates: Vec<&SnapshotFootprint> = footprints
        .iter()
        .filter(|footprint| !footprint.pinned && !open.contains(&footprint.key))
        .collect();
    candidates.sort_by_key(|footprint| footprint.opened_at);
    let mut eviction = SnapshotEviction::default();
    for footprint in candidates {
        if used <= budget_bytes {
            break;
        }
        used = release(used, footprint.body_bytes, budget_bytes)?;
        eviction.snapshots.push(footprint.key.clone());
        let count = sharing
            .get_mut(&footprint.repository)
            .ok_or_else(|| Error::Validation { reason: SHARING_MISSING.to_owned() })?;
        *count -= 1;
        if *count == 0 {
            if let Some(bytes) = sandbox_bytes.get(&footprint.repository) {
                used = release(used, *bytes, budget_bytes)?;
            }
            eviction.repositories.push(footprint.repository.clone());
        }
    }
    eviction.remaining_bytes = used;
    Ok(eviction)
}

pub async fn enforce_snapshot_budget(
    store: &store::SqlStore,
    app_data_dir: &std::path::Path,
    open: &HashSet<PullRequestSnapshotKey>,
) -> Result<SnapshotEviction, Error> {
    enforce_with_budget(store, app_data_dir, open, offline_quota_bytes(store)?).await
}

struct CollectedFootprints {
    footprints: Vec<SnapshotFootprint>,
    sandboxes: BTreeMap<git_engine::ManagedReviewKey, u64>,
    unresolved: Option<Error>,
}

async fn collect_footprints(
    store: &store::SqlStore,
    app_data_dir: &std::path::Path,
) -> Result<CollectedFootprints, Error> {
    let mut footprints = Vec::new();
    let mut sandboxes = BTreeMap::new();
    let mut unresolved: Option<Error> = None;
    for manifest in store.list_all_pull_request_snapshots().await? {
        let repository = match managed_key(store, &manifest).await {
            Ok(repository) => repository,
            Err(error) => {
                unresolved.get_or_insert(error);
                continue;
            }
        };
        if !sandboxes.contains_key(&repository)
            && let Some(bytes) =
                sandbox_bytes(app_data_dir.to_path_buf(), repository.clone()).await?
        {
            sandboxes.insert(repository.clone(), bytes);
        }
        footprints.push(SnapshotFootprint {
            body_bytes: store.pull_request_snapshot_body_bytes(manifest.key.clone()).await?,
            key: manifest.key,
            repository,
            pinned: manifest.pinned,
            opened_at: manifest.opened_at,
        });
    }
    Ok(CollectedFootprints { footprints, sandboxes, unresolved })
}

pub async fn enforce_with_budget(
    store: &store::SqlStore,
    app_data_dir: &std::path::Path,
    open: &HashSet<PullRequestSnapshotKey>,
    budget_bytes: u64,
) -> Result<SnapshotEviction, Error> {
    let CollectedFootprints { footprints, sandboxes, unresolved } =
        collect_footprints(store, app_data_dir).await?;
    let planned = plan_eviction(&footprints, &sandboxes, open, budget_bytes)?;
    let eviction =
        apply_eviction(store, app_data_dir, &footprints, &sandboxes, planned, budget_bytes).await?;
    if eviction.remaining_bytes > budget_bytes {
        return Err(over_budget(eviction.remaining_bytes, budget_bytes));
    }
    match unresolved {
        Some(error) => Err(error),
        None => Ok(eviction),
    }
}

pub async fn evict_snapshot(
    store: &store::SqlStore,
    app_data_dir: &std::path::Path,
    key: PullRequestSnapshotKey,
    open: &HashSet<PullRequestSnapshotKey>,
) -> Result<SnapshotEvictionReport, Error> {
    if open.contains(&key) {
        return Err(Error::SnapshotOpen { number: key.number });
    }
    let CollectedFootprints { footprints, sandboxes, .. } =
        collect_footprints(store, app_data_dir).await?;
    let number = key.number;
    let target = footprints.iter().find(|footprint| footprint.key == key).ok_or_else(|| {
        Error::RecordNotFound {
            table: store::PULL_REQUEST_SNAPSHOT_TABLE,
            detail: SNAPSHOT_NOT_CACHED.to_owned(),
        }
    })?;
    if target.pinned {
        return Err(Error::SnapshotPinned { number });
    }
    let shared = footprints
        .iter()
        .any(|footprint| footprint.key != key && footprint.repository == target.repository);
    let planned = SnapshotEviction {
        snapshots: vec![key.clone()],
        repositories: if shared { Vec::new() } else { vec![target.repository.clone()] },
        remaining_bytes: 0,
    };
    let applied =
        apply_eviction(store, app_data_dir, &footprints, &sandboxes, planned, u64::MAX).await?;
    if applied.snapshots.is_empty() {
        let current = store.read_pull_request_snapshot(key).await?;
        return Err(eviction_refusal(number, current.as_ref()));
    }
    Ok(eviction_report(&applied))
}

pub fn eviction_refusal(number: u64, current: Option<&PullRequestSnapshotManifest>) -> Error {
    match current {
        None => Error::RecordNotFound {
            table: store::PULL_REQUEST_SNAPSHOT_TABLE,
            detail: SNAPSHOT_ALREADY_EVICTED.to_owned(),
        },
        Some(manifest) if manifest.pinned => Error::SnapshotPinned { number },
        Some(_) => Error::SnapshotOpen { number },
    }
}

pub fn eviction_report(eviction: &SnapshotEviction) -> SnapshotEvictionReport {
    SnapshotEvictionReport {
        numbers: eviction.snapshots.iter().map(|key| key.number).collect(),
        repositories: eviction.repositories.len(),
    }
}

pub async fn total_snapshot_usage(
    store: &store::SqlStore,
    app_data_dir: &std::path::Path,
) -> Result<PullRequestSnapshotUsage, Error> {
    let CollectedFootprints { footprints, sandboxes, unresolved } =
        collect_footprints(store, app_data_dir).await?;
    if let Some(error) = unresolved {
        return Err(error);
    }
    let mut store_bytes = 0u64;
    for footprint in &footprints {
        store_bytes = charge(store_bytes, footprint.body_bytes, u64::MAX)?;
    }
    let mut sandbox_total = 0u64;
    for bytes in sandboxes.values() {
        sandbox_total = charge(sandbox_total, *bytes, u64::MAX)?;
    }
    Ok(PullRequestSnapshotUsage {
        store_bytes,
        sandbox_bytes: (!sandboxes.is_empty()).then_some(sandbox_total),
    })
}

pub async fn apply_eviction(
    store: &store::SqlStore,
    app_data_dir: &std::path::Path,
    footprints: &[SnapshotFootprint],
    sandboxes: &BTreeMap<git_engine::ManagedReviewKey, u64>,
    planned: SnapshotEviction,
    budget_bytes: u64,
) -> Result<SnapshotEviction, Error> {
    let by_key: HashMap<&PullRequestSnapshotKey, &SnapshotFootprint> =
        footprints.iter().map(|footprint| (&footprint.key, footprint)).collect();
    let mut applied =
        SnapshotEviction { remaining_bytes: planned.remaining_bytes, ..Default::default() };
    let mut retained = BTreeSet::new();
    for key in planned.snapshots {
        let footprint = by_key
            .get(&key)
            .ok_or_else(|| Error::Validation { reason: PLANNED_SNAPSHOT_MISSING.to_owned() })?;
        match store.evict_pull_request_snapshot(key.clone(), footprint.opened_at).await? {
            store::SnapshotEvictionOutcome::Protected => {
                applied.remaining_bytes =
                    charge(applied.remaining_bytes, footprint.body_bytes, budget_bytes)?;
                retained.insert(footprint.repository.clone());
            }
            store::SnapshotEvictionOutcome::Evicted
            | store::SnapshotEvictionOutcome::AlreadyEvicted => applied.snapshots.push(key),
        }
    }
    for repository in planned.repositories {
        if retained.contains(&repository) {
            if let Some(bytes) = sandboxes.get(&repository) {
                applied.remaining_bytes = charge(applied.remaining_bytes, *bytes, budget_bytes)?;
            }
            continue;
        }
        let removed = repository.clone();
        with_review_root(app_data_dir.to_path_buf(), move |root| {
            git_engine::remove_managed_review_repository(root, &removed)
        })
        .await?;
        applied.repositories.push(repository);
    }
    Ok(applied)
}

pub struct StoreSnapshotBudgetEnforcer {
    pub store: std::sync::Arc<store::SqlStore>,
    pub app_data_dir: PathBuf,
}

impl workspace_runtime::pull_request_sync_coordinator::SnapshotBudgetEnforcer
    for StoreSnapshotBudgetEnforcer
{
    fn enforce(
        &self,
        open: HashSet<PullRequestSnapshotKey>,
    ) -> workspace_runtime::pull_request_snapshot::SnapshotFuture<'_, ()> {
        Box::pin(async move {
            enforce_snapshot_budget(&self.store, &self.app_data_dir, &open).await.map(|_| ())
        })
    }
}
