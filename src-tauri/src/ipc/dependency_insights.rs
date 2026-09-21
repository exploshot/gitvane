#[path = "dependency_corpus.rs"]
mod corpus;
pub use corpus::AdvisoryCorpusSync;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::*;

const OPERATION: &str = "dependency insights";
const SERVICE_UNAVAILABLE: &str = "dependency insights service is not initialized";
const SERVICE_DUPLICATE: &str = "dependency insights service was initialized twice";
const REQUEST_LOCK: &str = "dependency request registry lock is poisoned";
const REQUEST_BUDGET: &str = "dependency request concurrency exceeds its bound";
const LOOKUP_AMBIGUOUS: &str =
    "dependency lookup requires exactly one matching identity and version";
const BASE_REQUIRED: &str = "dependency comparison requires a base revision";
const MAX_ACTIVE_REQUESTS: usize = 128;
pub const ANALYSIS_LANE: &str = "analysis";
pub const INSIGHT_LANE: &str = "insight";
pub const COMPARISON_LANE: &str = "comparison";
pub const ONLINE_LANE: &str = "online";

struct Service {
    directory: PathBuf,
    settings: Arc<store::SqlStore>,
    sync: AdvisoryCorpusSync,
}
static SERVICE: OnceLock<Service> = OnceLock::new();
static REQUESTS: OnceLock<RequestGenerations> = OnceLock::new();

pub fn initialize(directory: PathBuf, settings: Arc<store::SqlStore>) -> shared_errors::Result<()> {
    SERVICE
        .set(Service { directory, settings, sync: AdvisoryCorpusSync::new()? })
        .map_err(|_| invalid(SERVICE_DUPLICATE))
}

fn service() -> shared_errors::Result<&'static Service> {
    SERVICE.get().ok_or_else(|| invalid(SERVICE_UNAVAILABLE))
}

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: OPERATION.to_owned(),
            detail: detail.to_owned(),
        },
    }
}

#[derive(Default)]
pub struct RequestGenerations {
    requests: Mutex<BTreeMap<String, Weak<()>>>,
}

pub struct RequestGeneration {
    key: String,
    identity: Arc<()>,
}

impl RequestGenerations {
    pub fn begin(&self, key: String) -> shared_errors::Result<RequestGeneration> {
        if key.len() > MAX_DEPENDENCY_PATH_BYTES {
            return Err(invalid(REQUEST_BUDGET));
        }
        let mut requests = self.requests.lock().map_err(|_| invalid(REQUEST_LOCK))?;
        requests.retain(|_, value| value.strong_count() > 0);
        if !requests.contains_key(&key) && requests.len() >= MAX_ACTIVE_REQUESTS {
            return Err(invalid(REQUEST_BUDGET));
        }
        let identity = Arc::new(());
        requests.insert(key.clone(), Arc::downgrade(&identity));
        Ok(RequestGeneration { key, identity })
    }

    pub fn checkpoint(&self, request: &RequestGeneration) -> shared_errors::Result<()> {
        let requests = self.requests.lock().map_err(|_| invalid(REQUEST_LOCK))?;
        if requests
            .get(&request.key)
            .is_some_and(|current| current.ptr_eq(&Arc::downgrade(&request.identity)))
        {
            Ok(())
        } else {
            Err(Error::DependencyInsights {
                reason: DependencyInsightsRejection::RequestSuperseded {
                    request: request.key.clone(),
                },
            })
        }
    }
}

pub fn begin_request(repo_path: &str, lane: &str) -> shared_errors::Result<RequestGeneration> {
    if repo_path.len() > MAX_DEPENDENCY_PATH_BYTES {
        return Err(invalid(REQUEST_BUDGET));
    }
    requests().begin(format!("{lane}:{repo_path}"))
}

fn requests() -> &'static RequestGenerations {
    REQUESTS.get_or_init(RequestGenerations::default)
}

pub fn require_online(settings: &DependencyInsightSettings) -> shared_errors::Result<()> {
    settings.validated()?;
    if !settings.online_scan_enabled || settings.offline_only {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::OnlineScanDisabled,
        });
    }
    Ok(())
}

async fn settings() -> Result<DependencyInsightSettings, IpcError> {
    let store = Arc::clone(&service()?.settings);
    dispatch::run_git_operation(GitOperationKind::Read, move || {
        let settings = match store::get_app_settings(&store)? {
            Some(settings) => settings.dependency_insights,
            None => DependencyInsightSettings::default(),
        };
        settings.validated()?;
        Ok(settings)
    })
    .await
}

fn now() -> shared_errors::Result<i64> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| invalid(&error.to_string()))?;
    i64::try_from(duration.as_millis()).map_err(|error| invalid(&error.to_string()))
}

async fn analyze_pair(
    repo_path: String,
    scope: DependencyAnalysisScope,
    request: &RequestGeneration,
) -> Result<(Vec<DependencyInsight>, Vec<DependencyInsight>), IpcError> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    let settings = settings().await?;
    requests().checkpoint(request)?;
    for ecosystem in &scope.ecosystems {
        settings.ecosystem_enabled(*ecosystem)?;
    }
    let (base, head) = dispatch::dependency_insights::read(repo_path.clone(), scope).await?;
    requests().checkpoint(request)?;
    let directory = service()?.directory.clone();
    let result =
        dispatch::run_repository_identity_operation(repo_path, GitOperationKind::Read, move |_| {
            let mut corpus = store::advisory::AdvisoryStore::open_with_budget(
                &directory,
                settings.corpus_budget_bytes,
            )?;
            let mut state = store::open_migrated(&directory.join(store::SQL_DATABASE_FILE_NAME))?;
            ::dependency_insights::matcher::match_pair(
                &mut corpus,
                &mut state,
                &base,
                &head,
                now()?,
            )
        })
        .await?;
    requests().checkpoint(request)?;
    Ok(result)
}

fn report(
    scope: DependencyAnalysisScope,
    insights: Vec<DependencyInsight>,
) -> DependencyInsightReport {
    let provenance = match insights.first() {
        Some(first) if insights.iter().all(|row| row.provenance == first.provenance) => {
            first.provenance.clone()
        }
        Some(_) => AdvisoryProvenance {
            freshness: AdvisoryFreshness::Invalid,
            ..AdvisoryProvenance::default()
        },
        None => AdvisoryProvenance::default(),
    };
    DependencyInsightReport {
        schema_version: DEPENDENCY_INSIGHTS_SCHEMA_VERSION,
        scope,
        insights,
        provenance,
        truncated: false,
    }
}

pub async fn analyze_dependencies_impl(
    repo_path: String,
    scope: DependencyAnalysisScope,
    request: RequestGeneration,
) -> Result<DependencyInsightReport, IpcError> {
    let (_, head) = analyze_pair(repo_path, scope.clone(), &request).await?;
    requests().checkpoint(&request)?;
    Ok(report(scope, head))
}

pub async fn get_dependency_insight_impl(
    repo_path: String,
    scope: DependencyAnalysisScope,
    ecosystem: Ecosystem,
    name: String,
    request: RequestGeneration,
) -> Result<DependencyInsight, IpcError> {
    if name.len() > MAX_DEPENDENCY_NAME_BYTES {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::DependencyNameTooLong {
                length: name.len(),
                limit: MAX_DEPENDENCY_NAME_BYTES,
            },
        }
        .into());
    }
    let (_, head) = analyze_pair(repo_path, scope, &request).await?;
    let mut matches = head
        .into_iter()
        .filter(|row| row.identity.ecosystem == ecosystem && row.identity.name == name);
    let row = matches.next().ok_or_else(|| invalid(LOOKUP_AMBIGUOUS))?;
    if matches.next().is_some() {
        return Err(invalid(LOOKUP_AMBIGUOUS).into());
    }
    requests().checkpoint(&request)?;
    Ok(row)
}

pub async fn compare_dependencies_impl(
    repo_path: String,
    scope: DependencyAnalysisScope,
    request: RequestGeneration,
) -> Result<DependencyComparison, IpcError> {
    if scope.base_revision.is_none() {
        return Err(invalid(BASE_REQUIRED).into());
    }
    let (base, head) = analyze_pair(repo_path, scope, &request).await?;
    let result = ::dependency_insights::compare::compare_dependencies(&base, &head)?;
    requests().checkpoint(&request)?;
    Ok(result)
}

pub async fn scan_dependencies_online_impl(
    repo_path: String,
    scope: DependencyAnalysisScope,
    request: RequestGeneration,
) -> Result<DependencyInsightReport, IpcError> {
    let configured = settings().await?;
    require_online(&configured)?;
    requests().checkpoint(&request)?;
    let (_, mut head) = analyze_pair(repo_path, scope.clone(), &request).await?;
    let transport = providers::release::RegistryReleaseTransport::new(
        providers::release::ReqwestReleaseHttp::new()?,
    );
    let mut releases = BTreeMap::new();
    for row in &mut head {
        if row.identity.source != PackageSource::Registry {
            continue;
        }
        requests().checkpoint(&request)?;
        let configured = settings().await?;
        require_online(&configured)?;
        requests().checkpoint(&request)?;
        let key = (row.identity.ecosystem, row.identity.name.clone());
        let release = match releases.get(&key) {
            Some(release) => Clone::clone(release),
            None => {
                let release =
                    providers::release::lookup_release(&configured, &row.identity, &transport)
                        .await?;
                requests().checkpoint(&request)?;
                releases.insert(key, release.clone());
                release
            }
        };
        row.releases = release;
    }
    require_online(&settings().await?)?;
    requests().checkpoint(&request)?;
    Ok(report(scope, head))
}

pub async fn get_advisory_corpus_status_impl() -> Result<AdvisoryCorpusStatus, IpcError> {
    let configured = settings().await?;
    let directory = service()?.directory.clone();
    dispatch::run_git_operation(GitOperationKind::Read, move || {
        store::advisory::AdvisoryStore::open_with_budget(
            &directory,
            configured.corpus_budget_bytes,
        )?
        .status(now()?)
    })
    .await
}

pub async fn sync_advisory_corpus_impl(
    request: SyncAdvisoryCorpusRequest,
) -> Result<AdvisoryCorpusStatus, IpcError> {
    let configured = settings().await?;
    for ecosystem in &request.ecosystems {
        configured.ecosystem_enabled(*ecosystem)?;
    }
    let service = service()?;
    let transport = providers::advisory::ReqwestAdvisoryTransport::new()?;
    service.sync.sync(service.directory.clone(), request, &transport).await
}
