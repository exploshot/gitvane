use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use providers::advisory::{
    AdvisoryDownload, AdvisoryTransport, BundleRequest, FirstRequestAnnouncer,
    OSV_BULK_ORIGIN_ALLOWLIST, download_bundle,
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

const OPERATION: &str = "dependency insights";
const SECONDS_PER_HOUR: u64 = 3_600;
const ADVISORY_SYNC_CHECK_INTERVAL: Duration =
    Duration::from_secs(SECONDS_PER_HOUR * shared_types::MIN_ADVISORY_SYNC_CADENCE_HOURS as u64);
const ADVISORY_IDLE_RECHECK_INTERVAL: Duration = Duration::from_secs(60);
const SCHEDULER_GENERATION_STEP: u32 = 1;
const SCHEDULER_STATUS_LOCK: &str = "advisory scheduler status lock is poisoned";
const SCHEDULER_GENERATION_EXHAUSTED: &str = "advisory scheduler generation is exhausted";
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

pub struct AdvisorySchedulerStatus<E> {
    latest: StdMutex<Option<ScheduledCorpusSnapshot<E>>>,
}

pub enum SchedulerRestoreState {
    Available,
    Unavailable(SchedulerUnavailableReason),
}

pub enum SchedulerUnavailableReason {
    MissingSnapshot,
    RestoreFailed(String),
}

pub struct RestoredSchedulerStatus<E> {
    pub status: AdvisorySchedulerStatus<E>,
    pub state: SchedulerRestoreState,
}

impl<E> Default for AdvisorySchedulerStatus<E> {
    fn default() -> Self {
        Self { latest: StdMutex::new(None) }
    }
}

impl<E: Clone> AdvisorySchedulerStatus<E> {
    pub fn latest(&self) -> shared_errors::Result<Option<ScheduledCorpusSnapshot<E>>> {
        let latest = self.latest.lock().map_err(|_| invalid(SCHEDULER_STATUS_LOCK))?;
        Ok(latest.clone())
    }

    pub fn record(
        &self,
        result: &Result<AdvisoryCorpusSyncOutcome, E>,
    ) -> shared_errors::Result<ScheduledCorpusSnapshot<E>> {
        let mut latest = self.latest.lock().map_err(|_| invalid(SCHEDULER_STATUS_LOCK))?;
        let previous = latest.as_ref().map_or(0, |snapshot| snapshot.generation);
        let generation = previous
            .checked_add(SCHEDULER_GENERATION_STEP)
            .ok_or_else(|| invalid(SCHEDULER_GENERATION_EXHAUSTED))?;
        let snapshot = match result {
            Ok(outcome) => {
                ScheduledCorpusSnapshot { generation, outcome: Some(outcome.clone()), error: None }
            }
            Err(error) => {
                ScheduledCorpusSnapshot { generation, outcome: None, error: Some(error.clone()) }
            }
        };
        *latest = Some(snapshot.clone());
        Ok(snapshot)
    }
}

impl<E: Clone + DeserializeOwned> AdvisorySchedulerStatus<E> {
    pub fn from_store(store: &store::SqlStore) -> shared_errors::Result<Self> {
        Ok(Self { latest: StdMutex::new(read_scheduled_snapshot(store)?) })
    }

    pub fn restore_or_unavailable(store: &store::SqlStore) -> RestoredSchedulerStatus<E> {
        let restored =
            Self::from_store(store).and_then(|status| Ok((status.latest()?.is_some(), status)));
        match restored {
            Ok((true, status)) => {
                RestoredSchedulerStatus { status, state: SchedulerRestoreState::Available }
            }
            Ok((false, _)) => RestoredSchedulerStatus {
                status: Self::default(),
                state: SchedulerRestoreState::Unavailable(
                    SchedulerUnavailableReason::MissingSnapshot,
                ),
            },
            Err(error) => RestoredSchedulerStatus {
                status: Self::default(),
                state: SchedulerRestoreState::Unavailable(
                    SchedulerUnavailableReason::RestoreFailed(error.to_string()),
                ),
            },
        }
    }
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

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: OPERATION.to_owned(),
            detail: detail.to_owned(),
        },
    }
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

pub async fn run_scheduler_with<F, Fut, E, P>(
    mut stop: tokio::sync::watch::Receiver<bool>,
    mut sync: F,
    mut publish: P,
) where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<AdvisoryCorpusSyncOutcome>, E>>,
    P: FnMut(Result<Option<AdvisoryCorpusSyncOutcome>, E>),
{
    loop {
        if *stop.borrow() {
            return;
        }
        let result = tokio::select! {
            result = sync() => result,
            changed = stop.changed() => {
                if changed.is_err() {
                    return;
                }
                return;
            }
        };
        if *stop.borrow() {
            return;
        }
        let wait = if matches!(result, Ok(None)) {
            ADVISORY_IDLE_RECHECK_INTERVAL
        } else {
            ADVISORY_SYNC_CHECK_INTERVAL
        };
        publish(result);
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    return;
                }
            }
        }
    }
}

pub async fn run_corpus_refresh<L, LF, P>(
    stop: tokio::sync::watch::Receiver<bool>,
    sync: &AdvisoryCorpusSync,
    directory: PathBuf,
    load_settings: L,
    announce: FirstRequestAnnouncer,
    publish: P,
) where
    L: Fn() -> LF,
    LF: Future<Output = shared_errors::Result<DependencyInsightSettings>>,
    P: FnMut(shared_errors::Result<Option<AdvisoryCorpusSyncOutcome>>),
{
    run_scheduler_with(
        stop,
        || {
            let directory = directory.clone();
            let announce = Arc::clone(&announce);
            let settings = load_settings();
            async move {
                let settings = settings.await?;
                if !settings.network_mode.is_online() {
                    return Ok(None);
                }
                let request = SyncAdvisoryCorpusRequest {
                    ecosystems: settings.enabled_ecosystems.clone(),
                    budget_bytes: settings.corpus_budget_bytes,
                    force: false,
                };
                let transport = providers::advisory::ReqwestAdvisoryTransport::new()?
                    .announcing_first_request(announce);
                sync.sync_if_due(directory, request, settings.sync_cadence_hours, &transport).await
            }
        },
        publish,
    )
    .await;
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
        let ecosystems = request.ecosystems.clone();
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
                        byte_budget: budget.min(MAX_ADVISORY_BUNDLE_BYTES),
                        fetched_at_millis: now()?,
                        previous,
                        expected_sha256: None,
                    },
                )
                .await
            }
            .await;
            let download = match download {
                Ok(download) => download,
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
        if imported.is_empty() {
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
