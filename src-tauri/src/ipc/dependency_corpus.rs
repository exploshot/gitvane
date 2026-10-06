use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use providers::advisory::{
    AdvisoryDownload, AdvisoryTransport, BundleRequest, OSV_BULK_ORIGIN_ALLOWLIST, download_bundle,
};
use providers::transport::conditional::ValidatorCache;
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{
    AdvisoryCorpusSyncOutcome, AdvisoryFreshness, CorpusSyncFailure, CorpusSyncFailureReason,
    DEPENDENCY_ECOSYSTEMS, DependencyInsightSettings, Ecosystem, EcosystemCorpusStatus,
    MAX_ADVISORY_BUNDLE_BYTES, SyncAdvisoryCorpusRequest,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::{GitOperationKind, IpcError, dispatch, invalid, now};

const INSTALL_WORKER: &str = "advisory installation worker failed";
const SYNC_BUSY: &str = "an advisory corpus sync is already running";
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
    ) -> Result<AdvisoryCorpusSyncOutcome, IpcError> {
        let session = Arc::clone(&self.state).try_lock_owned().map_err(|_| invalid(SYNC_BUSY))?;
        self.sync_locked(directory, request, transport, session).await
    }

    pub async fn sync_if_due(
        &self,
        directory: PathBuf,
        request: SyncAdvisoryCorpusRequest,
        cadence_hours: u32,
        transport: &dyn AdvisoryTransport,
    ) -> Result<Option<AdvisoryCorpusSyncOutcome>, IpcError> {
        let session = Arc::clone(&self.state).lock_owned().await;
        let ecosystems = request.ecosystems.clone();
        let budget = request.budget_bytes;
        let root = directory.clone();
        let provenance = dispatch::run_git_operation(GitOperationKind::Read, move || {
            let mut corpus = store::advisory::AdvisoryStore::open_with_budget(&root, budget)?;
            let checked_at = now()?;
            ecosystems
                .into_iter()
                .map(|ecosystem| corpus.provenance(ecosystem, checked_at))
                .collect::<shared_errors::Result<Vec<_>>>()
        })
        .await?;
        if !super::advisory_corpus_sync_due(&provenance, now()?, cadence_hours) {
            return Ok(None);
        }
        self.sync_locked(directory, request, transport, session).await.map(Some)
    }

    async fn sync_locked(
        &self,
        directory: PathBuf,
        request: SyncAdvisoryCorpusRequest,
        transport: &dyn AdvisoryTransport,
        mut session: OwnedMutexGuard<SyncState>,
    ) -> Result<AdvisoryCorpusSyncOutcome, IpcError> {
        if request.ecosystems.is_empty() || request.ecosystems.len() > DEPENDENCY_ECOSYSTEMS.len() {
            return Err(invalid(EMPTY_SYNC).into());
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
                let previous = dispatch::run_git_operation(GitOperationKind::Read, move || {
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
                Ok::<_, IpcError>(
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
                    .await?,
                )
            }
            .await;
            let download = match download {
                Ok(download) => download,
                Err(error) => {
                    failures.push(CorpusSyncFailure {
                        ecosystem,
                        reason: CorpusSyncFailureReason::Download,
                        message: bounded_failure_message(&error.message),
                    });
                    continue;
                }
            };
            let root = directory.clone();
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
                    let mut durable = store::advisory::StateConnection::open(
                        &root.join(store::SQL_DATABASE_FILE_NAME),
                    )?;
                    corpus.update_pointer(&mut durable, now()?)?;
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
            }
            .into());
        }
        dispatch::run_git_operation(GitOperationKind::Read, move || {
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
