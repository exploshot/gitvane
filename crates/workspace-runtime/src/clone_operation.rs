use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, LoreRefusal, RemoteCloneRefusal, Result};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneCompletion, CloneDestination, CloneFailure, CloneJobUpdate,
    CloneStartOutcome, MAX_ACTIVE_CLONE_JOBS_PER_SESSION, RemoteCloneRequest,
};
use shared_types::remote_protocol::{ProtocolText, RemoteCloneJobId, RpcMethod, RpcOperation};

const CLONE_REGISTRY_LOCK_POISONED: &str = "clone job registry lock is poisoned";
const CLONE_JOB_CAPACITY: &str = "remote clone job capacity reached";
const CLONE_JOB_ID_CONFLICT: &str = "remote clone job id is already active";
const CLONE_JOB_DESTINATION_CONFLICT: &str = "remote clone destination is already active";
const CLONE_JOB_THREAD_UNAVAILABLE: &str = "clone job thread failed to start";
const CLONE_JOB_THREAD_NAME: &str = "gitvane-clone-job";
const TERMINAL_PUBLISH_ATTEMPTS: u32 = 5;
const TERMINAL_PUBLISH_RETRY_INTERVAL: Duration = Duration::from_millis(100);
const CLONE_JOB_THREAD_PANICKED_DURING_SHUTDOWN: &str =
    "clone job thread panicked during shutdown join";
// Total shutdown join budget, not per-job, so quitting
// with several active clone jobs cannot block exit for multiples of this.
const CLONE_JOB_SHUTDOWN_JOIN_BUDGET: Duration = Duration::from_secs(5);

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

pub trait CloneProgressPublisher: Send + Sync + 'static {
    fn publish(&self, job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()>;
}

struct ActiveCloneJob {
    handle: engine_git::CloneCancelHandle,
    normalized_destination: PathBuf,
}

#[derive(Default)]
struct CloneJobState {
    jobs: BTreeMap<RemoteCloneJobId, ActiveCloneJob>,
    threads: HashMap<RemoteCloneJobId, JoinHandle<()>>,
}

pub struct CloneJobRegistry {
    state: Mutex<CloneJobState>,
    credentials: Arc<dyn engine_git::RepositoryCredentials>,
}

struct CloneJobCompletionGuard {
    registry: Arc<CloneJobRegistry>,
    job_id: RemoteCloneJobId,
}

impl Drop for CloneJobCompletionGuard {
    fn drop(&mut self) {
        if let Err(error) = self.registry.finish(&self.job_id) {
            eprintln!("clone job {:?}: registry cleanup refused: {error}", self.job_id);
        }
    }
}

impl CloneJobRegistry {
    pub fn new(credentials: Arc<dyn engine_git::RepositoryCredentials>) -> Self {
        Self { state: Mutex::default(), credentials }
    }

    pub fn start(
        self: &Arc<Self>,
        job_id: RemoteCloneJobId,
        request: RemoteCloneRequest,
        publisher: Arc<dyn CloneProgressPublisher>,
    ) -> Result<CloneStartOutcome> {
        self.start_with_run(job_id, request, publisher, |process, progress| process.run(progress))
    }

    pub fn start_with_run<F>(
        self: &Arc<Self>,
        job_id: RemoteCloneJobId,
        request: RemoteCloneRequest,
        publisher: Arc<dyn CloneProgressPublisher>,
        run: F,
    ) -> Result<CloneStartOutcome>
    where
        F: FnOnce(
                engine_git::CloneProcess,
                &mut dyn FnMut(shared_types::remote_clone::CloneProgressUpdate),
            ) -> Result<CloneCompletion>
            + Send
            + 'static,
    {
        self.start_with_credentials(job_id, request, Arc::clone(&self.credentials), publisher, run)
    }

    pub fn start_with_credentials<F>(
        self: &Arc<Self>,
        job_id: RemoteCloneJobId,
        request: RemoteCloneRequest,
        credentials: Arc<dyn engine_git::RepositoryCredentials>,
        publisher: Arc<dyn CloneProgressPublisher>,
        run: F,
    ) -> Result<CloneStartOutcome>
    where
        F: FnOnce(
                engine_git::CloneProcess,
                &mut dyn FnMut(shared_types::remote_clone::CloneProgressUpdate),
            ) -> Result<CloneCompletion>
            + Send
            + 'static,
    {
        let destination = request.destination().clone();
        let normalized_destination = normalize_destination(&destination)?;
        let process = new_clone_process(&request, destination.clone(), credentials);
        let handle = process.cancel_handle();
        {
            let mut state = lock(&self.state)?;
            if state.jobs.contains_key(&job_id) || state.threads.contains_key(&job_id) {
                return Err(transport(CLONE_JOB_ID_CONFLICT));
            }
            if state.jobs.len() >= MAX_ACTIVE_CLONE_JOBS_PER_SESSION {
                return Err(transport(CLONE_JOB_CAPACITY));
            }
            if state.jobs.values().any(|job| {
                normalized_destination.starts_with(&job.normalized_destination)
                    || job.normalized_destination.starts_with(&normalized_destination)
            }) {
                return Err(transport(CLONE_JOB_DESTINATION_CONFLICT));
            }
            state.jobs.insert(job_id.clone(), ActiveCloneJob { handle, normalized_destination });
            let registry = Arc::clone(self);
            let thread_job_id = job_id.clone();
            let spawned = std::thread::Builder::new()
                .name(CLONE_JOB_THREAD_NAME.to_owned())
                .spawn(move || run_clone_job(process, thread_job_id, publisher, registry, run));
            match spawned {
                Ok(handle) => {
                    state.threads.insert(job_id.clone(), handle);
                }
                Err(_) => {
                    state.jobs.remove(&job_id);
                    return Err(transport(CLONE_JOB_THREAD_UNAVAILABLE));
                }
            }
        }
        Ok(CloneStartOutcome { job_id, destination })
    }

    pub fn cancel(&self, job_id: &RemoteCloneJobId) -> Result<CloneCancelOutcome> {
        let state = lock(&self.state)?;
        let accepted = match state.jobs.get(job_id) {
            Some(job) => {
                job.handle.cancel();
                true
            }
            None => false,
        };
        Ok(CloneCancelOutcome { job_id: job_id.clone(), accepted })
    }

    pub fn cancel_all(&self) -> Result<()> {
        for job in lock(&self.state)?.jobs.values() {
            job.handle.cancel();
        }
        Ok(())
    }

    // Waits at most CLONE_JOB_SHUTDOWN_JOIN_BUDGET in
    // total; a joiner still running past the budget is abandoned to the
    // process exit that follows this call, never blocking it further.
    pub fn cancel_all_and_join(&self) -> Result<()> {
        let handles: Vec<JoinHandle<()>> = {
            let mut state = lock(&self.state)?;
            for job in state.jobs.values() {
                job.handle.cancel();
            }
            std::mem::take(&mut state.threads).into_values().collect()
        };
        if handles.is_empty() {
            return Ok(());
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let joiner =
            std::thread::Builder::new().name(CLONE_JOB_THREAD_NAME.to_owned()).spawn(move || {
                for handle in handles {
                    if handle.join().is_err() {
                        eprintln!("{CLONE_JOB_THREAD_PANICKED_DURING_SHUTDOWN}");
                    }
                }
                let _ = sender.send(());
            });
        joiner.map_err(|_| transport(CLONE_JOB_THREAD_UNAVAILABLE))?;
        match receiver.recv_timeout(CLONE_JOB_SHUTDOWN_JOIN_BUDGET) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(transport(CLONE_JOB_THREAD_PANICKED_DURING_SHUTDOWN));
            }
        }
        Ok(())
    }

    pub fn active_job_count(&self) -> Result<usize> {
        Ok(lock(&self.state)?.jobs.len())
    }

    fn finish(&self, job_id: &RemoteCloneJobId) -> Result<()> {
        let mut state = lock(&self.state)?;
        state.threads.remove(job_id);
        state.jobs.remove(job_id);
        Ok(())
    }
}

fn normalize_destination(destination: &CloneDestination) -> Result<PathBuf> {
    let path = Path::new(destination.as_str());
    for ancestor in path.ancestors() {
        match ancestor.canonicalize() {
            Ok(mut normalized) => {
                let remainder = path.strip_prefix(ancestor).map_err(|_| Error::RemoteClone {
                    reason: RemoteCloneRefusal::InvalidDestination,
                })?;
                for component in remainder.components() {
                    match component {
                        Component::Normal(segment) => normalized.push(segment),
                        Component::ParentDir => {
                            normalized.pop();
                        }
                        Component::CurDir => {}
                        Component::RootDir | Component::Prefix(_) => {
                            return Err(Error::RemoteClone {
                                reason: RemoteCloneRefusal::InvalidDestination,
                            });
                        }
                    }
                }
                return Ok(normalized);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => {
                return Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination });
            }
        }
    }
    Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })
}

fn new_clone_process(
    request: &RemoteCloneRequest,
    destination: CloneDestination,
    credentials: Arc<dyn engine_git::RepositoryCredentials>,
) -> engine_git::CloneProcess {
    engine_git::CloneProcess::new(
        request.url().clone(),
        destination,
        request.credential_mode(),
        request.depth_mode(),
        credentials,
    )
}

fn clone_start_failure(error: &Error) -> CloneFailure {
    match error {
        Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination }
        | Error::CloneFolderMissing { .. } => CloneFailure::DestinationRefused,
        Error::Lore { refusal, .. } => match refusal {
            LoreRefusal::FolderTaken => CloneFailure::DestinationConflict,
            LoreRefusal::NotSignedIn | LoreRefusal::NotAllowed => {
                CloneFailure::AuthenticationRejected
            }
            LoreRefusal::ServerUnreachable => CloneFailure::HostUnreachable,
            _ => CloneFailure::DaemonRefused,
        },
        _ => CloneFailure::DaemonRefused,
    }
}

fn run_clone_job<F>(
    process: engine_git::CloneProcess,
    job_id: RemoteCloneJobId,
    publisher: Arc<dyn CloneProgressPublisher>,
    registry: Arc<CloneJobRegistry>,
    run: F,
) where
    F: FnOnce(
        engine_git::CloneProcess,
        &mut dyn FnMut(shared_types::remote_clone::CloneProgressUpdate),
    ) -> Result<CloneCompletion>,
{
    let _completion = CloneJobCompletionGuard { registry, job_id: job_id.clone() };
    let progress_job_id = job_id.clone();
    let completion = match run(process, &mut |update| {
        if let Err(error) =
            publisher.publish(progress_job_id.clone(), CloneJobUpdate::Progress(update))
        {
            eprintln!("clone job {progress_job_id:?}: progress publish refused: {error}");
        }
    }) {
        Ok(completion) => completion,
        Err(error) => {
            let failure = clone_start_failure(&error);
            let detail = match ProtocolText::from_diagnostic(&error.to_string()) {
                Ok(detail) => Some(detail),
                Err(conversion) => {
                    eprintln!(
                        "clone job {job_id:?}: failure detail conversion refused: {conversion}"
                    );
                    None
                }
            };
            CloneCompletion::Failed { failure, detail }
        }
    };
    publish_terminal_update(&*publisher, &job_id, completion);
}

fn publish_terminal_update(
    publisher: &dyn CloneProgressPublisher,
    job_id: &RemoteCloneJobId,
    completion: CloneCompletion,
) {
    for attempt in 1..=TERMINAL_PUBLISH_ATTEMPTS {
        match publisher.publish(job_id.clone(), CloneJobUpdate::Finished(completion.clone())) {
            Ok(()) => return,
            Err(error) if attempt == TERMINAL_PUBLISH_ATTEMPTS => {
                eprintln!(
                    "clone job {job_id:?}: terminal publish refused after {attempt} attempts: \
                     {error}"
                );
            }
            Err(_) => std::thread::sleep(TERMINAL_PUBLISH_RETRY_INTERVAL),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| transport(CLONE_REGISTRY_LOCK_POISONED))
}
