use crate::remote_connections::{
    self, HeadlessRemoteConnection, ReleaseTransportInputs, RemoteCloneFailure, RemoteWorkerFailure,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, RemoteProtocolRefusal, Result};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneJobUpdate, CloneStartOutcome, RemoteCloneRequest,
};
use shared_types::remote_protocol::{RemoteCloneJobId, RpcErrorResponse};
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::{Notify, mpsc};
use workspace_runtime::clone_operation::CloneProgressPublisher;
use workspace_runtime::live_control::{
    CloneProgressPage, LIVE_CAPACITY_REASON, LiveCapacity, LiveConnection, LiveOperation,
    LiveReservation, LiveResult, LiveWorkerProfile, LiveWorkerSubscription, MAX_LIVE_EVENTS,
    MAX_LIVE_JOBS, WorkerOutputPage, WorkerStarted,
};
use workspace_runtime::local_clone::{LocalCloneConsent, LocalCloneRegistry};
use workspace_runtime::repository_scope::RepositoryScope;

const LOCK_FAILED: &str = "live job controller is unavailable";
const JOB_MISSING: &str = "live clone job is unavailable";
const SUBSCRIPTION_MISSING: &str = "live worker subscription is unavailable";
const CURSOR_EXPIRED: &str = "live clone progress cursor expired";
const PROGRESS_FAILED: &str = "live clone progress is unavailable";
const STORE_UNAVAILABLE: &str = "live job durable store is unavailable";
const ENGINE_COMMIT_NOT_ROUTED: &str = "engine commits are published by the daemon binding";
const REGISTRATION_NOT_ROUTED: &str = "repository registration is handled by the daemon binding";
const RANDOM_EXHAUSTED: &str = "worker subscription ids are exhausted";
const CONTROLLER_OWNER: &str = "the running gitvane-daemon process";
const SUBSCRIPTION_ATTEMPTS: usize = 8;
const JSON_SAFE_SUBSCRIPTION_BITS: u32 = 53;
const JSON_SAFE_SUBSCRIPTION_MASK: u64 = (1_u64 << JSON_SAFE_SUBSCRIPTION_BITS) - 1;

struct CloneState {
    start: Option<CloneStartOutcome>,
    base: u64,
    updates: VecDeque<CloneJobUpdate>,
    complete: bool,
    failed: bool,
}

struct CloneEntry {
    state: Arc<Mutex<CloneState>>,
    cancel: Option<mpsc::Sender<()>>,
    cleanup: Arc<LiveConnectionCleanup>,
}

struct WorkerEntry {
    state: Arc<Mutex<LiveWorkerSubscription>>,
    acknowledged: Arc<Notify>,
    cleanup: Arc<LiveConnectionCleanup>,
}

#[derive(Default)]
pub struct LiveConnectionCleanup {
    complete: AtomicBool,
}

impl LiveConnectionCleanup {
    fn completed() -> Self {
        Self { complete: AtomicBool::new(true) }
    }

    pub fn can_retire(&self, terminal: bool) -> bool {
        terminal && self.complete.load(Ordering::Acquire)
    }

    pub async fn finish<F>(
        &self,
        cleanup: F,
    ) -> std::result::Result<(), shared_errors::RemoteConnectError>
    where
        F: Future<Output = std::result::Result<(), shared_errors::RemoteConnectError>>,
    {
        let result = cleanup.await;
        self.complete.store(true, Ordering::Release);
        result
    }
}

struct LocalPublisher(Arc<Mutex<CloneState>>);

impl CloneProgressPublisher for LocalPublisher {
    fn publish(&self, _job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()> {
        push_clone_update(&self.0, update)
    }
}

pub struct LiveJobController {
    local: LocalCloneRegistry,
    store_path: Result<std::path::PathBuf>,
    verification_probe: Option<workspace_runtime::guest_layers::VerificationProbe>,
    operation_lock_probe: Option<store::guest_layer_cache::OperationLockProbe>,
    clones: Mutex<BTreeMap<RemoteCloneJobId, CloneEntry>>,
    workers: Mutex<BTreeMap<u64, WorkerEntry>>,
    imports: workspace_runtime::guest_layer_import::LayerImports,
    clone_capacity: LiveCapacity,
    worker_capacity: LiveCapacity,
}

impl LiveJobController {
    pub fn with_data_dir(scope: Arc<RepositoryScope>, data_dir: std::path::PathBuf) -> Self {
        Self::with_store_path(scope, Ok(data_dir))
    }

    pub fn with_verification_probe(
        scope: Arc<RepositoryScope>,
        data_dir: std::path::PathBuf,
        probe: workspace_runtime::guest_layers::VerificationProbe,
    ) -> Self {
        let mut controller = Self::with_data_dir(scope, data_dir);
        controller.verification_probe = Some(probe);
        controller
    }

    pub fn with_operation_lock_probe(
        scope: Arc<RepositoryScope>,
        data_dir: std::path::PathBuf,
        probe: store::guest_layer_cache::OperationLockProbe,
    ) -> Self {
        let mut controller = Self::with_data_dir(scope, data_dir);
        controller.operation_lock_probe = Some(probe);
        controller
    }

    fn with_store_path(
        scope: Arc<RepositoryScope>,
        store_path: Result<std::path::PathBuf>,
    ) -> Self {
        Self {
            local: LocalCloneRegistry::new(scope),
            store_path,
            verification_probe: None,
            operation_lock_probe: None,
            clones: Mutex::new(BTreeMap::new()),
            workers: Mutex::new(BTreeMap::new()),
            imports: workspace_runtime::guest_layer_import::LayerImports::default(),
            clone_capacity: LiveCapacity::default(),
            worker_capacity: LiveCapacity::default(),
        }
    }

    pub async fn execute(&self, operation: LiveOperation) -> Result<LiveResult> {
        match operation {
            LiveOperation::StartLocal { request, .. } => {
                self.start_local(request).map(LiveResult::CloneStarted)
            }
            LiveOperation::StartRemote { request, connection } => {
                self.start_remote(request, connection).await.map(LiveResult::CloneStarted)
            }
            LiveOperation::CloneProgress { job_id, cursor } => {
                self.clone_progress(&job_id, cursor).map(LiveResult::CloneProgress)
            }
            LiveOperation::CancelClone { job_id } => {
                self.cancel_clone(&job_id).map(LiveResult::CloneCancelled)
            }
            LiveOperation::WorkerProfiles { connection } => {
                self.worker_profiles(connection).await.map(LiveResult::WorkerProfiles)
            }
            LiveOperation::WorkerBlocked { connection } => {
                self.worker_blocked(connection).await.map(LiveResult::WorkerBlocked)
            }
            LiveOperation::LaunchWorker { connection, profile_id, task_id, input } => self
                .launch_worker(connection, profile_id, task_id, input)
                .await
                .map(LiveResult::WorkerStarted),
            LiveOperation::WorkerOutput { subscription } => {
                self.worker_output(subscription).map(LiveResult::WorkerOutput)
            }
            LiveOperation::AcknowledgeWorkerOutput { subscription, delivered } => {
                self.acknowledge_worker_output(subscription, delivered)?;
                Ok(LiveResult::WorkerOutputAcknowledged { subscription, delivered })
            }
            LiveOperation::LayerStatus => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                workspace_runtime::guest_layers::status_with_probe(
                    data,
                    self.verification_probe.clone(),
                )
                .await
                .map(LiveResult::LayerStatus)
            }
            LiveOperation::LayerFetch { name } => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                let fetcher = providers::guest_layers::GuestLayerFetcher::new()?;
                match name {
                    Some(name) => workspace_runtime::guest_layers::fetch(data, &name, &fetcher)
                        .await
                        .map(|status| LiveResult::LayerFetched(vec![status])),
                    None => workspace_runtime::guest_layers::fetch_all(data, &fetcher)
                        .await
                        .map(LiveResult::LayerFetched),
                }
            }
            LiveOperation::LayerImportBegin { name } => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                let started = self
                    .imports
                    .begin(data, &name, providers::guest_layers::import_blob_count)
                    .await?;
                Ok(LiveResult::LayerImportStarted { token: started.token, needed: started.needed })
            }
            LiveOperation::LayerImportChunk { token, digest, offset, data: encoded } => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                self.imports
                    .append(
                        data,
                        &token,
                        digest,
                        offset,
                        encoded,
                        providers::guest_layers::MAX_LAYER_BYTES,
                    )
                    .await
                    .map(|()| LiveResult::LayerImportAccepted)
            }
            LiveOperation::LayerImportCommit { token } => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                let session = self.imports.take(&token)?;
                let source = providers::guest_layers::LocalGuestLayerSource::new(
                    session.root().to_path_buf(),
                );
                let installed =
                    workspace_runtime::guest_layers::fetch(data, session.name(), &source).await;
                let discarded = session.discard(data).await;
                Ok(LiveResult::LayerImported {
                    status: installed?,
                    staging_retained: discarded.is_err(),
                })
            }
            LiveOperation::LayerImportAbort { token } => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                self.imports.take(&token)?.discard(data).await?;
                Ok(LiveResult::LayerImportAccepted)
            }
            LiveOperation::LayerPrune => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                self.imports.expire()?;
                workspace_runtime::guest_layers::prune_with_lock_probe(
                    data,
                    None,
                    self.operation_lock_probe.clone(),
                )
                .await
                .map(LiveResult::LayerPruned)
            }
            LiveOperation::LayerRemove { name } => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                workspace_runtime::guest_layers::remove_with_lock_probe(
                    data,
                    name,
                    None,
                    self.operation_lock_probe.clone(),
                )
                .await
                .map(LiveResult::LayerRemoved)
            }
            LiveOperation::UserLayerStatus => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                workspace_runtime::user_layers::status(data).await.map(LiveResult::UserLayerStatus)
            }
            LiveOperation::UserLayerBuild { request } => {
                request.validate()?;
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                let resource = crate::agent_run_setup::discover_daemon_resource_directory()?
                    .ok_or_else(user_layer_unavailable)?;
                crate::user_layers::build(&resource, data, request)
                    .await
                    .map(LiveResult::UserLayerBuilt)
            }
            LiveOperation::UserLayerActivate { name } => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                workspace_runtime::user_layers::activate(data, &name)
                    .await
                    .map(LiveResult::UserLayerActivated)
            }
            LiveOperation::UserLayerRemove { name } => {
                let data = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
                workspace_runtime::user_layers::remove(data, &name).await?;
                Ok(LiveResult::UserLayerRemoved)
            }
            LiveOperation::Flow { .. } => {
                Err(Error::Flow { reason: shared_errors::FlowRejection::Checkpoint })
            }
            LiveOperation::RegisterRepository { .. } | LiveOperation::ReleaseRepository { .. } => {
                Err(unavailable(REGISTRATION_NOT_ROUTED))
            }
            LiveOperation::EngineCommit { .. } => Err(unavailable(ENGINE_COMMIT_NOT_ROUTED)),
        }
    }

    fn start_local(&self, request: RemoteCloneRequest) -> Result<CloneStartOutcome> {
        let _reservation = self.reserve_clone()?;
        let database = self.database()?;
        let state = Arc::new(Mutex::new(CloneState {
            start: None,
            base: 0,
            updates: VecDeque::new(),
            complete: false,
            failed: false,
        }));
        let start = self.local.start_with_store(
            request,
            Arc::new(LocalPublisher(Arc::clone(&state))),
            LocalCloneConsent::Granted,
            database,
            store::DurableGrantee::Cli,
        )?;
        lock(&state)?.start = Some(start.clone());
        lock(&self.clones)?.insert(
            start.job_id.clone(),
            CloneEntry {
                state,
                cancel: None,
                cleanup: Arc::new(LiveConnectionCleanup::completed()),
            },
        );
        Ok(start)
    }

    async fn start_remote(
        &self,
        request: RemoteCloneRequest,
        connection: LiveConnection,
    ) -> Result<CloneStartOutcome> {
        request.ensure_network_transport()?;
        let reservation = self.reserve_clone()?;
        let mut connected = connect(connection, self.database()?).await?;
        let setup = async {
            let progress = connected.take_clone_progress().map_err(connection_failure)?;
            let start = remote_connections::start_remote_clone_impl(request, |operation| {
                connected.request_host(operation)
            })
            .await
            .map_err(clone_failure)?;
            let state = Arc::new(Mutex::new(CloneState {
                start: Some(start.clone()),
                base: 0,
                updates: VecDeque::new(),
                complete: false,
                failed: false,
            }));
            let (cancel, cancellations) = mpsc::channel(1);
            let cleanup = Arc::new(LiveConnectionCleanup::default());
            lock(&self.clones)?.insert(
                start.job_id.clone(),
                CloneEntry {
                    state: Arc::clone(&state),
                    cancel: Some(cancel),
                    cleanup: Arc::clone(&cleanup),
                },
            );
            Ok((progress, start, state, cancellations, cleanup))
        }
        .await;
        let (mut progress, start, state, mut cancellations, cleanup) = match setup {
            Ok(started) => started,
            Err(error) => {
                return Err(finish_failed_connection(
                    reservation,
                    connected.shutdown_complete(),
                    error,
                )
                .await);
            }
        };
        let job_id = start.job_id.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    frame = progress.next() => {
                        match frame {
                            Ok(frame) if frame.job_id == job_id => {
                                let terminal = frame.update.is_terminal();
                                if push_clone_update(&state, frame.update).is_err() || terminal {
                                    break;
                                }
                            }
                            Ok(_) => {}
                            Err(_) => {
                                if let Ok(mut state) = lock(&state) { state.failed = true; }
                                break;
                            }
                        }
                    }
                    Some(()) = cancellations.recv() => {
                        if remote_connections::cancel_remote_clone_impl(job_id.as_str().to_owned(), |operation| connected.request_host(operation)).await.is_err() {
                            if let Ok(mut state) = lock(&state) { state.failed = true; }
                            break;
                        }
                    }
                }
            }
            if cleanup.finish(connected.shutdown_complete()).await.is_err()
                && let Ok(mut state) = lock(&state)
                && !state.complete
            {
                state.failed = true;
            }
        });
        Ok(start)
    }

    fn clone_progress(&self, job_id: &RemoteCloneJobId, cursor: u64) -> Result<CloneProgressPage> {
        let state = lock(&self.clones)?
            .get(job_id)
            .map(|entry| Arc::clone(&entry.state))
            .ok_or_else(|| unavailable(JOB_MISSING))?;
        let state = lock(&state)?;
        if state.failed {
            return Err(unavailable(PROGRESS_FAILED));
        }
        if cursor > state.base + state.updates.len() as u64 {
            return Err(unavailable(CURSOR_EXPIRED));
        }
        let cursor = cursor.max(state.base);
        let updates: Vec<_> =
            state.updates.iter().skip((cursor - state.base) as usize).cloned().collect();
        Ok(CloneProgressPage {
            start: state.start.clone().ok_or_else(|| unavailable(PROGRESS_FAILED))?,
            cursor: cursor + updates.len() as u64,
            updates,
            complete: state.complete,
        })
    }

    fn cancel_clone(&self, job_id: &RemoteCloneJobId) -> Result<CloneCancelOutcome> {
        let clones = lock(&self.clones)?;
        let entry = clones.get(job_id).ok_or_else(|| unavailable(JOB_MISSING))?;
        if lock(&entry.state)?.complete {
            return Ok(CloneCancelOutcome { job_id: job_id.clone(), accepted: false });
        }
        match &entry.cancel {
            Some(cancel) => Ok(CloneCancelOutcome {
                job_id: job_id.clone(),
                accepted: cancel.try_send(()).is_ok(),
            }),
            None => self.local.cancel(job_id),
        }
    }

    async fn worker_profiles(&self, connection: LiveConnection) -> Result<Vec<LiveWorkerProfile>> {
        let connected = connect(connection, self.database()?).await?;
        let listed = async {
            let endpoint = first_endpoint(&connected)?;
            connected.list_worker_profiles(&endpoint).await.map_err(worker_failure)
        }
        .await;
        let profiles = settle_connection(connected, listed).await?;
        Ok(profiles
            .into_iter()
            .map(|profile| LiveWorkerProfile {
                profile_id: profile.profile_id,
                label: profile.label,
            })
            .collect())
    }

    async fn worker_blocked(&self, connection: LiveConnection) -> Result<bool> {
        let connected = connect(connection, self.database()?).await?;
        let blocked = async {
            let endpoint = first_endpoint(&connected)?;
            crate::remote_reopen::worktree_blocked_impl(|operation| {
                connected.request_repository(&endpoint, operation)
            })
            .await
        }
        .await;
        settle_connection(connected, blocked).await
    }

    async fn launch_worker(
        &self,
        connection: LiveConnection,
        profile_id: String,
        task_id: String,
        input: String,
    ) -> Result<WorkerStarted> {
        let reservation = self.reserve_worker()?;
        let mut connected = connect(connection, self.database()?).await?;
        let setup = async {
            let output = connected.take_worker_output().map_err(connection_failure)?;
            let endpoint = first_endpoint(&connected)?;
            let launch = connected
                .launch_worker(&endpoint, profile_id, task_id, input)
                .await
                .map_err(worker_failure)?;
            let state = Arc::new(Mutex::new(LiveWorkerSubscription::new(launch.lease_id.clone())));
            let acknowledged = Arc::new(Notify::new());
            let cleanup = Arc::new(LiveConnectionCleanup::default());
            let subscription = {
                let mut workers = lock(&self.workers)?;
                let mut chosen = None;
                for _ in 0..SUBSCRIPTION_ATTEMPTS {
                    let mut bytes = [0u8; size_of::<u64>()];
                    getrandom::fill(&mut bytes).map_err(|_| unavailable(RANDOM_EXHAUSTED))?;
                    let candidate = u64::from_le_bytes(bytes) & JSON_SAFE_SUBSCRIPTION_MASK;
                    if candidate != 0 && !workers.contains_key(&candidate) {
                        chosen = Some(candidate);
                        break;
                    }
                }
                let id = chosen.ok_or_else(|| unavailable(RANDOM_EXHAUSTED))?;
                workers.insert(
                    id,
                    WorkerEntry {
                        state: Arc::clone(&state),
                        acknowledged: Arc::clone(&acknowledged),
                        cleanup: Arc::clone(&cleanup),
                    },
                );
                id
            };
            Ok((output, launch, state, acknowledged, subscription, cleanup))
        }
        .await;
        let (mut output, launch, state, acknowledged, subscription, cleanup) = match setup {
            Ok(started) => started,
            Err(error) => {
                return Err(finish_failed_connection(
                    reservation,
                    connected.shutdown_complete(),
                    error,
                )
                .await);
            }
        };
        let lease_id = launch.lease_id.clone();
        tokio::spawn(async move {
            loop {
                let full = match lock(&state) {
                    Ok(state) => state.is_full(),
                    Err(_) => break,
                };
                if full {
                    acknowledged.notified().await;
                    continue;
                }
                match output.next().await {
                    Ok(frame) if frame.lease_id().as_str() == lease_id.as_str() => {
                        if crate::remote_workers::project(connected.catalog(), &frame).is_err() {
                            if let Ok(mut state) = lock(&state) {
                                state.fail();
                            }
                            break;
                        }
                        let terminal = match lock(&state) {
                            Ok(mut state) => match state.push(frame) {
                                Ok(terminal) => terminal,
                                Err(_) => {
                                    state.fail();
                                    break;
                                }
                            },
                            Err(_) => break,
                        };
                        if terminal {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(_) => {
                        if let Ok(mut state) = lock(&state) {
                            state.fail();
                        }
                        break;
                    }
                }
            }
            if cleanup.finish(connected.shutdown_complete()).await.is_err()
                && let Ok(mut state) = lock(&state)
                && !state.is_complete()
            {
                state.fail();
            }
        });
        Ok(WorkerStarted {
            profile_id: launch.profile_id,
            task_id: launch.task_id,
            lease_id: launch.lease_id,
            subscription,
        })
    }

    fn worker_output(&self, subscription: u64) -> Result<WorkerOutputPage> {
        let state = lock(&self.workers)?
            .get(&subscription)
            .map(|entry| Arc::clone(&entry.state))
            .ok_or_else(|| unavailable(SUBSCRIPTION_MISSING))?;
        lock(&state)?.read(subscription)
    }

    fn acknowledge_worker_output(&self, subscription: u64, delivered: u64) -> Result<()> {
        let workers = lock(&self.workers)?;
        let entry = workers.get(&subscription).ok_or_else(|| unavailable(SUBSCRIPTION_MISSING))?;
        lock(&entry.state)?.acknowledge(delivered)?;
        entry.acknowledged.notify_one();
        Ok(())
    }

    fn reserve_clone(&self) -> Result<LiveReservation<'_>> {
        let mut clones = lock(&self.clones)?;
        while clones.len() + self.clone_capacity.reserved() >= MAX_LIVE_JOBS {
            let mut retired = None;
            for (job_id, entry) in clones.iter() {
                let state = lock(&entry.state)?;
                if entry.cleanup.can_retire(state.complete || state.failed) {
                    retired = Some(job_id.clone());
                    break;
                }
            }
            let job_id = retired.ok_or_else(|| unavailable(LIVE_CAPACITY_REASON))?;
            clones.remove(&job_id);
        }
        self.clone_capacity.reserve(clones.len())
    }

    fn database(&self) -> Result<Arc<store::SqlStore>> {
        let path = self.store_path.as_ref().map_err(|_| unavailable(STORE_UNAVAILABLE))?;
        Ok(Arc::new(store::open_peer_sql_store(path).map_err(|_| unavailable(STORE_UNAVAILABLE))?))
    }

    fn reserve_worker(&self) -> Result<LiveReservation<'_>> {
        let mut workers = lock(&self.workers)?;
        while workers.len() + self.worker_capacity.reserved() >= MAX_LIVE_JOBS {
            let mut retired = None;
            for (subscription, entry) in workers.iter() {
                if entry.cleanup.can_retire(lock(&entry.state)?.can_retire()) {
                    retired = Some(*subscription);
                    break;
                }
            }
            let subscription = retired.ok_or_else(|| unavailable(LIVE_CAPACITY_REASON))?;
            workers.remove(&subscription);
        }
        self.worker_capacity.reserve(workers.len())
    }
}

fn push_clone_update(state: &Mutex<CloneState>, update: CloneJobUpdate) -> Result<()> {
    let mut state = lock(state)?;
    if state.updates.len() >= MAX_LIVE_EVENTS {
        state.updates.pop_front();
        state.base += 1;
    }
    state.complete = update.is_terminal();
    state.updates.push_back(update);
    Ok(())
}

async fn connect(
    connection: LiveConnection,
    database: Arc<store::SqlStore>,
) -> Result<HeadlessRemoteConnection> {
    let catalog = providers_remote::load_daemon_artifact_catalog(
        &connection.artifact_dir,
        shared_errors::ResourceDirectorySource::Argument,
        env!("CARGO_PKG_VERSION"),
    );
    let rejected_artifacts = catalog.rejected.clone();
    let artifact_search = catalog.search.clone();
    let artifacts = catalog.require_artifacts()?;
    let transport = remote_connections::consented_release_transport(ReleaseTransportInputs {
        database,
        artifacts,
        rejected_artifacts,
        artifact_search,
        resource_dir: connection.resource_dir,
        grantee: store::DurableGrantee::Cli,
    })?;
    remote_connections::connect_headless_staged(&transport.config, connection.intent)
        .await
        .map_err(connection_failure)
}

fn first_endpoint(connected: &HeadlessRemoteConnection) -> Result<String> {
    let repository = connected
        .catalog()
        .repositories()
        .first()
        .ok_or_else(|| connection_failure(shared_errors::RemoteConnectError::InvalidCatalog))?;
    Ok(repository.endpoint().to_owned())
}

async fn settle_connection<T>(connected: HeadlessRemoteConnection, result: Result<T>) -> Result<T> {
    let closed = connected.shutdown().await.map_err(connection_failure);
    match (result, closed) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(cleanup)) => Err(cleanup),
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => Err(primary.with_cleanup(cleanup)),
    }
}

pub fn clone_failure(error: RemoteCloneFailure) -> Error {
    match error {
        RemoteCloneFailure::Operation(error) => error,
        RemoteCloneFailure::Rpc(error) => rpc_failure(*error),
    }
}

pub fn worker_failure(error: RemoteWorkerFailure) -> Error {
    match error {
        RemoteWorkerFailure::Operation(error) => error,
        RemoteWorkerFailure::Rpc(error) => rpc_failure(*error),
    }
}

pub fn connection_failure(error: shared_errors::RemoteConnectError) -> Error {
    let message = error.to_string();
    match error.into_undiagnosed() {
        shared_errors::RemoteConnectError::Protocol(source) => source,
        other => {
            let (code, class) = other.typed_code_class();
            Error::RemoteCall { code, class, message }
        }
    }
}

pub async fn finish_failed_connection<F>(
    reservation: LiveReservation<'_>,
    cleanup: F,
    failure: Error,
) -> Error
where
    F: Future<Output = std::result::Result<(), shared_errors::RemoteConnectError>>,
{
    let _cleanup = cleanup.await;
    drop(reservation);
    failure
}

pub(crate) fn rpc_failure(response: RpcErrorResponse) -> Error {
    let failure = response.error;
    let (code, class) = match failure.typed {
        Some(typed) => match (typed.code(), typed.class()) {
            (Ok(code), Ok(class)) => (code, class),
            _ => {
                return Error::RemoteProtocol { reason: RemoteProtocolRefusal::InvalidEnvelope };
            }
        },
        None => remote_connections::remote_code(failure.code),
    };
    Error::RemoteCall { code, class, message: failure.message.as_str().to_owned() }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| unavailable(LOCK_FAILED))
}

fn unavailable(reason: &'static str) -> Error {
    Error::ProcessStateUnavailable { state: reason, owner: CONTROLLER_OWNER }
}

fn user_layer_unavailable() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    }
}
