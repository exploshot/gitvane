use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use providers::advisory::{
    AdvisoryDownload, AdvisoryTransport, BundleRequest, OSV_BULK_ORIGIN_ALLOWLIST, download_bundle,
};
use providers::transport::conditional::ValidatorCache;
use shared_types::{
    AdvisoryCorpusStatus, AdvisoryFreshness, DEPENDENCY_ECOSYSTEMS, DependencyInsightSettings,
    Ecosystem, MAX_ADVISORY_BUNDLE_BYTES, SyncAdvisoryCorpusRequest,
};
use tokio::sync::Mutex;

use super::{GitOperationKind, IpcError, dispatch, invalid, now};

const INSTALL_WORKER: &str = "advisory installation worker failed";
const SYNC_BUSY: &str = "an advisory corpus sync is already running";
const EMPTY_SYNC: &str = "advisory sync requires a bounded ecosystem selection";
const INVALID_INSTALL: &str = "advisory sync has no valid revision or timestamp";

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
    ) -> Result<AdvisoryCorpusStatus, IpcError> {
        if request.ecosystems.is_empty() || request.ecosystems.len() > DEPENDENCY_ECOSYSTEMS.len() {
            return Err(invalid(EMPTY_SYNC).into());
        }
        DependencyInsightSettings {
            enabled_ecosystems: request.ecosystems.clone(),
            corpus_budget_bytes: request.budget_bytes,
            ..DependencyInsightSettings::default()
        }
        .validated()?;
        let mut session =
            Arc::clone(&self.state).try_lock_owned().map_err(|_| invalid(SYNC_BUSY))?;
        let budget = request.budget_bytes;
        for ecosystem in request.ecosystems {
            let root = directory.clone();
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
            let download = download_bundle(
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
            .await?;
            let root = directory.clone();
            session = tokio::task::spawn_blocking(move || {
                let mut corpus = store::advisory::AdvisoryStore::open_with_budget(&root, budget)?;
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
                        let fetched =
                            provenance.fetched_at_millis.ok_or_else(|| invalid(INVALID_INSTALL))?;
                        corpus.replace_ecosystem(
                            ecosystem,
                            revision,
                            fetched,
                            staged.packages()?,
                        )?;
                        (provenance, Some(staged.pending_validator))
                    }
                    AdvisoryDownload::NotModified { provenance, .. } => {
                        let revision = provenance
                            .bundle_revision_sha256
                            .as_deref()
                            .ok_or_else(|| invalid(INVALID_INSTALL))?;
                        let fetched =
                            provenance.fetched_at_millis.ok_or_else(|| invalid(INVALID_INSTALL))?;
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
                let revision =
                    provenance.bundle_revision_sha256.ok_or_else(|| invalid(INVALID_INSTALL))?;
                session.revisions.insert(ecosystem, revision);
                Ok::<_, shared_errors::Error>(session)
            })
            .await
            .map_err(|_| invalid(INSTALL_WORKER))??;
        }
        dispatch::run_git_operation(GitOperationKind::Read, move || {
            let result = store::advisory::AdvisoryStore::open_with_budget(&directory, budget)?
                .status(now()?);
            drop(session);
            result
        })
        .await
    }
}
