use crate::advisory::AdvisoryPublication;
use crate::{LeaseError, LeaseId, LeaseService, MutationPermit, WorkerLease, WorktreeHandle};
use shared_errors::{WorkerError, WorkerResult};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, oneshot};

const MAX_TTL: Duration = Duration::from_secs(3600);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const SUPERVISOR_NAME: &str = "gitvane-worker-owner";
const WORKER_NAME: &str = "gitvane-worker";

pub struct WorkerTiming {
    pub ttl: Duration,
    pub heartbeat_interval: Duration,
}
impl WorkerTiming {
    fn validate(&self) -> WorkerResult<()> {
        if self.ttl.is_zero()
            || self.ttl > MAX_TTL
            || self.heartbeat_interval.is_zero()
            || self.heartbeat_interval >= self.ttl
        {
            return Err(LeaseError::InvalidInput.into());
        }
        Ok(())
    }
}

pub struct WorkerContext {
    lease: Arc<WorkerLease>,
    cancel: Arc<AtomicBool>,
}
impl WorkerContext {
    pub(crate) fn quarantine(&self) -> WorkerResult<()> {
        Ok(self.lease.quarantine()?)
    }
    pub fn cancellation_requested(&self) -> WorkerResult<bool> {
        if self.cancel.load(Ordering::Acquire) {
            return Ok(true);
        }
        Ok(self.lease.cancellation_requested()?)
    }
    pub fn checkpoint(&self) -> WorkerResult<()> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(WorkerError::Cancelled);
        }
        Ok(self.lease.checkpoint()?)
    }
    pub fn begin_mutation(&self) -> WorkerResult<MutationPermit> {
        self.checkpoint()?;
        Ok(self.lease.begin_mutation()?)
    }
}

pub struct OwnedWorker {
    id: LeaseId,
    cancel: Arc<AtomicBool>,
    completion: Mutex<Option<oneshot::Receiver<WorkerResult<()>>>>,
}
impl OwnedWorker {
    pub fn id(&self) -> LeaseId {
        self.id
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub async fn wait(&self) -> WorkerResult<()> {
        let mut retained = self.completion.lock().await;
        let receiver = retained.as_mut().ok_or(WorkerError::AlreadyObserved)?;
        let result = receiver.await;
        *retained = None;
        result.map_err(|_| WorkerError::JoinFailed)?
    }
}
impl Drop for OwnedWorker {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub fn start_owned_worker<F>(
    service: Arc<LeaseService>,
    worktree: WorktreeHandle,
    owner: &str,
    task: &str,
    timing: WorkerTiming,
    job: F,
) -> WorkerResult<OwnedWorker>
where
    F: FnOnce(WorkerContext) -> WorkerResult<()> + Send + 'static,
{
    spawn_owned(service, worktree, owner, task, timing, job, || ())
}

pub(crate) fn spawn_owned<F, C>(
    service: Arc<LeaseService>,
    worktree: WorktreeHandle,
    owner: &str,
    task: &str,
    timing: WorkerTiming,
    job: F,
    released: C,
) -> WorkerResult<OwnedWorker>
where
    F: FnOnce(WorkerContext) -> WorkerResult<()> + Send + 'static,
    C: FnOnce() + Send + 'static,
{
    timing.validate()?;
    let session = service.open_session(owner)?;
    let lease = Arc::new(service.acquire(&session, &worktree, task, timing.ttl)?);
    let id = lease.id();
    let advisory = match worktree.advisory_directory() {
        Some(directory) => Some(AdvisoryPublication::new(directory, &service, id)?),
        None => None,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (sender, receiver) = oneshot::channel();
    thread::Builder::new()
        .name(SUPERVISOR_NAME.to_owned())
        .spawn(move || {
            let result =
                supervise(lease, &service, advisory, worker_cancel, timing, move |context| {
                    thread::Builder::new().name(WORKER_NAME.to_owned()).spawn(move || {
                        context.checkpoint()?;
                        job(context)
                    })
                });
            drop(session);
            released();
            let _observed = sender.send(result);
        })
        .map_err(WorkerError::Spawn)?;
    Ok(OwnedWorker { id, cancel, completion: Mutex::new(Some(receiver)) })
}

fn supervise<F>(
    lease: Arc<WorkerLease>,
    service: &LeaseService,
    mut advisory: Option<AdvisoryPublication>,
    cancel: Arc<AtomicBool>,
    timing: WorkerTiming,
    job: F,
) -> WorkerResult<()>
where
    F: FnOnce(WorkerContext) -> std::io::Result<thread::JoinHandle<WorkerResult<()>>>,
{
    let mut retained = None;
    let result = match catch_unwind(AssertUnwindSafe(|| -> WorkerResult<()> {
        let context = WorkerContext { lease: Arc::clone(&lease), cancel: Arc::clone(&cancel) };
        context.checkpoint()?;
        let worker = job(context).map_err(WorkerError::Spawn)?;
        retained = Some(RetainedJob {
            worker: Some(worker),
            cancel: Arc::clone(&cancel),
            _lease: Arc::clone(&lease),
        });
        let mut stopping = None;
        let mut renewed = Instant::now();
        let mut refresh_failure_reported = false;
        loop {
            if stopping.is_none() {
                let state = if cancel.load(Ordering::Acquire) {
                    Err(WorkerError::Cancelled)
                } else if renewed.elapsed() >= timing.heartbeat_interval {
                    renewed = Instant::now();
                    match lease.heartbeat(timing.ttl) {
                        Ok(()) => {
                            if let Some(publication) = advisory.as_mut()
                                && let Err(error) = publication.refresh(service)
                                && !refresh_failure_reported
                            {
                                eprintln!("gitvane-worker-advisory refresh: {error}");
                                refresh_failure_reported = true;
                            }
                            Ok(())
                        }
                        Err(error) => Err(WorkerError::Lease(error)),
                    }
                } else {
                    lease.checkpoint().map_err(WorkerError::Lease)
                };
                if let Err(error) = state {
                    cancel.store(true, Ordering::Release);
                    stopping = Some(error);
                }
            }
            if retained.as_ref().ok_or(WorkerError::JoinFailed)?.is_finished()? {
                break;
            }
            thread::sleep(POLL_INTERVAL.min(timing.heartbeat_interval));
        }
        let completion = retained.as_mut().ok_or(WorkerError::JoinFailed)?.join();
        retained = None;
        match (stopping, completion) {
            (Some(cause), Err(completion))
                if cancellation_refusal(&cause) && cancellation_refusal(&completion) =>
            {
                Err(cause)
            }
            (Some(cause), Err(completion)) => Err(WorkerError::StoppingFailed {
                cause: Box::new(cause),
                completion: Box::new(completion),
            }),
            (Some(cause), Ok(())) => Err(cause),
            (None, completion) => completion,
        }
    })) {
        Ok(result) => result,
        Err(_) => Err(WorkerError::JoinFailed),
    };
    let result = cleanup_retained(result, retained);
    let release = match advisory.as_mut() {
        Some(publication) if lease.quarantined() => {
            let refreshed = publication.refresh(service);
            publication.retain();
            refreshed
        }
        Some(publication) => publication.release(),
        None => Ok(()),
    };
    match (result, release) {
        (Err(cause), Err(release)) => {
            Err(WorkerError::ReleaseFailed { cause: Box::new(cause), release: Box::new(release) })
        }
        (Err(cause), Ok(())) => Err(cause),
        (Ok(()), Err(release)) => Err(release),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn cleanup_retained(result: WorkerResult<()>, retained: Option<RetainedJob>) -> WorkerResult<()> {
    let completion = retained.map(|mut job| job.join()).transpose();
    match (result, completion) {
        (Err(cause), Err(completion))
            if cancellation_refusal(&cause) && cancellation_refusal(&completion) =>
        {
            Err(cause)
        }
        (Err(cause), Err(completion)) => Err(WorkerError::StoppingFailed {
            cause: Box::new(cause),
            completion: Box::new(completion),
        }),
        (Err(cause), Ok(_)) => Err(cause),
        (Ok(()), Err(completion)) => Err(completion),
        (Ok(()), Ok(())) => Ok(()),
    }
}

pub fn cancellation_refusal(error: &WorkerError) -> bool {
    matches!(
        error,
        WorkerError::Cancelled
            | WorkerError::Lease(crate::LeaseError::Fenced | crate::LeaseError::AuthorityRefused)
    )
}

struct RetainedJob {
    worker: Option<thread::JoinHandle<WorkerResult<()>>>,
    cancel: Arc<AtomicBool>,
    _lease: Arc<WorkerLease>,
}
impl RetainedJob {
    fn is_finished(&self) -> WorkerResult<bool> {
        Ok(self.worker.as_ref().ok_or(WorkerError::JoinFailed)?.is_finished())
    }
    fn join(&mut self) -> WorkerResult<()> {
        self.worker
            .take()
            .ok_or(WorkerError::JoinFailed)?
            .join()
            .map_err(|_| WorkerError::JoinFailed)?
    }
}
impl Drop for RetainedJob {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.cancel.store(true, Ordering::Release);
            let _completion = worker.join();
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/worker.rs"]
mod tests;
