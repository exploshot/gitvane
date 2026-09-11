use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneCompletion, CloneDestination, CloneFailure, CloneJobUpdate,
    CloneStartOutcome, RemoteCloneRequest, MAX_ACTIVE_CLONE_JOBS_PER_SESSION,
};
use shared_types::remote_protocol::{ProtocolText, RemoteCloneJobId, RpcMethod, RpcOperation};

const CLONE_REGISTRY_LOCK_POISONED: &str = "clone job registry lock is poisoned";
const CLONE_JOB_CAPACITY: &str = "remote clone job capacity reached";
const CLONE_JOB_THREAD_UNAVAILABLE: &str = "clone job thread failed to start";
const CLONE_JOB_THREAD_NAME: &str = "gitvane-clone-job";

fn transport(reason: &'static str) -> Error {
    Error::RemoteTransport { reason }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum CloneOperation {
    Start(RemoteCloneRequest),
    Cancel(RemoteCloneJobId),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum CloneResult {
    Start(CloneStartOutcome),
    Cancel(CloneCancelOutcome),
}

impl RpcOperation for CloneOperation {
    fn method(&self) -> RpcMethod {
        RpcMethod::HostClone
    }
}

impl CloneResult {
    pub fn matches(&self, operation: &CloneOperation) -> bool {
        matches!(
            (self, operation),
            (Self::Start(_), CloneOperation::Start(_))
                | (Self::Cancel(_), CloneOperation::Cancel(_))
        )
    }
}

// see NGG-285
pub trait CloneProgressPublisher: Send + Sync + 'static {
    fn publish(&self, job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()>;
}

#[derive(Default)]
pub struct CloneJobRegistry {
    jobs: Mutex<BTreeMap<RemoteCloneJobId, git_engine::CloneCancelHandle>>,
}

impl CloneJobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(
        self: &Arc<Self>,
        job_id: RemoteCloneJobId,
        request: RemoteCloneRequest,
        publisher: Arc<dyn CloneProgressPublisher>,
    ) -> Result<CloneStartOutcome> {
        let destination = request.destination().clone();
        let process = new_clone_process(&request, destination.clone());
        let handle = process.cancel_handle();
        {
            let mut jobs = lock(&self.jobs)?;
            if jobs.len() >= MAX_ACTIVE_CLONE_JOBS_PER_SESSION {
                return Err(transport(CLONE_JOB_CAPACITY));
            }
            jobs.insert(job_id.clone(), handle);
        }
        let registry = Arc::clone(self);
        let thread_job_id = job_id.clone();
        let spawned = std::thread::Builder::new()
            .name(CLONE_JOB_THREAD_NAME.to_owned())
            .spawn(move || run_clone_job(process, thread_job_id, publisher, registry));
        if spawned.is_err() {
            self.finish(&job_id);
            return Err(transport(CLONE_JOB_THREAD_UNAVAILABLE));
        }
        Ok(CloneStartOutcome { job_id, destination })
    }

    pub fn cancel(&self, job_id: &RemoteCloneJobId) -> Result<CloneCancelOutcome> {
        let jobs = lock(&self.jobs)?;
        let accepted = match jobs.get(job_id) {
            Some(handle) => {
                handle.cancel();
                true
            }
            None => false,
        };
        Ok(CloneCancelOutcome { job_id: job_id.clone(), accepted })
    }

    pub fn cancel_all(&self) {
        for handle in cleanup_lock(&self.jobs).values() {
            handle.cancel();
        }
    }

    fn finish(&self, job_id: &RemoteCloneJobId) {
        cleanup_lock(&self.jobs).remove(job_id);
    }
}

// see NGG-285
fn new_clone_process(
    request: &RemoteCloneRequest,
    destination: CloneDestination,
) -> git_engine::CloneProcess {
    git_engine::CloneProcess::new(
        request.url().clone(),
        destination,
        request.credential_mode(),
        request.depth_mode(),
    )
}

fn run_clone_job(
    process: git_engine::CloneProcess,
    job_id: RemoteCloneJobId,
    publisher: Arc<dyn CloneProgressPublisher>,
    registry: Arc<CloneJobRegistry>,
) {
    let progress_job_id = job_id.clone();
    let completion = match process.run(|update| {
        if let Err(error) =
            publisher.publish(progress_job_id.clone(), CloneJobUpdate::Progress(update))
        {
            eprintln!("clone job {progress_job_id:?}: progress publish refused: {error}");
        }
    }) {
        Ok(completion) => completion,
        Err(error) => CloneCompletion::Failed {
            failure: CloneFailure::DaemonRefused,
            detail: ProtocolText::try_from(error.to_string()).ok(),
        },
    };
    // see NGG-285 (F3)
    if let Err(error) = publisher.publish(job_id.clone(), CloneJobUpdate::Finished(completion)) {
        eprintln!("clone job {job_id:?}: terminal publish refused: {error}");
    }
    registry.finish(&job_id);
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| transport(CLONE_REGISTRY_LOCK_POISONED))
}

fn cleanup_lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}
