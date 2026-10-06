#[path = "dependency_corpus.rs"]
mod corpus;
pub use corpus::AdvisoryCorpusSync;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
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
const REQUEST_LOCK: &str = "dependency request registry lock is poisoned";
const REQUEST_SCAN_LOCK: &str = "dependency scan registry lock is poisoned";
const REQUEST_BUDGET: &str = "dependency selection registry exceeds its bound";
const BASE_REQUIRED: &str = "dependency comparison requires a base revision";
const INVALID_VISIBLE_SELECTION: &str =
    "online scan requires distinct dependencies visible in the diff";
pub const MAX_ONLINE_SCAN_ROWS: usize = 1024;
const SECONDS_PER_HOUR: u64 = 3_600;
const ADVISORY_SYNC_CHECK_INTERVAL: Duration =
    Duration::from_secs(SECONDS_PER_HOUR * shared_types::MIN_ADVISORY_SYNC_CADENCE_HOURS as u64);
pub const ADVISORY_CORPUS_STATUS_EVENT: &str = "advisory-corpus-status-updated";
pub const ADVISORY_CORPUS_ERROR_EVENT: &str = "advisory-corpus-sync-failed";
pub const MAX_REQUEST_SELECTIONS: usize = 4096;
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
static REQUESTS: OnceLock<RequestGenerations> = OnceLock::new();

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

#[derive(Default)]
pub struct RequestGenerations {
    requests: Mutex<BTreeMap<String, SelectionGeneration>>,
    active_scans: Mutex<BTreeMap<String, Weak<()>>>,
}

struct SelectionGeneration {
    generation: u32,
    active: Weak<()>,
}

#[derive(Debug)]
pub struct RequestGeneration {
    selection_id: String,
    generation: u32,
    active: Arc<()>,
    _online_scan: Option<Arc<()>>,
}

impl RequestGenerations {
    pub fn begin(
        &self,
        scope: &DependencyAnalysisScope,
    ) -> shared_errors::Result<RequestGeneration> {
        scope.validate_selection()?;
        let mut requests = self.requests.lock().map_err(|_| invalid(REQUEST_LOCK))?;
        if let Some(current) = requests.get(&scope.selection_id) {
            if scope.generation < current.generation {
                return Err(superseded(&scope.selection_id));
            }
        } else if requests.len() >= MAX_REQUEST_SELECTIONS {
            requests.retain(|_, selection| selection.active.strong_count() > 0);
            if requests.len() >= MAX_REQUEST_SELECTIONS {
                return Err(invalid(REQUEST_BUDGET));
            }
        }
        let active =
            match requests.get(&scope.selection_id).and_then(|entry| entry.active.upgrade()) {
                Some(active) => active,
                None => Arc::new(()),
            };
        requests.insert(
            scope.selection_id.clone(),
            SelectionGeneration { generation: scope.generation, active: Arc::downgrade(&active) },
        );
        Ok(RequestGeneration {
            selection_id: scope.selection_id.clone(),
            generation: scope.generation,
            active,
            _online_scan: None,
        })
    }

    pub fn begin_online_scan(
        &self,
        scope: &DependencyAnalysisScope,
    ) -> shared_errors::Result<RequestGeneration> {
        scope.validate_selection()?;
        let key = scope.selection_id.clone();
        let mut active_scans = self.active_scans.lock().map_err(|_| invalid(REQUEST_SCAN_LOCK))?;
        active_scans.retain(|_, active| active.strong_count() > 0);
        if active_scans.get(&key).is_some_and(|active| active.strong_count() > 0) {
            return Err(superseded(&key));
        }
        let scan = Arc::new(());
        active_scans.insert(key.clone(), Arc::downgrade(&scan));
        let mut request = match self.begin(scope) {
            Ok(request) => request,
            Err(error) => {
                active_scans.remove(&key);
                return Err(error);
            }
        };
        request._online_scan = Some(scan);
        Ok(request)
    }

    pub fn checkpoint(&self, request: &RequestGeneration) -> shared_errors::Result<()> {
        let requests = self.requests.lock().map_err(|_| invalid(REQUEST_LOCK))?;
        if requests.get(&request.selection_id).is_some_and(|entry| {
            entry.generation == request.generation
                && entry.active.ptr_eq(&Arc::downgrade(&request.active))
        }) {
            Ok(())
        } else {
            Err(superseded(&request.selection_id))
        }
    }
}

fn superseded(selection_id: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::RequestSuperseded { request: selection_id.to_owned() },
    }
}

pub fn begin_request(scope: &DependencyAnalysisScope) -> shared_errors::Result<RequestGeneration> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    requests().begin(scope)
}

pub fn begin_online_scan(
    scope: &DependencyAnalysisScope,
) -> shared_errors::Result<RequestGeneration> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    requests().begin_online_scan(scope)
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
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    let provenance = ::dependency_insights::matcher::bundle_provenance(&insights)?;
    Ok(DependencyInsightReport {
        schema_version: DEPENDENCY_INSIGHTS_SCHEMA_VERSION,
        scope,
        insights,
        provenance,
        truncated: false,
    })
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
    if visible.len() > MAX_ONLINE_SCAN_ROWS {
        return Err(invalid(INVALID_VISIBLE_SELECTION));
    }
    let mut selected = Vec::with_capacity(visible.len());
    for selector in visible {
        selector.validated()?;
        let mut matches = insights.iter().enumerate().filter(|(_, row)| selector.matches(row));
        let Some((index, _)) = matches.next() else {
            return Err(invalid(INVALID_VISIBLE_SELECTION));
        };
        if matches.next().is_some() || selected.contains(&index) {
            return Err(invalid(INVALID_VISIBLE_SELECTION));
        }
        selected.push(index);
    }
    Ok(selected)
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
    service.sync.sync(service.directory.clone(), request, &transport).await
}

pub fn advisory_corpus_sync_due(
    provenance: &[AdvisoryProvenance],
    now_millis: i64,
    cadence_hours: u32,
) -> bool {
    provenance.iter().any(|bundle| {
        bundle.freshness != AdvisoryFreshness::Fresh
            || bundle.freshness_at(now_millis, cadence_hours) != AdvisoryFreshness::Fresh
    })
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
        Ok(snapshot) => events(&snapshot),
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
    mut stop: tokio::sync::watch::Receiver<bool>,
    status: Arc<AdvisorySchedulerStatus>,
    mut sync: F,
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<AdvisoryCorpusSyncOutcome>, IpcError>>,
{
    loop {
        if *stop.borrow() {
            return;
        }
        let result = tokio::select! {
            result = sync() => result,
            changed = stop.changed() => {
                if let Err(error) = changed {
                    eprintln!("advisory scheduler cancellation failed: {error}");
                }
                return;
            }
        };
        if *stop.borrow() {
            return;
        }
        match service() {
            Ok(service) => emit_scheduled_sync_result(result, &status, &service.events),
            Err(delivery_error) => {
                eprintln!("advisory corpus event delivery failed: {delivery_error}")
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(ADVISORY_SYNC_CHECK_INTERVAL) => {}
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    return;
                }
            }
        }
    }
}

pub fn with_configured_corpus_budget(
    mut request: SyncAdvisoryCorpusRequest,
    configured: &DependencyInsightSettings,
) -> SyncAdvisoryCorpusRequest {
    request.budget_bytes = configured.corpus_budget_bytes;
    request
}

pub fn release_cache_key(row: &DependencyInsight) -> (Ecosystem, String, String, Option<String>) {
    (
        row.identity.ecosystem,
        row.identity.name.clone(),
        row.declared.raw.clone(),
        row.resolved.as_ref().map(|resolved| resolved.version.clone()),
    )
}
