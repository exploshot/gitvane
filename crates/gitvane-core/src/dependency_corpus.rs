use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use providers::advisory::{
    AdvisoryDownload, AdvisoryTransport, BundleRequest, ChangeRequest, OSV_BULK_ORIGIN_ALLOWLIST,
    download_bundle, download_changes,
};
use providers::transport::conditional::ValidatorCache;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{
    AdvisoryCorpusSyncOutcome, AdvisoryFreshness, CorpusSyncFailure, CorpusSyncFailureReason,
    DEPENDENCY_ECOSYSTEMS, DependencyInsightSettings, Ecosystem, EcosystemCorpusStatus,
    MAX_ADVISORY_BUNDLE_BYTES, SyncAdvisoryCorpusRequest,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::dependency_local::now_millis as now;
use crate::dependency_requests::invalid;

const SECONDS_PER_HOUR: u64 = 3_600;
const ADVISORY_SYNC_CHECK_INTERVAL: Duration =
    Duration::from_secs(SECONDS_PER_HOUR * shared_types::MIN_ADVISORY_SYNC_CADENCE_HOURS as u64);
const ADVISORY_IDLE_RECHECK_INTERVAL: Duration = Duration::from_secs(60);
const SCHEDULER_SNAPSHOT_INVALID: &str = "scheduled advisory corpus snapshot is invalid";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledCorpusError<C> {
    pub code: C,
    pub message: String,
    pub refusal: Option<shared_types::ipc_refusal::IpcRefusal>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledCorpusSnapshot<E> {
    pub generation: u32,
    pub outcome: Option<AdvisoryCorpusSyncOutcome>,
    pub error: Option<E>,
}

pub fn read_scheduled_snapshot<E: DeserializeOwned>(
    store: &store::SqlStore,
) -> shared_errors::Result<Option<ScheduledCorpusSnapshot<E>>> {
    let Some(value) = store::get_scheduled_advisory_corpus_snapshot(store)? else {
        return Ok(None);
    };
    let snapshot: ScheduledCorpusSnapshot<E> =
        serde_json::from_value(value).map_err(|_| invalid(SCHEDULER_SNAPSHOT_INVALID))?;
    if snapshot.generation == 0 || snapshot.outcome.is_some() == snapshot.error.is_some() {
        return Err(invalid(SCHEDULER_SNAPSHOT_INVALID));
    }
    Ok(Some(snapshot))
}

async fn read<T: Send + 'static>(
    operation: impl FnOnce() -> shared_errors::Result<T> + Send + 'static,
) -> shared_errors::Result<T> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| invalid(&format!("{INSTALL_WORKER}: {error}")))?
}

pub fn advisory_corpus_sync_due(
    provenance: &[shared_types::AdvisoryProvenance],
    now_millis: i64,
    cadence_hours: u32,
) -> bool {
    provenance.iter().any(|bundle| {
        bundle.freshness != AdvisoryFreshness::Fresh
            || bundle.freshness_at(now_millis, cadence_hours) != AdvisoryFreshness::Fresh
    })
}

fn smallest_bundle_first(ecosystems: &[Ecosystem]) -> Vec<Ecosystem> {
    let mut ordered = ecosystems.to_vec();
    ordered.sort_by_key(|ecosystem| match ecosystem {
        Ecosystem::CratesIo => 0,
        Ecosystem::NuGet => 1,
        Ecosystem::Go | Ecosystem::Maven => 2,
        Ecosystem::PyPi => 3,
        Ecosystem::Npm => 4,
        Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => 5,
    });
    ordered.retain(|ecosystem| ecosystem.has_public_data());
    ordered
}

async fn refresh_due_ecosystems<T, A, P>(
    sync: &AdvisoryCorpusSync,
    directory: &Path,
    settings: shared_errors::Result<DependencyInsightSettings>,
    connect: &T,
    publish: &mut P,
) -> Duration
where
    T: Fn() -> shared_errors::Result<A>,
    A: AdvisoryTransport,
    P: FnMut(Option<Ecosystem>, shared_errors::Result<Option<AdvisoryCorpusSyncOutcome>>),
{
    let settings = match settings {
        Ok(settings) => settings,
        Err(error) => {
            publish(None, Err(error));
            return ADVISORY_SYNC_CHECK_INTERVAL;
        }
    };
    let mut wait = ADVISORY_IDLE_RECHECK_INTERVAL;
    for ecosystem in smallest_bundle_first(&settings.enabled_ecosystems) {
        let result = async {
            let transport = connect()?;
            let request = SyncAdvisoryCorpusRequest {
                ecosystems: vec![ecosystem],
                budget_bytes: settings.corpus_budget_bytes,
                force: false,
            };
            let cadence = settings.sync_cadence_hours;
            sync.sync_if_due(directory.to_path_buf(), request, cadence, &transport).await
        }
        .await;
        if !matches!(result, Ok(None)) {
            wait = ADVISORY_SYNC_CHECK_INTERVAL;
        }
        publish(Some(ecosystem), result);
    }
    wait
}

pub async fn run_corpus_refresh<L, LF, T, A, P>(
    mut stop: tokio::sync::watch::Receiver<bool>,
    sync: &AdvisoryCorpusSync,
    directory: PathBuf,
    load_settings: L,
    connect: T,
    mut publish: P,
) where
    L: Fn() -> LF,
    LF: Future<Output = shared_errors::Result<DependencyInsightSettings>>,
    T: Fn() -> shared_errors::Result<A>,
    A: AdvisoryTransport,
    P: FnMut(Option<Ecosystem>, shared_errors::Result<Option<AdvisoryCorpusSyncOutcome>>),
{
    while !*stop.borrow() {
        let refresh = async {
            let settings = load_settings().await;
            refresh_due_ecosystems(sync, &directory, settings, &connect, &mut publish).await
        };
        let wait = tokio::select! {
            wait = refresh => wait,
            _ = stop.changed() => return,
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = stop.changed() => return,
        }
    }
}

const INSTALL_WORKER: &str = "advisory installation worker failed";
const SYNC_LOCK_FILE: &str = "advisory-corpus-sync.lock";
const SYNC_LOCK_OPERATION: &str = "advisory_corpus_sync_lock";
const EMPTY_SYNC: &str = "advisory sync requires a bounded ecosystem selection";
const INVALID_INSTALL: &str = "advisory sync has no valid revision or timestamp";
const SYNC_FAILURE_MESSAGE: &str = "advisory corpus sync failed";
const MAX_SYNC_FAILURE_MESSAGE_BYTES: usize = shared_types::MAX_ADVISORY_SUMMARY_BYTES;

fn bounded_failure_message(message: &str) -> String {
    let mut bounded = String::new();
    for character in message.chars() {
        let safe =
            if character.is_control() || character.is_whitespace() { ' ' } else { character };
        if bounded.len() + safe.len_utf8() > MAX_SYNC_FAILURE_MESSAGE_BYTES {
            break;
        }
        bounded.push(safe);
    }
    if bounded.trim().is_empty() { SYNC_FAILURE_MESSAGE.to_owned() } else { bounded }
}

fn sync_lock_error(path: &Path, error: std::io::Error) -> Error {
    Error::Repo {
        operation: SYNC_LOCK_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}

fn sync_lock_file(directory: &Path) -> shared_errors::Result<File> {
    fs::create_dir_all(directory).map_err(|error| sync_lock_error(directory, error))?;
    let path = directory.join(SYNC_LOCK_FILE);
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| sync_lock_error(&path, error))
}

struct AdvisorySyncLock(File);

impl Drop for AdvisorySyncLock {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            eprintln!("{SYNC_LOCK_OPERATION}: {error}");
        }
    }
}

fn try_sync_lock(directory: &Path) -> shared_errors::Result<Arc<AdvisorySyncLock>> {
    let file = sync_lock_file(directory)?;
    file.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => Error::AdvisoryCorpusSyncBusy,
        fs::TryLockError::Error(error) => sync_lock_error(directory, error),
    })?;
    Ok(Arc::new(AdvisorySyncLock(file)))
}

async fn wait_sync_lock(directory: PathBuf) -> shared_errors::Result<Arc<AdvisorySyncLock>> {
    read(move || {
        let file = sync_lock_file(&directory)?;
        file.lock().map_err(|error| sync_lock_error(&directory, error))?;
        Ok(Arc::new(AdvisorySyncLock(file)))
    })
    .await
}

struct SyncState {
    validators: ValidatorCache,
    revisions: BTreeMap<Ecosystem, String>,
}

async fn apply_changed_records(
    directory: &Path,
    budget: u64,
    transport: &dyn AdvisoryTransport,
    request: ChangeRequest,
    lock: &Arc<AdvisorySyncLock>,
) -> shared_errors::Result<bool> {
    let ecosystem = request.ecosystem();
    let Some(changes) = download_changes(transport, request).await? else {
        return Ok(false);
    };
    let root = directory.to_path_buf();
    let install_lock = Arc::clone(lock);
    let applied = read(move || {
        let mut corpus = store::advisory::AdvisoryStore::open_with_budget(&root, budget)?;
        corpus.apply_changes(ecosystem, changes)?;
        corpus.update_pointer(now()?)?;
        drop(install_lock);
        Ok(())
    })
    .await;
    match applied {
        Ok(()) => Ok(true),
        Err(error) => {
            tracing::warn!(%error, "advisory changes refused, loading the archive");
            Ok(false)
        }
    }
}

pub struct AdvisoryCorpusSync {
    state: Arc<Mutex<SyncState>>,
}

impl AdvisoryCorpusSync {
    pub fn new() -> shared_errors::Result<Self> {
        Ok(Self {
            state: Arc::new(Mutex::new(SyncState {
                validators: ValidatorCache::new()?,
                revisions: BTreeMap::new(),
            })),
        })
    }

    pub async fn sync(
        &self,
        directory: PathBuf,
        request: SyncAdvisoryCorpusRequest,
        transport: &dyn AdvisoryTransport,
    ) -> shared_errors::Result<AdvisoryCorpusSyncOutcome> {
        let session =
            Arc::clone(&self.state).try_lock_owned().map_err(|_| Error::AdvisoryCorpusSyncBusy)?;
        let lock = try_sync_lock(&directory)?;
        self.sync_locked(directory, request, transport, session, lock).await
    }

    pub async fn sync_if_due(
        &self,
        directory: PathBuf,
        request: SyncAdvisoryCorpusRequest,
        cadence_hours: u32,
        transport: &dyn AdvisoryTransport,
    ) -> shared_errors::Result<Option<AdvisoryCorpusSyncOutcome>> {
        let session = Arc::clone(&self.state).lock_owned().await;
        let lock = wait_sync_lock(directory.clone()).await?;
        let ecosystems = request.ecosystems.clone();
        let budget = request.budget_bytes;
        let root = directory.clone();
        let provenance = read(move || {
            let mut corpus = store::advisory::AdvisoryStore::open_with_budget(&root, budget)?;
            let checked_at = now()?;
            ecosystems
                .into_iter()
                .map(|ecosystem| corpus.provenance(ecosystem, checked_at))
                .collect::<shared_errors::Result<Vec<_>>>()
        })
        .await?;
        if !advisory_corpus_sync_due(&provenance, now()?, cadence_hours) {
            return Ok(None);
        }
        self.sync_locked(directory, request, transport, session, lock).await.map(Some)
    }

    async fn sync_locked(
        &self,
        directory: PathBuf,
        request: SyncAdvisoryCorpusRequest,
        transport: &dyn AdvisoryTransport,
        mut session: OwnedMutexGuard<SyncState>,
        lock: Arc<AdvisorySyncLock>,
    ) -> shared_errors::Result<AdvisoryCorpusSyncOutcome> {
        if request.ecosystems.is_empty() || request.ecosystems.len() > DEPENDENCY_ECOSYSTEMS.len() {
            return Err(invalid(EMPTY_SYNC));
        }
        DependencyInsightSettings {
            enabled_ecosystems: request.ecosystems.clone(),
            corpus_budget_bytes: request.budget_bytes,
            ..DependencyInsightSettings::default()
        }
        .validated()?;
        let ecosystems = smallest_bundle_first(&request.ecosystems);
        let budget = request.budget_bytes;
        let mut failures = Vec::new();
        let mut imported = Vec::new();
        for ecosystem in ecosystems.iter().copied() {
            let root = directory.clone();
            let download = async {
                let previous = read(move || {
                    store::advisory::AdvisoryStore::open_with_budget(&root, budget)?
                        .provenance(ecosystem, now()?)
                })
                .await?;
                let byte_budget = budget.min(MAX_ADVISORY_BUNDLE_BYTES);
                let changes = if request.force {
                    None
                } else {
                    ChangeRequest::since(&previous, ecosystem, byte_budget, now()?)
                };
                if let Some(changes) = changes {
                    session.revisions.remove(&ecosystem);
                    if apply_changed_records(&directory, budget, transport, changes, &lock).await? {
                        return Ok(None);
                    }
                }
                let previous = if !request.force
                    && session.revisions.get(&ecosystem) == previous.bundle_revision_sha256.as_ref()
                {
                    Some(&previous)
                } else {
                    None
                };
                download_bundle(
                    transport,
                    &session.validators,
                    BundleRequest {
                        origin: OSV_BULK_ORIGIN_ALLOWLIST[0],
                        ecosystem,
                        byte_budget,
                        fetched_at_millis: now()?,
                        previous,
                        expected_sha256: None,
                    },
                )
                .await
                .map(Some)
            }
            .await;
            let download = match download {
                Ok(Some(download)) => download,
                Ok(None) => {
                    imported.push(ecosystem);
                    continue;
                }
                Err(error) => {
                    failures.push(CorpusSyncFailure {
                        ecosystem,
                        reason: CorpusSyncFailureReason::Download,
                        message: bounded_failure_message(&error.to_string()),
                    });
                    continue;
                }
            };
            let root = directory.clone();
            let install_lock = Arc::clone(&lock);
            let installed = tokio::task::spawn_blocking(move || {
                let result = (|| -> shared_errors::Result<()> {
                    let mut corpus =
                        store::advisory::AdvisoryStore::open_with_budget(&root, budget)?;
                    let (provenance, pending) = match download {
                        AdvisoryDownload::Staged(mut staged) => {
                            if staged.provenance.freshness != AdvisoryFreshness::Fresh {
                                return Err(invalid(INVALID_INSTALL));
                            }
                            let provenance = staged.provenance.clone();
                            let revision = provenance
                                .bundle_revision_sha256
                                .as_deref()
                                .ok_or_else(|| invalid(INVALID_INSTALL))?;
                            let fetched = provenance
                                .fetched_at_millis
                                .ok_or_else(|| invalid(INVALID_INSTALL))?;
                            let markers = staged.inspection.rejected_packages.clone();
                            corpus.replace_ecosystem(
                                ecosystem,
                                revision,
                                fetched,
                                staged.packages()?,
                                &markers,
                            )?;
                            (provenance, Some(staged.pending_validator))
                        }
                        AdvisoryDownload::NotModified { provenance, .. } => {
                            let revision = provenance
                                .bundle_revision_sha256
                                .as_deref()
                                .ok_or_else(|| invalid(INVALID_INSTALL))?;
                            let fetched = provenance
                                .fetched_at_millis
                                .ok_or_else(|| invalid(INVALID_INSTALL))?;
                            corpus.revalidate_ecosystem(ecosystem, revision, fetched)?;
                            (provenance, None)
                        }
                    };
                    corpus.update_pointer(now()?)?;
                    if let Some(pending) = pending {
                        session
                            .validators
                            .commit(pending.account_scope(), std::slice::from_ref(&pending))?;
                    }
                    let revision = provenance
                        .bundle_revision_sha256
                        .ok_or_else(|| invalid(INVALID_INSTALL))?;
                    session.revisions.insert(ecosystem, revision);
                    Ok(())
                })();
                drop(install_lock);
                (session, result)
            })
            .await;
            match installed {
                Ok((returned, result)) => {
                    session = returned;
                    if let Err(error) = result {
                        failures.push(CorpusSyncFailure {
                            ecosystem,
                            reason: CorpusSyncFailureReason::Install,
                            message: bounded_failure_message(&error.to_string()),
                        });
                    } else {
                        imported.push(ecosystem);
                    }
                }
                Err(error) => {
                    session = Arc::clone(&self.state).lock_owned().await;
                    failures.push(CorpusSyncFailure {
                        ecosystem,
                        reason: CorpusSyncFailureReason::Worker,
                        message: bounded_failure_message(&format!("{INSTALL_WORKER}: {error}")),
                    });
                }
            }
        }
        if imported.is_empty() && !ecosystems.is_empty() {
            return Err(Error::DependencyInsights {
                reason: DependencyInsightsRejection::CorpusSyncFailed {
                    failures: failures
                        .iter()
                        .map(|failure| format!("{}: {}", failure.ecosystem.name(), failure.message))
                        .collect::<Vec<_>>()
                        .join("; "),
                },
            });
        }
        read(move || {
            let mut corpus = store::advisory::AdvisoryStore::open_with_budget(&directory, budget)?;
            let checked_at = now()?;
            let status = corpus.status_for_ecosystems(checked_at, &ecosystems)?;
            let ecosystems = ecosystems
                .into_iter()
                .map(|ecosystem| {
                    Ok(EcosystemCorpusStatus {
                        ecosystem,
                        status: corpus.status_for_ecosystems(checked_at, &[ecosystem])?,
                    })
                })
                .collect::<shared_errors::Result<Vec<_>>>()?;
            drop(session);
            Ok(AdvisoryCorpusSyncOutcome { status, ecosystems, imported, failures })
        })
        .await
    }
}
