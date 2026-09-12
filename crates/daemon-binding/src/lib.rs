#![cfg(unix)]
pub mod watch_binding;
use agents::LeaseService;
use shared_types::remote_protocol::{RpcMethod, RpcOperation};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::execute_admitted_guarded_mutation;
pub use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

use watch_binding::DaemonWatchHub;
use workspace_runtime::remote_watch::RemoteWatchOwner;
use workspace_runtime::repository_watch::MAX_SUBSCRIPTIONS;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use providers_remote::{
    clone_progress_channel, invalidation_channel, Cancellation, CloneProgressReceiver,
    CloneProgressSink, InvalidationReceiver, InvalidationSink, ReadHandler,
};
use serde::Serialize;
use shared_errors::{Error, Result};
use shared_types::remote_catalog::{
    CatalogMethod, GrantedRepository, RepositoryGrants, MAX_GRANTED_REPOSITORIES,
};
use shared_types::remote_protocol::{JsonRpcVersion, ProtocolText};
use shared_types::remote_protocol::{
    RemoteCloneJobId, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RpcRequest,
    ServerWelcome, REMOTE_PROTOCOL_VERSION,
};
use shared_types::{JobCancelRequest, JobCancellationReason, JobId};
use tokio::sync::Notify;
use workspace_runtime::clone_operation::{
    CloneJobRegistry, CloneOperation, CloneProgressPublisher, CloneResult,
};
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};
use workspace_runtime::reads::{execute_admitted_read, ReadAuthority, ReadServices};
use workspace_runtime::repository_scope::{RepositoryAdmission, RepositoryScope};

const MAX_SESSIONS: usize = 32;
const MAX_GRANTS_PER_SESSION: usize = 64;
const MAX_JOBS_PER_SESSION: usize = 32;
const RANDOM_BYTES: usize = 16;
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const LOCK_FAILED: &str = "remote session authority is unavailable";
const SESSION_REFUSED: &str = "remote session is not active";
const GRANT_REFUSED: &str = "remote repository grant is not active";
const CAPACITY: &str = "remote session authority capacity reached";
const RANDOM_FAILED: &str = "remote authority identifier generation failed";
const DUPLICATE_JOB: &str = "remote request is already executing";
const CANCELLED: &str = "remote request was cancelled";
const INDEX_JOIN_FAILED: &str = "remote history index did not stop";

const OWNER_SEPARATOR: char = ':';

/// Live index workers belong to one session incarnation and grant, so a
/// second session cannot attach to a revocable worker. Protocol identifiers
/// exclude the separator, so a session scope is exact.
fn history_owner(
    session: &RemoteSessionId,
    incarnation: &RemoteIncarnationId,
    grant: &RemoteGrantId,
) -> Result<HistoryOwner> {
    HistoryOwner::new(format!("{}{}", session_owner_scope(session, incarnation), grant.as_str()))
}

fn session_owner_scope(session: &RemoteSessionId, incarnation: &RemoteIncarnationId) -> String {
    format!("{}{OWNER_SEPARATOR}{}{OWNER_SEPARATOR}", session.as_str(), incarnation.as_str())
}

struct Grant {
    admission: Arc<RepositoryAdmission>,
    active: AtomicBool,
    revoked: Cancellation,
    label: Option<ProtocolText>,
}
struct Session {
    incarnation: RemoteIncarnationId,
    host_grant: RemoteGrantId,
    namespace: String,
    active: AtomicBool,
    closed: Cancellation,
    invalidations: InvalidationSink,
    invalidation_receiver: Mutex<Option<InvalidationReceiver>>,
    grants: Mutex<BTreeMap<RemoteGrantId, Arc<Grant>>>,
    jobs: Mutex<BTreeMap<String, Cancellation>>,
    clone_jobs: Arc<CloneJobRegistry>,
    clone_progress: CloneProgressSink,
    clone_progress_receiver: Mutex<Option<CloneProgressReceiver>>,
}

#[derive(Clone)]
struct DaemonCloneProgress(CloneProgressSink);

impl CloneProgressPublisher for DaemonCloneProgress {
    fn publish(
        &self,
        job_id: RemoteCloneJobId,
        update: shared_types::remote_clone::CloneJobUpdate,
    ) -> Result<()> {
        self.0.publish(job_id, update)
    }
}

#[derive(Clone)]
pub struct BoundRepository {
    session: Arc<Session>,
    grant: Arc<Grant>,
}
impl BoundRepository {
    pub fn admission(&self) -> Arc<RepositoryAdmission> {
        Arc::clone(&self.grant.admission)
    }
    pub fn checkpoint(&self) -> Result<()> {
        ensure_active(&self.session)?;
        if !self.grant.active.load(Ordering::Acquire) {
            return Err(refusal(GRANT_REFUSED));
        }
        Ok(())
    }
    pub fn invalidations(&self) -> Result<InvalidationSink> {
        self.checkpoint()?;
        Ok(self.session.invalidations.clone())
    }
    pub async fn revoked(&self) {
        tokio::select! { _ = self.session.closed.cancelled() => {}, _ = self.grant.revoked.cancelled() => {} }
    }
}

#[derive(Clone)]
pub struct DaemonReadBinding {
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    services: ReadServices,
    leases: Arc<LeaseService>,
    sessions: Arc<Mutex<BTreeMap<RemoteSessionId, Arc<Session>>>>,
    lifecycle: Arc<Lifecycle>,
    watches: Option<DaemonWatchHub>,
    repositories: Arc<Vec<(ProtocolText, Arc<RepositoryAdmission>)>>,
}

#[derive(Default)]
struct Lifecycle {
    closed: AtomicBool,
    jobs: AtomicUsize,
    drained: Notify,
    watches: AtomicUsize,
    watches_drained: Notify,
    watch_failed: AtomicBool,
}

struct WatchRegistration {
    lifecycle: Arc<Lifecycle>,
    completed: bool,
}
impl Drop for WatchRegistration {
    fn drop(&mut self) {
        if !self.completed {
            self.lifecycle.watch_failed.store(true, Ordering::Release);
        }
        self.lifecycle.watches.fetch_sub(1, Ordering::AcqRel);
        self.lifecycle.watches_drained.notify_waiters();
    }
}

struct JobLease {
    lifecycle: Arc<Lifecycle>,
    session: Arc<Session>,
    key: String,
}
impl Drop for JobLease {
    fn drop(&mut self) {
        let mut jobs = cleanup_lock(&self.session.jobs);
        if let Some(cancellation) = jobs.remove(&self.key) {
            cancellation.request();
        }
        self.lifecycle.jobs.fetch_sub(1, Ordering::AcqRel);
        self.lifecycle.drained.notify_waiters();
    }
}

#[derive(Serialize)]
struct Admitted {
    canonical: std::path::PathBuf,
    #[serde(skip)]
    admission: Arc<RepositoryAdmission>,
}

impl DaemonReadBinding {
    pub fn new(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
    ) -> Self {
        Self {
            scope,
            scheduler,
            services,
            leases,
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
            lifecycle: Arc::new(Lifecycle::default()),
            watches: None,
            repositories: Arc::new(Vec::new()),
        }
    }

    pub fn with_repositories(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
        repositories: Vec<(ProtocolText, Arc<RepositoryAdmission>)>,
    ) -> Result<Self> {
        if repositories.len() > MAX_GRANTED_REPOSITORIES {
            return Err(refusal(CAPACITY));
        }
        for (_, admission) in &repositories {
            scope.validate_repository_admission(admission)?;
        }
        let mut binding = Self::new(scope, scheduler, services, leases);
        binding.repositories = Arc::new(repositories);
        Ok(binding)
    }

    pub fn with_repositories_and_watches(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
        repositories: Vec<(ProtocolText, Arc<RepositoryAdmission>)>,
    ) -> Result<Self> {
        if repositories.len() > MAX_SUBSCRIPTIONS {
            return Err(refusal(CAPACITY));
        }
        let hub = DaemonWatchHub::new(Arc::clone(&scope), scheduler.clone());
        let mut binding =
            Self::with_repositories(scope, scheduler, services, leases, repositories)?;
        binding.watches = Some(hub);
        Ok(binding)
    }

    fn start_watches(&self, session_id: &RemoteSessionId, session: &Arc<Session>) -> Result<()> {
        let Some(hub) = &self.watches else { return Ok(()) };
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| refusal(SESSION_REFUSED))?;
        let grants = lock(&session.grants)?;
        if self.lifecycle.watches.load(Ordering::Acquire) + grants.len() > MAX_SUBSCRIPTIONS {
            return Err(refusal(CAPACITY));
        }
        for (grant_id, grant) in grants.iter() {
            let repository =
                BoundRepository { session: Arc::clone(session), grant: Arc::clone(grant) };
            let owner = RemoteWatchOwner {
                session: session_id.clone(),
                incarnation: session.incarnation.clone(),
                grant: grant_id.clone(),
            };
            let hub = hub.clone();
            let lifecycle = Arc::clone(&self.lifecycle);
            lifecycle.watches.fetch_add(1, Ordering::AcqRel);
            let registration =
                WatchRegistration { lifecycle: Arc::clone(&lifecycle), completed: false };
            runtime.spawn(async move {
                let mut registration = registration;
                let result = async {
                    match hub.start(repository.clone(), owner).await? {
                        Some(lease) => lease.wait_until_revoked(&repository).await,
                        None => Ok(()),
                    }
                }
                .await;
                if result.is_err() {
                    lifecycle.watch_failed.store(true, Ordering::Release);
                    repository.session.invalidations.discontinue();
                }
                registration.completed = true;
            });
        }
        Ok(())
    }

    /// Fence publication for a closing session without releasing occupancy; the
    /// actual worker join happens in `join_history_owners`.
    fn fence_history_owners(&self, scope: &str) {
        if let Some(history) = &self.services.history_index {
            history.cancel_owner_scope(scope);
        }
    }

    async fn join_history_owners(&self, scope: String) -> Result<()> {
        let Some(history) = self.services.history_index.clone() else { return Ok(()) };
        match tokio::task::spawn_blocking(move || history.stop_owner_scope(&scope)).await {
            Ok(result) => result,
            Err(_) => Err(refusal(INDEX_JOIN_FAILED)),
        }
    }

    pub async fn shutdown_and_drain(&self) -> Result<()> {
        self.lifecycle.closed.store(true, Ordering::Release);
        let sessions: Vec<_> = lock(&self.sessions)?
            .iter()
            .map(|(id, session)| (id.clone(), session_owner_scope(id, &session.incarnation)))
            .collect();
        for (id, _) in &sessions {
            self.session_closed(id);
        }
        let mut index_stopped = Ok(());
        for (_, scope) in sessions {
            let outcome = self.join_history_owners(scope).await;
            if index_stopped.is_ok() {
                index_stopped = outcome;
            }
        }
        loop {
            let notified = self.lifecycle.watches_drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.lifecycle.watches.load(Ordering::Acquire) == 0 {
                break;
            }
            notified.await;
        }
        self.scheduler.shutdown()?;
        loop {
            let notified = self.lifecycle.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.lifecycle.jobs.load(Ordering::Acquire) == 0 {
                if self.lifecycle.watch_failed.load(Ordering::Acquire) {
                    return Err(refusal("remote watcher failed"));
                }
                return index_stopped;
            }
            notified.await;
        }
    }

    pub async fn grant_repository(
        &self,
        session_id: &RemoteSessionId,
        path: &Path,
    ) -> Result<RemoteGrantId> {
        let session = self.session(session_id)?;
        let key = format!("grant:{}", random_id()?);
        let cancellation = Cancellation::default();
        let _lease = job_lease(
            Arc::clone(&self.lifecycle),
            Arc::clone(&session),
            key.clone(),
            cancellation.clone(),
        )?;
        let job = job_id(&session, &key);
        let path = path.to_path_buf();
        let scope = Arc::clone(&self.scope);
        let admission =
            self.scheduler.run(GitOperationKind::Read, None, Some(job.clone()), move |_| {
                let admission = scope.admit(&path)?;
                Ok(Admitted {
                    canonical: admission.canonical().to_path_buf(),
                    admission: Arc::new(admission),
                })
            });
        let admitted =
            cancellable(&self.scheduler, &job, RpcMethod::RepositoryRead, cancellation, admission)
                .await?;
        let id = RemoteGrantId::try_from(random_id()?)?;
        let mut grants = lock(&session.grants)?;
        ensure_active(&session)?;
        if grants.len() >= MAX_GRANTS_PER_SESSION {
            return Err(refusal(CAPACITY));
        }
        if grants.contains_key(&id) {
            return Err(refusal(RANDOM_FAILED));
        }
        grants.insert(
            id.clone(),
            Arc::new(Grant {
                admission: admitted.admission,
                active: AtomicBool::new(true),
                revoked: Cancellation::default(),
                label: None,
            }),
        );
        Ok(id)
    }

    pub fn revoke_grant(
        &self,
        session_id: &RemoteSessionId,
        grant_id: &RemoteGrantId,
    ) -> Result<bool> {
        let session = self.session(session_id)?;
        let mut grants = lock(&session.grants)?;
        ensure_active(&session)?;
        let Some(grant) = grants.remove(grant_id) else { return Ok(false) };
        grant.active.store(false, Ordering::Release);
        grant.revoked.request();
        let owner = history_owner(session_id, &session.incarnation, grant_id)?;
        self.fence_history_owners(owner.key());
        Ok(true)
    }

    pub fn host_grant(&self, session_id: &RemoteSessionId) -> Result<RemoteGrantId> {
        let session = self.session(session_id)?;
        ensure_active(&session)?;
        Ok(session.host_grant.clone())
    }

    fn session(&self, id: &RemoteSessionId) -> Result<Arc<Session>> {
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(refusal(SESSION_REFUSED));
        }
        let session =
            lock(&self.sessions)?.get(id).cloned().ok_or_else(|| refusal(SESSION_REFUSED))?;
        ensure_active(&session)?;
        Ok(session)
    }

    pub fn capture_grant(
        &self,
        session_id: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
        grant_id: &RemoteGrantId,
    ) -> Result<BoundRepository> {
        let session = self.session(session_id)?;
        if &session.incarnation != incarnation {
            return Err(refusal(SESSION_REFUSED));
        }
        let grant =
            lock(&session.grants)?.get(grant_id).cloned().ok_or_else(|| refusal(GRANT_REFUSED))?;
        let bound = BoundRepository { session, grant };
        bound.checkpoint()?;
        Ok(bound)
    }

    fn grant(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> Result<(Arc<Session>, Arc<Grant>)> {
        if request.protocol_version != REMOTE_PROTOCOL_VERSION
            || request.method != request.params.method()
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let bound =
            self.capture_grant(&request.session_id, &request.incarnation, &request.grant_id)?;
        Ok((bound.session, bound.grant))
    }

    fn host_session(&self, request: &RpcRequest<RepositoryOperation>) -> Result<Arc<Session>> {
        if request.protocol_version != REMOTE_PROTOCOL_VERSION
            || request.method != request.params.method()
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let session = self.session(&request.session_id)?;
        if session.incarnation != request.incarnation || session.host_grant != request.grant_id {
            return Err(refusal(GRANT_REFUSED));
        }
        Ok(session)
    }

    async fn execute_host_clone(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        let session = self.host_session(&request)?;
        let key = request.id.value().to_string();
        let _lease =
            job_lease(Arc::clone(&self.lifecycle), Arc::clone(&session), key, cancellation)?;
        let operation = match request.params {
            RepositoryOperation::HostClone(operation) => operation,
            _ => return Err(refusal(SESSION_REFUSED)),
        };
        let result = match operation {
            CloneOperation::Start(clone_request) => {
                ensure_active(&session)?;
                let job_id = RemoteCloneJobId::try_from(random_id()?)?;
                let publisher: Arc<dyn CloneProgressPublisher> =
                    Arc::new(DaemonCloneProgress(session.clone_progress.clone()));
                CloneResult::Start(session.clone_jobs.start(job_id, clone_request, publisher)?)
            }
            CloneOperation::Cancel(job_id) => {
                ensure_active(&session)?;
                CloneResult::Cancel(session.clone_jobs.cancel(&job_id)?)
            }
        };
        Ok(RepositoryResult::HostClone(result))
    }
}

impl ReadHandler for DaemonReadBinding {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, welcome: &ServerWelcome) -> Result<()> {
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut sessions = lock(&self.sessions)?;
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(refusal(SESSION_REFUSED));
        }
        if sessions.len() >= MAX_SESSIONS {
            return Err(refusal(CAPACITY));
        }
        if sessions.contains_key(&welcome.session_id) {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut grants = BTreeMap::new();
        for (label, admission) in self.repositories.iter() {
            let id = RemoteGrantId::try_from(random_id()?)?;
            if grants
                .insert(
                    id,
                    Arc::new(Grant {
                        admission: Arc::clone(admission),
                        active: AtomicBool::new(true),
                        revoked: Cancellation::default(),
                        label: Some(label.clone()),
                    }),
                )
                .is_some()
            {
                return Err(refusal(RANDOM_FAILED));
            }
        }
        let host_grant = RemoteGrantId::try_from(random_id()?)?;
        if grants.contains_key(&host_grant) {
            return Err(refusal(RANDOM_FAILED));
        }
        let (invalidations, invalidation_receiver) = invalidation_channel();
        let (clone_progress, clone_progress_receiver) =
            clone_progress_channel(welcome.session_id.clone(), welcome.incarnation.clone());
        let session = Arc::new(Session {
            incarnation: welcome.incarnation.clone(),
            host_grant,
            namespace: random_id()?,
            active: AtomicBool::new(true),
            closed: Cancellation::default(),
            invalidations,
            invalidation_receiver: Mutex::new(Some(invalidation_receiver)),
            grants: Mutex::new(grants),
            jobs: Mutex::new(BTreeMap::new()),
            clone_jobs: Arc::new(CloneJobRegistry::new()),
            clone_progress,
            clone_progress_receiver: Mutex::new(Some(clone_progress_receiver)),
        });
        self.start_watches(&welcome.session_id, &session)?;
        sessions.insert(welcome.session_id.clone(), session);
        Ok(())
    }

    fn session_closed(&self, id: &RemoteSessionId) {
        let mut sessions = cleanup_lock(&self.sessions);
        if let Some(session) = sessions.remove(id) {
            session.active.store(false, Ordering::Release);
            session.closed.request();
            session.invalidations.close();
            let owned = session_owner_scope(id, &session.incarnation);
            let mut grants = cleanup_lock(&session.grants);
            for grant in grants.values() {
                grant.active.store(false, Ordering::Release);
                grant.revoked.request();
            }
            grants.clear();
            let jobs = cleanup_lock(&session.jobs);
            for cancellation in jobs.values() {
                cancellation.request();
            }
            session.clone_jobs.cancel_all();
            self.fence_history_owners(&owned);
        }
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        let session = self.session(&welcome.session_id)?;
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION
            || session.incarnation != welcome.incarnation
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let grants = lock(&session.grants)?;
        ensure_active(&session)?;
        let repositories = grants
            .iter()
            .filter_map(|(grant_id, grant)| {
                grant.label.as_ref().map(|label| GrantedRepository {
                    grant_id: grant_id.clone(),
                    label: label.clone(),
                })
            })
            .collect();
        let catalog = RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: session.host_grant.clone(),
            repositories,
        };
        catalog.validate()?;
        Ok(Some(catalog))
    }

    fn take_invalidations(&self, welcome: &ServerWelcome) -> Result<Option<InvalidationReceiver>> {
        let session = self.session(&welcome.session_id)?;
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION
            || session.incarnation != welcome.incarnation
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut receiver = lock(&session.invalidation_receiver)?;
        ensure_active(&session)?;
        Ok(receiver.take())
    }

    fn take_clone_progress(
        &self,
        welcome: &ServerWelcome,
    ) -> Result<Option<CloneProgressReceiver>> {
        let session = self.session(&welcome.session_id)?;
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION
            || session.incarnation != welcome.incarnation
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut receiver = lock(&session.clone_progress_receiver)?;
        ensure_active(&session)?;
        Ok(receiver.take())
    }

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        if matches!(request.params, RepositoryOperation::HostClone(_)) {
            self.host_session(request)?;
        } else {
            self.grant(request)?;
        }
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> Result<Self::Output> {
        if matches!(request.params, RepositoryOperation::HostClone(_)) {
            return self.execute_host_clone(request, cancellation).await;
        }
        let (session, grant) = self.grant(&request)?;
        let key = request.id.value().to_string();
        let _lease = job_lease(
            Arc::clone(&self.lifecycle),
            Arc::clone(&session),
            key.clone(),
            cancellation.clone(),
        )?;
        let job = job_id(&session, &key);
        let scope = Arc::clone(&self.scope);
        let admission = Arc::clone(&grant.admission);
        let owner = history_owner(&request.session_id, &request.incarnation, &request.grant_id)?;
        let checkpoint = move || {
            ensure_active(&session)?;
            if !grant.active.load(Ordering::Acquire) {
                return Err(refusal(GRANT_REFUSED));
            }
            Ok(())
        };
        let method = request.params.method();
        let gate =
            Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), Arc::clone(&self.leases)));
        let future = async {
            match request.params {
                RepositoryOperation::Read(operation) => execute_admitted_read(
                    ReadAuthority::new(scope, admission, owner),
                    &self.scheduler,
                    self.services.clone(),
                    operation,
                    Some(job.clone()),
                    checkpoint,
                )
                .await
                .map(RepositoryResult::Read),
                RepositoryOperation::Mutation(operation) => execute_admitted_guarded_mutation(
                    scope,
                    &self.scheduler,
                    admission,
                    operation,
                    Some(job.clone()),
                    gate,
                    checkpoint,
                )
                .await
                .map(RepositoryResult::Mutation),
                RepositoryOperation::HostClone(_) => Err(refusal(SESSION_REFUSED)),
                RepositoryOperation::LeaseControl(_) | RepositoryOperation::WorkerControl(_) => {
                    Err(refusal(SESSION_REFUSED))
                }
            }
        };
        cancellable(&self.scheduler, &job, method, cancellation, future).await
    }
}

fn job_id(session: &Session, key: &str) -> JobId {
    JobId { query_key: format!("remote:{}:{key}", session.namespace), sequence: 1 }
}
fn job_lease(
    lifecycle: Arc<Lifecycle>,
    session: Arc<Session>,
    key: String,
    cancellation: Cancellation,
) -> Result<JobLease> {
    {
        let mut jobs = lock(&session.jobs)?;
        ensure_active(&session)?;
        if jobs.len() >= MAX_JOBS_PER_SESSION {
            return Err(refusal(CAPACITY));
        }
        if jobs.contains_key(&key) {
            return Err(refusal(DUPLICATE_JOB));
        }
        jobs.insert(key.clone(), cancellation);
        lifecycle.jobs.fetch_add(1, Ordering::AcqRel);
    }
    Ok(JobLease { lifecycle, session, key })
}
async fn cancellable<T>(
    scheduler: &GitScheduler,
    job: &JobId,
    method: RpcMethod,
    cancellation: Cancellation,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    if cancellation.requested() {
        return Err(refusal(CANCELLED));
    }
    tokio::pin!(future);
    tokio::select! {
        biased;
        result = &mut future => result,
        _ = cancellation.cancelled() => {
            let cancellation_result = match method {
                RpcMethod::RepositoryRead => scheduler.cancel(&JobCancelRequest { job: job.clone(), reason: JobCancellationReason::RequestedByUser }).map(|_| ()),
                RpcMethod::RepositoryMutation => scheduler.cancel_queued_mutation(job).map(|_| ()),
                RpcMethod::HostClone | RpcMethod::RepositoryLeaseControl | RpcMethod::RepositoryWorkerControl => Ok(()),
            };
            let result = future.await;
            cancellation_result?;
            result
        }
    }
}
fn ensure_active(session: &Session) -> Result<()> {
    if session.active.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(refusal(SESSION_REFUSED))
    }
}
fn random_id() -> Result<String> {
    let mut bytes = [0u8; RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| refusal(RANDOM_FAILED))?;
    let mut text = String::with_capacity(RANDOM_BYTES * 2);
    for byte in bytes {
        text.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        text.push(HEX_DIGITS[(byte & 15) as usize] as char);
    }
    Ok(text)
}
fn cleanup_lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}
fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| refusal(LOCK_FAILED))
}
fn refusal(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

#[cfg(test)]
#[path = "../tests/unit/binding.rs"]
mod tests;
