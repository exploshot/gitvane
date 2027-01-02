use shared_errors::JobCancellationCause;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use text_sources::copy;

use agents::{LeaseService, SystemLeaseClock};
use engine_git::{CredentialSource, GitEnvironmentPolicy};
use engine_lore_wire::LoreServer;
use futures_util::StreamExt;
use shared_errors::{Error, RemoteConnectError, Result};
use shared_types::endpoint::is_remote_endpoint;
use shared_types::provider::ProviderAccount;
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::{
    JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId, JobProgress,
    RepositoryCommandOptions, RepositorySettings, RepositoryStatus,
};
use tokio::sync::watch;

use crate::blocking::run_blocking;
use crate::code_index::CodeIndexService;
use crate::credential_settlement::{CredentialSettlement, settle_credentials_off_runtime};
use crate::dashboard::{DashboardFailure, DashboardFuture, DashboardPolicy, DashboardService};
use crate::dashboard_reopen::{ConnectFuture, RemoteReopen, RemoteReopener};
use crate::dashboard_source::{RemoteSessionsProvider, RuntimeDashboardSource, StatusMemo};
use crate::explain_answers::{ExplainAnswers, ForgottenAnswers};
use crate::grant_restoration::{EntryRestoration, GrantRestoration};
use crate::graph_cache::GraphCacheService;
use crate::history_index::HistoryIndexService;
use crate::jobs::{
    GitScheduler, JobContext, JobLane, MutationInterruption, cancelled_progress_at,
    mutation_submission_job, named_job_for_scope,
};
use crate::lease_gate::LeaseMutationAdmission;
use crate::lfs_files::ask_for_left_files;
use crate::lore::LoreRepository;
use crate::lore_missing::LoreServers;
use crate::lore_sync::{self, LoreTransport};
use crate::lore_write::{self, LoreMutation};
use crate::mutations::{
    AdmittedMutationRequest, GuardedMutationSettings, MutationAdmission, MutationChecks,
    MutationOperation, MutationResult, execute_checked_guarded_mutation, execute_guarded_mutation,
};
use crate::operational_repository::{
    GrantRollbackOutcome, RepositoryGrantList, TrackedOpen, list_repository_grants,
    open_repository_tracked, restore_repository_grant_with_store, revoke_repository_grant,
    roll_back_open,
};
use crate::preview::forget_preview_places;
use crate::preview_setup::{PreviewValueStore, UnavailableValueStore};
use crate::reads::{
    LaneReadRequest, ReadOperation, ReadResult, ReadServices, execute_read, execute_read_in_lane,
};
use crate::recent_repositories::{self, LiveLocations, RemoteSessions};
use crate::release_local::ReleaseJobs;
use crate::repository_command_options;
use crate::repository_scope::RestoredGrant;
use crate::repository_scope::{
    RepositoryAdmission, RepositoryScope, admit_and_validate_scheduled_repository,
};
use crate::repository_settings;
use crate::repository_watch_hub::RepositoryWatchHub;
use crate::stack_mutation::execute_guarded_stack_mutation;
use crate::status_coalescer::StatusCoalescer;
use crate::team_document_sync::PeerDocumentReplica;
use crate::transport::{
    TransportAuthority, TransportOperation, TransportRequest, TransportResult,
    execute_admitted_guarded_transport, execute_guarded_transport,
};
use crate::unix_millis;

pub const GRANT_RESTORE_TIMEOUT: Duration = Duration::from_secs(30);
const NAMED_STATUS_OPERATION: &str = "read_named_status";
const MUTATION_LEASE_CAPACITY: usize = 16;
const SESSION_OPERATION: &str = "dashboard_session";
const GRANT_ROLLBACK_FAILED: &str = "repository grant rollback failed";

pub type GrantRestorer = Arc<
    dyn Fn(&store::SqlStore, &RepositoryScope, &str, &Path) -> Result<RestoredGrant> + Send + Sync,
>;

type SessionAdmission = (Arc<RepositoryScope>, Arc<dyn MutationAdmission>);

fn owned_admission() -> Result<SessionAdmission> {
    let scope = Arc::new(RepositoryScope::default());
    let leases = LeaseService::new(MUTATION_LEASE_CAPACITY, Arc::new(SystemLeaseClock))
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let gate: Arc<dyn MutationAdmission> =
        Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), Arc::new(leases)));
    Ok((scope, gate))
}

fn without_sessions() -> RemoteSessionsProvider {
    Arc::new(|| Ok((RemoteSessions::process_without_sessions(), LiveLocations::new())))
}

pub struct UnsupportedRemoteReopener;

impl RemoteReopener for UnsupportedRemoteReopener {
    fn connect(&self, _path: String) -> ConnectFuture<'_> {
        Box::pin(async { Err(RemoteConnectError::UnsupportedHost) })
    }

    fn open(&self, _endpoint: String) -> DashboardFuture<'_, ()> {
        Box::pin(async {
            Err(Error::Validation { reason: RemoteConnectError::UnsupportedHost.to_string() })
        })
    }
}

const STOPPED_BY_USER: &str = "stopped by the user";

fn stopped_by_user(command: &str) -> Error {
    Error::JobCancelled {
        query_key: command.to_owned(),
        sequence: 0,
        reason: STOPPED_BY_USER.to_owned(),
        cause: JobCancellationCause::RequestedByUser,
    }
}

pub struct ProviderAccounts {
    pub accounts: Vec<ProviderAccount>,
    pub unavailable: Vec<store::ProviderProfileFailure>,
}

pub struct RemovedRecent {
    pub entry: RecentRepositoryEntry,
    pub answers_kept: Option<Error>,
    pub places_kept: Option<Error>,
}

pub struct DashboardSession {
    store: Arc<store::SqlStore>,
    scope: Arc<RepositoryScope>,
    scheduler: Arc<GitScheduler>,
    services: ReadServices,
    explain_answers: Option<ExplainAnswers>,
    preview_values: Arc<dyn PreviewValueStore>,
    gate: Arc<dyn MutationAdmission>,
    profile: RecentRepositoryProfile,
    service: DashboardService,
    reopen: Arc<RemoteReopen>,
    recents: tokio::sync::Mutex<()>,
    restorer: GrantRestorer,
    restoration: watch::Sender<GrantRestoration>,
    restore_timeout: Duration,
    statuses: Arc<StatusCoalescer>,
    watches: RepositoryWatchHub,
}

fn remote_endpoint(path: &Path) -> Option<String> {
    path.to_str().filter(|text| is_remote_endpoint(text)).map(str::to_owned)
}

fn utf8_path(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::Validation { reason: copy::NON_UTF8_REPOSITORY_PATH.to_owned() })
}

async fn open_tracked(
    store: &Arc<store::SqlStore>,
    scope: &Arc<RepositoryScope>,
    path: PathBuf,
) -> Result<(TrackedOpen, RecentRepositoryEntry)> {
    let (store, scope) = (Arc::clone(store), Arc::clone(scope));
    let opened = run_blocking(SESSION_OPERATION, move || {
        open_repository_tracked(store.as_ref(), scope.as_ref(), path.as_path())
    })
    .await?;
    let entry = RecentRepositoryEntry {
        path: utf8_path(&opened.canonical)?.to_owned(),
        opened_at: 0,
        availability: None,
        remote: None,
    };
    Ok((opened, entry))
}

async fn roll_back_grant(
    store: &Arc<store::SqlStore>,
    scope: &Arc<RepositoryScope>,
    opened: TrackedOpen,
    error: Error,
) -> Error {
    let (store, scope) = (Arc::clone(store), Arc::clone(scope));
    let TrackedOpen { canonical, rollback } = opened;
    let outcome = run_blocking(SESSION_OPERATION, move || {
        roll_back_open(store.as_ref(), scope.as_ref(), rollback)
    })
    .await;
    match outcome {
        Ok(GrantRollbackOutcome::Restored | GrantRollbackOutcome::Superseded) => error,
        Err(rollback) => Error::Repo {
            operation: SESSION_OPERATION,
            path: Some(canonical),
            detail: format!("{error}; {GRANT_ROLLBACK_FAILED}: {rollback}"),
        },
    }
}

pub async fn relocate_recent(
    store: &Arc<store::SqlStore>,
    scope: &Arc<RepositoryScope>,
    profile: RecentRepositoryProfile,
    path: &str,
    to: PathBuf,
) -> Result<PathBuf> {
    let (opened, entry) = open_tracked(store, scope, to).await?;
    match store.relocate_recent_repository(profile, path.to_owned(), entry).await {
        Ok(()) => Ok(opened.canonical),
        Err(error) => Err(roll_back_grant(store, scope, opened, error).await),
    }
}

fn restored_state(outcome: Result<RestoredGrant>) -> EntryRestoration {
    match outcome {
        Ok(_) | Err(Error::RepositoryNotInSession { .. }) => EntryRestoration::Settled,
        Err(error) => EntryRestoration::Failed(DashboardFailure::from(&error)),
    }
}

async fn settle_entry(
    restoration: &watch::Sender<GrantRestoration>,
    service: &DashboardService,
    path: String,
    state: EntryRestoration,
) {
    restoration.send_modify(|restoration| restoration.settle(path, state));
    service.refresh().await;
}

impl DashboardSession {
    pub fn open(
        store: Arc<store::SqlStore>,
        profile: RecentRepositoryProfile,
        reopener: Arc<dyn RemoteReopener>,
    ) -> Result<Self> {
        Self::open_with_sessions(store, profile, reopener, without_sessions())
    }

    pub fn open_admitted(
        store: Arc<store::SqlStore>,
        scope: Arc<RepositoryScope>,
        gate: Arc<dyn MutationAdmission>,
    ) -> Result<Self> {
        Self::build(
            store,
            RecentRepositoryProfile::Release,
            Arc::new(UnsupportedRemoteReopener),
            without_sessions(),
            (Arc::new(restore_repository_grant_with_store), GRANT_RESTORE_TIMEOUT),
            (Arc::new(store::open_in_memory()?), None),
            Some((scope, gate)),
        )
    }

    pub fn open_with_sessions(
        store: Arc<store::SqlStore>,
        profile: RecentRepositoryProfile,
        reopener: Arc<dyn RemoteReopener>,
        sessions: RemoteSessionsProvider,
    ) -> Result<Self> {
        Self::open_with_cache(
            store,
            profile,
            reopener,
            sessions,
            Arc::new(store::open_in_memory()?),
            None,
        )
    }

    pub fn open_with_cache(
        store: Arc<store::SqlStore>,
        profile: RecentRepositoryProfile,
        reopener: Arc<dyn RemoteReopener>,
        sessions: RemoteSessionsProvider,
        cache: Arc<store::StoreHandle>,
        cache_engine: Option<Arc<store::engine::Engine>>,
    ) -> Result<Self> {
        Self::build(
            store,
            profile,
            reopener,
            sessions,
            (Arc::new(restore_repository_grant_with_store), GRANT_RESTORE_TIMEOUT),
            (cache, cache_engine),
            None,
        )
    }

    fn build(
        store: Arc<store::SqlStore>,
        profile: RecentRepositoryProfile,
        reopener: Arc<dyn RemoteReopener>,
        sessions: RemoteSessionsProvider,
        restore: (GrantRestorer, Duration),
        cache: (Arc<store::StoreHandle>, Option<Arc<store::engine::Engine>>),
        admission: Option<SessionAdmission>,
    ) -> Result<Self> {
        let (restorer, restore_timeout) = restore;
        let (cache, cache_engine) = cache;
        let (restoration, watcher) = watch::channel(GrantRestoration::awaiting_listing());
        let (scope, gate) = match admission {
            Some(admission) => admission,
            None => owned_admission()?,
        };
        let scheduler = Arc::new(GitScheduler::new(Default::default())?);
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        let graph_cache = GraphCacheService::new(Arc::clone(&cache))?;
        let graph_cache = match cache_engine {
            Some(engine) => graph_cache.with_cache_engine(engine),
            None => graph_cache,
        };
        let services = ReadServices {
            remote_credentials: None,
            graph_cache: Some(Arc::new(graph_cache)),
            graph_pages: Some(Arc::new(Mutex::new(engine_git::GraphPageStore::new(
                engine_git::GraphPageLimits::default(),
            )?))),
            history_index: Some(Arc::new(HistoryIndexService::new(
                cache,
                Arc::clone(&scope),
                scheduler.as_ref().clone(),
                runtime.clone(),
                Arc::new(|_| Ok(())),
            ))),
            review_store: Some(crate::reads::ReviewStoreSource::ready(Arc::clone(&store))),
            code_index: None,
            history_hits: None,
            lore_servers: None,
        };
        let watches = RepositoryWatchHub::new(runtime);
        let statuses = Arc::new(StatusCoalescer::default());
        let source = RuntimeDashboardSource {
            store: Arc::clone(&store),
            scope: Arc::clone(&scope),
            scheduler: Arc::clone(&scheduler),
            services: services.clone(),
            environment: GitEnvironmentPolicy::ScrubInherited,
            profile,
            grantee: store::DurableGrantee::Gui,
            sessions,
            restoration: watcher,
            statuses: StatusMemo::default(),
            flights: Arc::clone(&statuses),
        };
        let service = DashboardService::new(Arc::new(source), DashboardPolicy::STANDARD);
        let reopen = Arc::new(RemoteReopen::new(reopener, DashboardPolicy::STANDARD.retry));
        Ok(Self {
            store,
            scope,
            scheduler,
            services,
            explain_answers: None,
            preview_values: Arc::new(UnavailableValueStore),
            gate,
            profile,
            service,
            reopen,
            recents: tokio::sync::Mutex::new(()),
            restorer,
            restoration,
            restore_timeout,
            statuses,
            watches,
        })
    }

    pub fn with_code_index(mut self, code_index: Arc<CodeIndexService>) -> Self {
        self.services.code_index = Some(code_index);
        self
    }

    pub fn with_lore_servers(mut self, servers: LoreServers) -> Self {
        self.services.lore_servers = Some(servers);
        self
    }

    pub fn with_explain_answers(mut self, answers: ExplainAnswers) -> Self {
        self.explain_answers = Some(answers);
        self
    }

    pub fn with_preview_values(mut self, values: Arc<dyn PreviewValueStore>) -> Self {
        self.preview_values = values;
        self
    }

    pub fn release_jobs(
        &self,
        vault: Arc<dyn team_docs::KeyVault + Send + Sync>,
    ) -> Result<ReleaseJobs> {
        Ok(ReleaseJobs {
            scope: Arc::clone(&self.scope),
            scheduler: Arc::clone(&self.scheduler),
            gate: Arc::clone(&self.gate),
            vault,
            data_dir: crate::app_data::app_data_dir()?,
        })
    }

    pub fn read_services(&self) -> ReadServices {
        self.services.clone()
    }

    pub async fn mutate(
        &self,
        path: PathBuf,
        operation: MutationOperation,
    ) -> Result<MutationResult> {
        self.mutate_scheduled(path, operation, None).await
    }

    pub async fn expire_discards(&self, path: PathBuf) -> Result<usize> {
        let scope = Arc::clone(&self.scope);
        let gate = Arc::clone(&self.gate);
        run_blocking(SESSION_OPERATION, move || {
            if scope.lore_repository(&path)?.is_some() {
                return Ok(0);
            }
            let admission = Arc::new(scope.admit(&path)?);
            let guard = match gate.try_acquire_shared(Arc::clone(&admission)) {
                Ok(guard) => guard,
                Err(error) if error.class() == shared_errors::ErrorClass::Busy => return Ok(0),
                Err(error) => return Err(error),
            };
            let mut removed = 0;
            guard.execute_with_publication(&mut |checkpoint| {
                scope.validate_repository_admission(&admission)?;
                checkpoint()?;
                removed = admission.with_binding(|| {
                    engine_git::expire_discards(
                        utf8_path(admission.canonical())?,
                        engine_git::GitEnvironmentPolicy::ScrubInherited,
                    )
                })?;
                Ok(())
            })?;
            Ok(removed)
        })
        .await
    }

    pub async fn mutate_with_job(
        &self,
        path: PathBuf,
        operation: MutationOperation,
        job: JobId,
    ) -> Result<MutationResult> {
        self.mutate_scheduled(path, operation, Some(job)).await
    }

    pub fn job_progress(&self, job: &JobId) -> Result<JobProgress> {
        self.scheduler.poll(job)
    }

    pub async fn read_status(
        self: &Arc<Self>,
        path: PathBuf,
        lane: JobLane,
    ) -> Result<RepositoryStatus> {
        let session = Arc::clone(self);
        let key = path.clone();
        self.statuses
            .join(path, move || async move {
                session.read_status_in_lane(key, lane, ReadOperation::Status {}).await
            })
            .await
    }

    pub async fn read_refreshing_status(
        &self,
        path: PathBuf,
        lane: JobLane,
    ) -> Result<RepositoryStatus> {
        self.read_status_in_lane(path, lane, ReadOperation::RefreshedStatus {}).await
    }

    pub async fn read_named_status(
        self: &Arc<Self>,
        path: PathBuf,
        lane: JobLane,
        previous: RepositoryStatus,
        paths: BTreeSet<PathBuf>,
    ) -> Result<(RepositoryStatus, bool)> {
        if remote_endpoint(&path).is_none() && self.scope.lore_repository(&path)?.is_none() {
            let scope = Arc::clone(&self.scope);
            let repository = path.clone();
            let named = run_blocking(NAMED_STATUS_OPERATION, move || {
                let admission = scope.admit(&repository)?;
                let Some(root) = admission.canonical().to_str() else {
                    return Ok(None);
                };
                let merged = admission
                    .with_binding(|| engine_git::status_of_named_paths(root, &previous, &paths))?;
                scope.validate_repository_admission(&admission)?;
                Ok(merged)
            })
            .await;
            match named {
                Ok(Some(status)) => return Ok((status, true)),
                Ok(None) | Err(Error::RepositoryMetadataChanged { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok((self.read_status(path, lane).await?, false))
    }

    async fn read_status_in_lane(
        &self,
        path: PathBuf,
        lane: JobLane,
        operation: ReadOperation,
    ) -> Result<RepositoryStatus> {
        if let Some(endpoint) = remote_endpoint(&path) {
            return self.reopen.read(endpoint, operation, lane).await?.into_status();
        }
        execute_read_in_lane(
            Arc::clone(&self.scope),
            &self.scheduler,
            self.services.clone(),
            path,
            LaneReadRequest {
                operation,
                job: None,
                environment: GitEnvironmentPolicy::ScrubInherited,
                lane,
            },
        )
        .await?
        .into_status()
    }

    async fn mutate_scheduled(
        &self,
        path: PathBuf,
        operation: MutationOperation,
        job: Option<JobId>,
    ) -> Result<MutationResult> {
        self.statuses.forget()?;
        let outcome = self.mutate_guarded(path, operation, job).await;
        self.statuses.forget()?;
        outcome
    }

    async fn mutate_guarded(
        &self,
        path: PathBuf,
        operation: MutationOperation,
        job: Option<JobId>,
    ) -> Result<MutationResult> {
        if let Some(endpoint) = remote_endpoint(&path) {
            if matches!(&operation, MutationOperation::PromoteBranch { .. }) {
                return Err(Error::Flow {
                    reason: shared_errors::FlowRejection::ReleaseNotAvailableHere,
                });
            }
            let outcome = self.reopen.mutate(endpoint.clone(), operation).await;
            if !matches!(outcome, Ok(MutationResult::StoreLfsObject(false))) {
                let only_failed = matches!(outcome, Ok(MutationResult::StoreLfsObject(true)));
                ask_for_left_files(&self.reopen, endpoint, only_failed);
            }
            return outcome;
        }
        execute_guarded_mutation(
            Arc::clone(&self.scope),
            &self.scheduler,
            path,
            operation,
            job,
            Arc::clone(&self.gate),
            GuardedMutationSettings {
                environment: GitEnvironmentPolicy::ScrubInherited,
                data_dir: crate::app_data::app_data_dir()?,
            },
        )
        .await
    }

    pub async fn mutate_checked<C>(
        &self,
        path: PathBuf,
        operation: MutationOperation,
        process_limit: Option<std::time::Duration>,
        before_effect: C,
    ) -> Result<MutationResult>
    where
        C: FnOnce() -> Result<()> + Send + 'static,
    {
        self.run_checked(path, operation, process_limit, None, before_effect).await
    }

    pub async fn mutate_stoppable(
        &self,
        path: PathBuf,
        operation: MutationOperation,
        stop: Arc<AtomicBool>,
    ) -> Result<MutationResult> {
        if remote_endpoint(&path).is_some() {
            return self.mutate(path, operation).await;
        }
        let name = operation.command_name();
        let (asked, refused) = (Arc::clone(&stop), stopped_by_user(name));
        let before_effect = move || match asked.load(Ordering::Acquire) {
            true => Err(refused),
            false => Ok(()),
        };
        let asked = Arc::clone(&stop);
        let outcome = self.run_checked(path, operation, None, Some(stop), before_effect).await;
        match outcome {
            Err(error @ Error::Lore { .. }) => Err(error),
            Err(_) if asked.load(Ordering::Acquire) => Err(stopped_by_user(name)),
            outcome => outcome,
        }
    }

    async fn run_checked<C>(
        &self,
        path: PathBuf,
        operation: MutationOperation,
        process_limit: Option<std::time::Duration>,
        stop: Option<Arc<AtomicBool>>,
        before_effect: C,
    ) -> Result<MutationResult>
    where
        C: FnOnce() -> Result<()> + Send + 'static,
    {
        if remote_endpoint(&path).is_none()
            && let Some(lore) = self.scope.lore_repository(&path)?
        {
            let data_dir = crate::app_data::app_data_dir()?;
            let mutation = LoreMutation { operation, job: None, data_dir, stop };
            self.statuses.forget()?;
            let outcome = lore_write::mutate(&self.scheduler, lore, mutation, before_effect).await;
            self.statuses.forget()?;
            return outcome;
        }
        let admission = self.admit_local(&path).await?;
        let request = AdmittedMutationRequest {
            operation,
            job: None,
            environment: GitEnvironmentPolicy::ScrubInherited,
            submodule_source: None,
            data_dir: crate::app_data::app_data_dir()?,
        };
        self.statuses.forget()?;
        let outcome = execute_checked_guarded_mutation(
            Arc::clone(&self.scope),
            &self.scheduler,
            admission,
            Arc::clone(&self.gate),
            request,
            MutationChecks { external_checkpoint: || Ok(()), process_limit, stop, before_effect },
        )
        .await;
        self.statuses.forget()?;
        outcome
    }

    pub async fn lore_transport(
        &self,
        lore: LoreRepository,
        operation: TransportOperation,
        server: LoreServer,
        job: Option<JobId>,
    ) -> Result<TransportResult> {
        let data_dir = crate::app_data::app_data_dir()?;
        let transport = LoreTransport { operation, server, job, data_dir };
        self.statuses.forget()?;
        let outcome = lore_sync::exchange(&self.scheduler, lore, transport).await;
        self.statuses.forget()?;
        outcome
    }

    pub async fn transport_checked<C>(
        &self,
        path: PathBuf,
        operation: TransportOperation,
        source: Arc<dyn CredentialSource>,
        vault: Arc<dyn team_docs::KeyVault + Send + Sync>,
        process_limit: Option<std::time::Duration>,
        before_effect: C,
    ) -> CredentialSettlement<TransportResult>
    where
        C: Fn(engine_git::TransportCheckpointPhase) -> Result<()> + Send + Sync + 'static,
    {
        let admitted = self.admit_local(&path).await.and_then(|admission| {
            crate::app_data::app_data_dir().map(|data_dir| (admission, data_dir))
        });
        let (admission, data_dir) = match admitted {
            Ok(admitted) => admitted,
            Err(error) => return CredentialSettlement { result: Err(error), warning: None },
        };
        let authority = TransportAuthority::new(
            Arc::clone(&self.scope),
            admission,
            Arc::clone(&source),
            vault,
            data_dir,
        )
        .with_process_limit(process_limit);
        let result = execute_admitted_guarded_transport(
            authority,
            &self.scheduler,
            operation,
            None,
            Arc::clone(&self.gate),
            GitEnvironmentPolicy::HonourCaller,
            before_effect,
        )
        .await;
        settle_credentials_off_runtime(source, result).await
    }

    async fn admit_local(&self, path: &Path) -> Result<Arc<RepositoryAdmission>> {
        if remote_endpoint(path).is_some() {
            return Err(Error::RepositoryPathUnavailable { path: path.to_path_buf() });
        }
        admit_and_validate_scheduled_repository(Arc::clone(&self.scope), &self.scheduler, path)
            .await
    }

    pub async fn with_repository_lease<T, Work, Pending>(
        &self,
        path: PathBuf,
        work: Work,
    ) -> Result<T>
    where
        Work: FnOnce() -> Pending,
        Pending: std::future::Future<Output = Result<T>>,
    {
        let scope = Arc::clone(&self.scope);
        let gate = Arc::clone(&self.gate);
        let guard =
            run_blocking(SESSION_OPERATION, move || gate.acquire(Arc::new(scope.admit(&path)?)))
                .await?;
        let outcome = work().await;
        match (outcome, guard.release()) {
            (Ok(value), Ok(())) => Ok(value),
            (Ok(_), Err(cleanup)) => Err(cleanup),
            (Err(primary), cleanup) => Err(crate::lease_gate::settlement(primary, cleanup)),
        }
    }

    pub fn store(&self) -> Arc<store::SqlStore> {
        Arc::clone(&self.store)
    }

    pub fn scheduler(&self) -> GitScheduler {
        self.scheduler.as_ref().clone()
    }

    pub fn repository_scope(&self) -> Arc<RepositoryScope> {
        Arc::clone(&self.scope)
    }

    pub fn peer_document_replica(
        &self,
        path: &Path,
        vault: &dyn team_docs::KeyVault,
    ) -> Result<PeerDocumentReplica> {
        PeerDocumentReplica::open_in_app_data(
            Arc::clone(&self.scope),
            Arc::new(self.scope.admit(path)?),
            self.scheduler.as_ref().clone(),
            Arc::clone(&self.gate),
            vault,
        )
    }

    pub fn stack_identity(&self, path: &Path) -> Result<PathBuf> {
        Ok(self.scope.admit(path)?.common().to_path_buf())
    }

    pub async fn stack_mutation<T, F>(
        &self,
        path: PathBuf,
        interruption: MutationInterruption,
        operation: F,
    ) -> Result<T>
    where
        T: serde::Serialize + Clone + Send + 'static,
        F: FnOnce(PathBuf, JobContext) -> Result<T> + Send + 'static,
    {
        let admission = Arc::new(self.scope.admit(&path)?);
        execute_guarded_stack_mutation(
            &self.scheduler,
            Arc::clone(&self.scope),
            admission,
            Arc::clone(&self.gate),
            interruption,
            None,
            operation,
        )
        .await
    }

    pub fn cancel_job(&self, job: JobId) -> Result<JobProgress> {
        let progress = self.scheduler.cancel(&JobCancelRequest {
            job: job.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })?;
        if self.reopen.cancel_transport(&job)? {
            return Ok(cancelled_progress_at(
                &job,
                JobCancellationReason::RequestedByUser,
                JobCancellationPoint::SafePoint,
            ));
        }
        Ok(progress)
    }

    pub async fn transport(
        &self,
        path: PathBuf,
        operation: TransportOperation,
        source: Arc<dyn CredentialSource>,
        vault: Arc<dyn team_docs::KeyVault + Send + Sync>,
        job: Option<JobId>,
    ) -> CredentialSettlement<TransportResult> {
        if let Some(endpoint) = remote_endpoint(&path) {
            let early = job.clone();
            let pending = self.reopen.transport(endpoint.clone(), operation, job);
            let result =
                match early.map_or(Ok(()), |job| self.scheduler.reject_if_cancelled_early(&job)) {
                    Ok(()) => pending.await,
                    Err(error) => Err(error),
                };
            ask_for_left_files(&self.reopen, endpoint, false);
            return CredentialSettlement { result, warning: None };
        }
        let data_dir = match crate::app_data::app_data_dir() {
            Ok(data_dir) => data_dir,
            Err(error) => return CredentialSettlement { result: Err(error), warning: None },
        };
        let result = execute_guarded_transport(
            Arc::clone(&self.scope),
            &self.scheduler,
            Arc::clone(&source),
            vault,
            Arc::clone(&self.gate),
            TransportRequest {
                path,
                operation,
                job,
                environment: GitEnvironmentPolicy::HonourCaller,
                data_dir,
            },
        )
        .await;
        settle_credentials_off_runtime(source, result).await
    }

    pub async fn command_options(&self, path: PathBuf) -> Result<RepositoryCommandOptions> {
        let common = self.granted_common(&path)?;
        let store = Arc::clone(&self.store);
        run_blocking(SESSION_OPERATION, move || repository_command_options::read(&store, &common))
            .await
    }

    pub async fn set_command_options(
        &self,
        path: PathBuf,
        options: RepositoryCommandOptions,
    ) -> Result<RepositoryCommandOptions> {
        let common = self.granted_common(&path)?;
        let store = Arc::clone(&self.store);
        run_blocking(SESSION_OPERATION, move || {
            repository_command_options::set(&store, &common, options)
        })
        .await
    }

    pub async fn repository_settings(&self, path: PathBuf) -> Result<RepositorySettings> {
        self.execute_repository_settings(path, RepositorySettingsOperation::Show).await
    }

    pub async fn execute_repository_settings(
        &self,
        path: PathBuf,
        operation: RepositorySettingsOperation,
    ) -> Result<RepositorySettings> {
        let common = self.granted_common(&path)?;
        let store = Arc::clone(&self.store);
        run_blocking(SESSION_OPERATION, move || {
            repository_settings::execute(&store, &common, operation)
        })
        .await
    }

    pub async fn repository_grants(&self) -> Result<RepositoryGrantList> {
        let store = Arc::clone(&self.store);
        let scope = Arc::clone(&self.scope);
        run_blocking(SESSION_OPERATION, move || list_repository_grants(&store, &scope)).await
    }

    pub async fn revoke_repository_grant(&self, identity: String) -> Result<bool> {
        let store = Arc::clone(&self.store);
        let scope = Arc::clone(&self.scope);
        run_blocking(SESSION_OPERATION, move || revoke_repository_grant(&store, &scope, &identity))
            .await
    }

    pub async fn provider_accounts(&self) -> Result<ProviderAccounts> {
        let store = Arc::clone(&self.store);
        run_blocking(SESSION_OPERATION, move || {
            let loaded = store::list_provider_profiles(&store)?;
            Ok(ProviderAccounts {
                accounts: loaded.profiles.into_iter().map(|profile| profile.account).collect(),
                unavailable: loaded.unavailable,
            })
        })
        .await
    }

    pub fn granted_common(&self, path: &Path) -> Result<PathBuf> {
        self.scope
            .granted_common_for_path(path)?
            .ok_or_else(|| Error::RepositoryNotInSession { path: Some(path.to_path_buf()) })
    }

    pub fn invalidate_reads(&self) -> Result<()> {
        self.service.invalidate_reads()
    }

    pub async fn read(&self, path: PathBuf, operation: ReadOperation) -> Result<ReadResult> {
        self.read_as(path, operation, None).await
    }

    pub fn index_progress(&self) -> Option<watch::Receiver<HashMap<String, u64>>> {
        self.services.history_index.as_ref().map(|index| index.subscribe_progress())
    }

    pub async fn remote_index_progress(
        &self,
        path: &Path,
        seen: Option<u64>,
    ) -> Result<Option<u64>> {
        let endpoint = remote_endpoint(path)
            .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.to_owned() })?;
        self.reopen.index_progress(endpoint, seen).await
    }

    pub async fn read_as(
        &self,
        path: PathBuf,
        operation: ReadOperation,
        job: Option<JobId>,
    ) -> Result<ReadResult> {
        if let Some(endpoint) = remote_endpoint(&path) {
            if matches!(&operation, ReadOperation::ReleasePlan { .. }) {
                return Err(Error::Flow {
                    reason: shared_errors::FlowRejection::ReleaseNotAvailableHere,
                });
            }
            return self.reopen.read(endpoint, operation, JobLane::Interactive).await;
        }
        self.execute_local_read(path, operation, job, self.services.clone()).await
    }

    pub async fn search_history(
        &self,
        path: PathBuf,
        request: shared_types::HistorySearchRequest,
        found: crate::reads::HistoryHits,
    ) -> Result<shared_types::HistorySearchOutcome> {
        let operation = ReadOperation::HistorySearch { request };
        let result = match remote_endpoint(&path) {
            Some(_) => self.read(path, operation).await,
            None => {
                let services = ReadServices { history_hits: Some(found), ..self.services.clone() };
                let job = named_job_for_scope(operation.command_name(), &path)?;
                let unshared = Some(mutation_submission_job(job)?);
                self.execute_local_read(path, operation, unshared, services).await
            }
        };
        result?.into_history_search()
    }

    pub async fn read_from_remote(
        &self,
        path: PathBuf,
        operation: ReadOperation,
        credentials: Arc<dyn CredentialSource>,
    ) -> Result<ReadResult> {
        if let Some(endpoint) = remote_endpoint(&path) {
            if matches!(&operation, ReadOperation::ReleasePlan { .. }) {
                return Err(Error::Flow {
                    reason: shared_errors::FlowRejection::ReleaseNotAvailableHere,
                });
            }
            return self.reopen.read(endpoint, operation, JobLane::Interactive).await;
        }
        let services =
            ReadServices { remote_credentials: Some(credentials), ..self.services.clone() };
        self.execute_local_read(path, operation, None, services).await
    }

    async fn execute_local_read(
        &self,
        path: PathBuf,
        operation: ReadOperation,
        job: Option<JobId>,
        services: ReadServices,
    ) -> Result<ReadResult> {
        execute_read(
            Arc::clone(&self.scope),
            &self.scheduler,
            services,
            path,
            operation,
            job,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await
    }

    pub async fn restore_grants(&self) {
        let store = Arc::clone(&self.store);
        let listed = run_blocking(SESSION_OPERATION, move || {
            store::load_authorized_repositories(&store, store::DurableGrantee::Gui)
        })
        .await;
        match listed {
            Ok(load) => {
                self.restoration.send_replace(GrantRestoration::pending(
                    load.grants.iter().map(|grant| grant.canonical_path.clone()),
                ));
                self.service.refresh().await;
                futures_util::stream::iter(load.grants)
                    .for_each_concurrent(None, |grant| self.restore_entry(grant))
                    .await;
            }
            Err(error) => {
                self.restoration
                    .send_replace(GrantRestoration::listing_failed(DashboardFailure::from(&error)));
            }
        }
        self.service.refresh().await;
    }

    async fn restore_entry(&self, grant: store::AuthorizedRepositoryGrant) {
        let store::AuthorizedRepositoryGrant { identity, canonical_path, .. } = grant;
        let (store, scope) = (Arc::clone(&self.store), Arc::clone(&self.scope));
        let restorer = Arc::clone(&self.restorer);
        let canonical = PathBuf::from(&canonical_path);
        let mut restoring = Box::pin(run_blocking(SESSION_OPERATION, move || {
            restorer(store.as_ref(), scope.as_ref(), &identity, &canonical)
        }));
        let restored = tokio::time::timeout(self.restore_timeout, &mut restoring).await;
        let (restoration, service) = (self.restoration.clone(), self.service.clone());
        if let Ok(outcome) = restored {
            settle_entry(&restoration, &service, canonical_path, restored_state(outcome)).await;
            return;
        }
        let timed_out = EntryRestoration::TimedOut;
        settle_entry(&restoration, &service, canonical_path.clone(), timed_out).await;
        tokio::spawn(async move {
            let state = restored_state(restoring.await);
            settle_entry(&restoration, &service, canonical_path, state).await;
        });
    }

    pub fn service(&self) -> &DashboardService {
        &self.service
    }

    pub fn watch_hub(&self) -> RepositoryWatchHub {
        self.watches.clone()
    }

    pub fn reopen(&self) -> Arc<RemoteReopen> {
        Arc::clone(&self.reopen)
    }

    pub async fn open_repository(&self, path: PathBuf) -> Result<PathBuf> {
        self.open_recorded(path).await.map(|(canonical, _)| canonical)
    }

    pub async fn open_recorded(&self, path: PathBuf) -> Result<(PathBuf, Option<String>)> {
        let _recents = self.recents.lock().await;
        let (opened, entry) = open_tracked(&self.store, &self.scope, path).await?;
        match self.record_front(entry).await {
            Ok(dropped_pin) => Ok((opened.canonical, dropped_pin)),
            Err(error) => Err(roll_back_grant(&self.store, &self.scope, opened, error).await),
        }
    }

    async fn forget_explain_answers(&self, path: &str) -> Result<()> {
        let Some(answers) = self.explain_answers.clone() else { return Ok(()) };
        let forgotten = ForgottenAnswers::Repository(path.to_owned());
        run_blocking(SESSION_OPERATION, move || answers.forget(&forgotten)).await
    }

    pub async fn remove_recent(&self, path: &str) -> Result<RemovedRecent> {
        let (store, worktree) = (Arc::clone(&self.store), PathBuf::from(path));
        run_blocking(SESSION_OPERATION, move || {
            store.forget_status(&worktree)?;
            crate::jujutsu::forget_index(&worktree)
        })
        .await?;
        let entry = self.remove_recent_entry(path).await?;
        let answers_kept = self.forget_explain_answers(path).await.err();
        let values = Arc::clone(&self.preview_values);
        let places_kept =
            forget_preview_places(Arc::clone(&self.store), values, path.to_owned()).await.err();
        Ok(RemovedRecent { entry, answers_kept, places_kept })
    }

    async fn remove_recent_entry(&self, path: &str) -> Result<RecentRepositoryEntry> {
        if let Some(row) = self.service.snapshot().unrecorded(path) {
            return Ok(row.entry.clone());
        }
        let removed = {
            let _recents = self.recents.lock().await;
            self.store.remove_recent_repository(self.profile, path.to_owned()).await?
        };
        self.service.remove_row(path);
        self.service.refresh().await;
        Ok(removed)
    }

    pub async fn relocate_recent(&self, path: &str, to: PathBuf) -> Result<()> {
        let _recents = self.recents.lock().await;
        relocate_recent(&self.store, &self.scope, self.profile, path, to).await?;
        self.service.clear_row_failure(path);
        self.service.refresh().await;
        Ok(())
    }

    pub async fn pinned(&self) -> Result<HashSet<String>> {
        Ok(self.store.list_pinned_repositories(self.profile).await?.into_iter().collect())
    }

    pub async fn set_pinned(&self, path: &str, pinned: bool) -> Result<HashSet<String>> {
        let unrecorded = self.service.snapshot().unrecorded(path).map(|row| row.entry.clone());
        if let Some(entry) = unrecorded.filter(|_| pinned) {
            {
                let _recents = self.recents.lock().await;
                self.record_front(entry).await?;
            }
            self.service.refresh().await;
        }
        self.store.set_pinned_repository(self.profile, path.to_owned(), pinned).await?;
        self.pinned().await
    }

    pub async fn restore_recent(&self, entry: RecentRepositoryEntry) -> Result<Option<String>> {
        let dropped_pin = {
            let _recents = self.recents.lock().await;
            self.record_front(entry).await?
        };
        self.service.refresh().await;
        Ok(dropped_pin)
    }

    async fn record_front(&self, entry: RecentRepositoryEntry) -> Result<Option<String>> {
        let opened_at = unix_millis::now()
            .map_err(|_| Error::Validation { reason: copy::UNIX_CLOCK_UNAVAILABLE.to_owned() })?;
        let identity = recent_repositories::remote_endpoint_identity(&entry.path)?;
        self.store
            .record_recent_repository(
                self.profile,
                RecentRepositoryEntry { opened_at, ..entry },
                move |path| {
                    Ok(identity.is_some()
                        && recent_repositories::remote_endpoint_identity(path)? == identity)
                },
            )
            .await
    }
}
