pub use gitvane_core::dependency_corpus::AdvisoryCorpusSync;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::IpcError;
use crate::error::refusal::IpcRefusal;
use crate::ipc::dispatch::{self, GitOperationKind};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::*;

use crate::review_repository::ResolvedReviewRepository;

const OPERATION: &str = "dependency insights";
const SERVICE_UNAVAILABLE: &str = "dependency insights service is not initialized";
const SERVICE_DUPLICATE: &str = "dependency insights service was initialized twice";
const BASE_REQUIRED: &str = "dependency comparison requires a base revision";
pub use gitvane_core::dependency_local::MAX_ONLINE_SCAN_ROWS;
pub const ADVISORY_CORPUS_STATUS_EVENT: &str = "advisory-corpus-status-updated";
pub const ADVISORY_CORPUS_ERROR_EVENT: &str = "advisory-corpus-sync-failed";
pub use gitvane_core::dependency_requests::MAX_REQUEST_SELECTIONS;
const SCHEDULER_GENERATION_STEP: u32 = 1;
const SCHEDULER_STATUS_LOCK: &str = "advisory scheduler status lock is poisoned";
const SCHEDULER_GENERATION_EXHAUSTED: &str = "advisory scheduler generation is exhausted";

#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledCorpusError {
    pub code: crate::error::IpcErrorCode,
    pub message: String,
    pub refusal: Option<IpcRefusal>,
}

#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledCorpusSnapshot {
    pub generation: u32,
    pub outcome: Option<AdvisoryCorpusSyncOutcome>,
    pub error: Option<ScheduledCorpusError>,
}

#[derive(Default)]
pub struct AdvisorySchedulerStatus {
    latest: Mutex<Option<ScheduledCorpusSnapshot>>,
}

impl AdvisorySchedulerStatus {
    pub fn latest(&self) -> shared_errors::Result<Option<ScheduledCorpusSnapshot>> {
        let latest = self.latest.lock().map_err(|_| invalid(SCHEDULER_STATUS_LOCK))?;
        Ok(latest.clone())
    }

    pub fn record(
        &self,
        result: &Result<AdvisoryCorpusSyncOutcome, IpcError>,
    ) -> shared_errors::Result<ScheduledCorpusSnapshot> {
        let mut latest = self.latest.lock().map_err(|_| invalid(SCHEDULER_STATUS_LOCK))?;
        let previous = latest.as_ref().map_or(0, |snapshot| snapshot.generation);
        let generation = previous
            .checked_add(SCHEDULER_GENERATION_STEP)
            .ok_or_else(|| invalid(SCHEDULER_GENERATION_EXHAUSTED))?;
        let snapshot = match result {
            Ok(outcome) => {
                ScheduledCorpusSnapshot { generation, outcome: Some(outcome.clone()), error: None }
            }
            Err(error) => ScheduledCorpusSnapshot {
                generation,
                outcome: None,
                error: Some(ScheduledCorpusError {
                    code: error.code,
                    message: error.message.clone(),
                    refusal: error.refusal.clone(),
                }),
            },
        };
        *latest = Some(snapshot.clone());
        Ok(snapshot)
    }
}

pub type CorpusEventSink = Arc<dyn Fn(&ScheduledCorpusSnapshot) + Send + Sync>;

#[derive(Clone)]
pub(crate) enum DependencyRepositoryAccess {
    Local(String),
    Review { repository: Arc<ResolvedReviewRepository>, review: WorkspaceReview },
}

struct Service {
    directory: PathBuf,
    settings: Arc<store::SqlStore>,
    sync: AdvisoryCorpusSync,
    events: CorpusEventSink,
}
static SERVICE: OnceLock<Service> = OnceLock::new();

pub fn initialize(
    directory: PathBuf,
    settings: Arc<store::SqlStore>,
    events: CorpusEventSink,
) -> shared_errors::Result<()> {
    SERVICE
        .set(Service { directory, settings, sync: AdvisoryCorpusSync::new()?, events })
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

use gitvane_core::dependency_requests::requests;
pub use gitvane_core::dependency_requests::{
    RequestGeneration, RequestGenerations, begin_online_scan, begin_request,
};

pub fn require_online(settings: &DependencyInsightSettings) -> shared_errors::Result<()> {
    gitvane_core::dependency_local::require_online(settings)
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
    repository: DependencyRepositoryAccess,
    scope: DependencyAnalysisScope,
    request: &RequestGeneration,
) -> Result<(Vec<DependencyInsight>, Vec<DependencyInsight>), IpcError> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    let settings = settings().await?;
    requests().checkpoint(request)?;
    for ecosystem in &scope.ecosystems {
        settings.ecosystem_enabled(*ecosystem)?;
    }
    let read_scope = scope.clone();
    let (base, head) = match repository {
        DependencyRepositoryAccess::Local(repo_path) => {
            dispatch::dependency_insights::read_local(repo_path, read_scope).await?
        }
        DependencyRepositoryAccess::Review { repository, .. } => {
            repository
                .run(move |path| dispatch::dependency_insights::read_at(path, &read_scope))
                .await?
        }
    };
    requests().checkpoint(request)?;
    let directory = service()?.directory.clone();
    let result = dispatch::run_git_operation(GitOperationKind::Read, move || {
        let mut corpus = store::advisory::AdvisoryStore::open_with_budget(
            &directory,
            settings.corpus_budget_bytes,
        )?;
        let mut state =
            store::advisory::StateConnection::open(&directory.join(store::SQL_DATABASE_FILE_NAME))?;
        ::dependency_insights::matcher::match_pair(&mut corpus, &mut state, &base, &head, now()?)
    })
    .await?;
    requests().checkpoint(request)?;
    Ok(result)
}

pub fn report(
    scope: DependencyAnalysisScope,
    insights: Vec<DependencyInsight>,
) -> shared_errors::Result<DependencyInsightReport> {
    gitvane_core::dependency_local::report(scope, insights)
}

pub(crate) async fn analyze_dependencies_impl(
    repository: DependencyRepositoryAccess,
    scope: DependencyAnalysisScope,
    request: RequestGeneration,
) -> Result<DependencyInsightReport, IpcError> {
    let (_, head) = analyze_pair(repository, scope.clone(), &request).await?;
    requests().checkpoint(&request)?;
    Ok(report(scope, head)?)
}

pub(crate) async fn get_dependency_insight_impl(
    repository: DependencyRepositoryAccess,
    scope: DependencyAnalysisScope,
    selector: DependencyInsightSelector,
    request: RequestGeneration,
) -> Result<DependencyInsight, IpcError> {
    selector.validated()?;
    let (_, head) = analyze_pair(repository, scope, &request).await?;
    let row = ::dependency_insights::selection::select(head, &selector)?;
    requests().checkpoint(&request)?;
    Ok(row)
}

pub(crate) async fn compare_dependencies_impl(
    repository: DependencyRepositoryAccess,
    scope: DependencyAnalysisScope,
    request: RequestGeneration,
) -> Result<DependencyComparison, IpcError> {
    if scope.base_revision.is_none() {
        return Err(invalid(BASE_REQUIRED).into());
    }
    let (base, head) = analyze_pair(repository, scope, &request).await?;
    let result = ::dependency_insights::compare::compare_dependencies(&base, &head)?;
    requests().checkpoint(&request)?;
    Ok(result)
}

pub(crate) async fn scan_dependencies_online_impl(
    repository: DependencyRepositoryAccess,
    scope: DependencyAnalysisScope,
    visible: Vec<DependencyInsightSelector>,
    request: RequestGeneration,
) -> Result<DependencyInsightReport, IpcError> {
    let configured = settings().await?;
    require_online(&configured)?;
    requests().checkpoint(&request)?;
    let (_, mut head) = analyze_pair(repository, scope.clone(), &request).await?;
    let selected = visible_online_rows(&head, &visible)?;
    let transport = providers::release::RegistryReleaseTransport::new(
        providers::release::ReqwestReleaseHttp::new()?,
    );
    let mut releases = BTreeMap::new();
    for (index, row) in head.iter_mut().enumerate() {
        if !selected.contains(&index) || row.identity.source != PackageSource::Registry {
            continue;
        }
        requests().checkpoint(&request)?;
        let configured = settings().await?;
        require_online(&configured)?;
        requests().checkpoint(&request)?;
        let key = release_cache_key(row);
        let release = match releases.get(&key) {
            Some(release) => Clone::clone(release),
            None => {
                let release = providers::release::lookup_release(
                    &configured,
                    &row.identity,
                    &row.declared.raw,
                    row.resolved.as_ref().map(|resolved| resolved.version.as_str()),
                    &transport,
                )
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
    Ok(report(scope, head)?)
}

pub fn visible_online_rows(
    insights: &[DependencyInsight],
    visible: &[DependencyInsightSelector],
) -> shared_errors::Result<Vec<usize>> {
    gitvane_core::dependency_local::visible_online_rows(insights, visible)
}

pub async fn get_advisory_corpus_status_impl() -> Result<AdvisoryCorpusStatus, IpcError> {
    let configured = settings().await?;
    let directory = service()?.directory.clone();
    let ecosystems = configured.enabled_ecosystems;
    let budget = configured.corpus_budget_bytes;
    dispatch::run_git_operation(GitOperationKind::Read, move || {
        store::advisory::AdvisoryStore::open_with_budget(&directory, budget)?
            .status_for_ecosystems(now()?, &ecosystems)
    })
    .await
}

pub async fn sync_advisory_corpus_impl(
    request: SyncAdvisoryCorpusRequest,
) -> Result<AdvisoryCorpusSyncOutcome, IpcError> {
    sync_advisory_corpus_request(request).await
}

async fn sync_advisory_corpus_request(
    request: SyncAdvisoryCorpusRequest,
) -> Result<AdvisoryCorpusSyncOutcome, IpcError> {
    let configured = settings().await?;
    for ecosystem in &request.ecosystems {
        configured.ecosystem_enabled(*ecosystem)?;
    }
    let service = service()?;
    let transport = providers::advisory::ReqwestAdvisoryTransport::new()?;
    let request = with_configured_corpus_budget(request, &configured);
    service.sync.sync(service.directory.clone(), request, &transport).await.map_err(IpcError::from)
}

pub fn advisory_corpus_sync_due(
    provenance: &[AdvisoryProvenance],
    now_millis: i64,
    cadence_hours: u32,
) -> bool {
    gitvane_core::dependency_corpus::advisory_corpus_sync_due(provenance, now_millis, cadence_hours)
}

async fn sync_advisory_corpus_if_due() -> Result<Option<AdvisoryCorpusSyncOutcome>, IpcError> {
    let configured = settings().await?;
    let service = service()?;
    let transport = providers::advisory::ReqwestAdvisoryTransport::new()?;
    service
        .sync
        .sync_if_due(
            service.directory.clone(),
            SyncAdvisoryCorpusRequest {
                ecosystems: configured.enabled_ecosystems,
                budget_bytes: configured.corpus_budget_bytes,
                force: false,
            },
            configured.sync_cadence_hours,
            &transport,
        )
        .await
        .map_err(IpcError::from)
}

pub fn advisory_corpus_sync_log_lines(outcome: &AdvisoryCorpusSyncOutcome) -> Vec<String> {
    let ecosystems = outcome
        .imported
        .iter()
        .map(|ecosystem| format!("{}=fresh", ecosystem.name()))
        .collect::<Vec<_>>()
        .join(" ");
    let mut lines = vec![format!("advisory corpus synced: {ecosystems}")];
    lines.extend(outcome.failures.iter().map(|failure| {
        format!("advisory corpus sync failed: {}: {}", failure.ecosystem.name(), failure.message)
    }));
    lines
}

pub fn emit_scheduled_sync_result(
    result: Result<Option<AdvisoryCorpusSyncOutcome>, IpcError>,
    status: &AdvisorySchedulerStatus,
    events: &CorpusEventSink,
    settings: &store::SqlStore,
) {
    let result = match result {
        Ok(Some(status)) => Ok(status),
        Ok(None) => return,
        Err(error) => Err(error),
    };
    match &result {
        Ok(synced) => {
            for line in advisory_corpus_sync_log_lines(synced) {
                eprintln!("{line}");
            }
        }
        Err(error) => eprintln!("advisory corpus sync failed: {}", error.message),
    }
    match status.record(&result) {
        Ok(snapshot) => {
            if let Err(error) = (|| {
                let value =
                    serde_json::to_value(&snapshot).map_err(|error| invalid(&error.to_string()))?;
                store::put_scheduled_advisory_corpus_snapshot(settings, &value)
            })() {
                eprintln!("advisory corpus status recording failed: {error}");
            }
            events(&snapshot);
        }
        Err(error) => eprintln!("advisory corpus status recording failed: {error}"),
    }
}

pub async fn run_advisory_corpus_scheduler(
    stop: tokio::sync::watch::Receiver<bool>,
    status: Arc<AdvisorySchedulerStatus>,
) {
    run_advisory_corpus_scheduler_with(stop, status, sync_advisory_corpus_if_due).await;
}

pub async fn run_advisory_corpus_scheduler_with<F, Fut>(
    stop: tokio::sync::watch::Receiver<bool>,
    status: Arc<AdvisorySchedulerStatus>,
    sync: F,
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<AdvisoryCorpusSyncOutcome>, IpcError>>,
{
    gitvane_core::dependency_corpus::run_scheduler_with(stop, sync, move |result| {
        match service() {
            Ok(service) => {
                emit_scheduled_sync_result(result, &status, &service.events, &service.settings)
            }
            Err(delivery_error) => {
                eprintln!("advisory corpus event delivery failed: {delivery_error}")
            }
        }
    })
    .await;
}

pub fn with_configured_corpus_budget(
    mut request: SyncAdvisoryCorpusRequest,
    configured: &DependencyInsightSettings,
) -> SyncAdvisoryCorpusRequest {
    request.budget_bytes = configured.corpus_budget_bytes;
    request
}

pub fn release_cache_key(row: &DependencyInsight) -> (Ecosystem, String, String, Option<String>) {
    gitvane_core::dependency_local::release_cache_key(row)
}
