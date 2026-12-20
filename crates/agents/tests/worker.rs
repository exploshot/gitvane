use agents::{
    LeaseClock, LeaseError, LeaseService, LeaseStatus, OwnedWorker, WorkerContext, WorkerTiming,
    WorktreeAuthority, WorktreeHandle, cancellation_refusal, start_owned_worker,
};
use shared_errors::{Error, WorkerError, WorkerResult};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(1);
const TTL: Duration = Duration::from_secs(20);
const HEARTBEAT: Duration = Duration::from_millis(5);
const SHUTDOWN_BOUND: Duration = Duration::from_secs(2);
const REPLACEMENT_ROUNDS: usize = 200;
const OPERATION: &str = "finite_worker_fixture";
const DETAIL: &str = "retained job error";

#[test]
fn cancellation_refusal_is_shared_with_worker_consumers() {
    assert!(cancellation_refusal(&WorkerError::Cancelled));
    assert!(cancellation_refusal(&WorkerError::Lease(LeaseError::Fenced)));
    assert!(cancellation_refusal(&WorkerError::Lease(LeaseError::AuthorityRefused)));
    assert!(!cancellation_refusal(&WorkerError::JoinFailed));
}

#[derive(Default)]
struct Clock(AtomicU64);
impl LeaseClock for Clock {
    fn now(&self) -> agents::LeaseResult<Duration> {
        Ok(Duration::from_secs(self.0.load(Ordering::Acquire)))
    }
}
struct Authority {
    path: PathBuf,
    valid: AtomicBool,
}
impl WorktreeAuthority for Authority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }
    fn common_repository_path(&self) -> &Path {
        &self.path
    }
    fn validate(&self) -> Result<(), LeaseError> {
        if self.valid.load(Ordering::Acquire) { Ok(()) } else { Err(LeaseError::AuthorityRefused) }
    }
    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(agents::LeaseError::AuthorityRefused)
        }
    }
}
struct Fixture {
    _root: tempfile::TempDir,
    clock: Arc<Clock>,
    authority: Arc<Authority>,
    service: Arc<LeaseService>,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(Clock::default());
        let authority = Arc::new(Authority {
            path: root.path().canonicalize().unwrap(),
            valid: AtomicBool::new(true),
        });
        let service = Arc::new(LeaseService::new(1, clock.clone()).unwrap());
        Self { _root: root, clock, authority, service }
    }
    fn worktree(&self) -> WorktreeHandle {
        self.service.register_worktree(self.authority.clone()).unwrap()
    }
    fn spawn(
        &self,
        job: impl FnOnce(WorkerContext) -> WorkerResult<()> + Send + 'static,
    ) -> OwnedWorker {
        start_owned_worker(
            self.service.clone(),
            self.worktree(),
            "fixture-owner",
            "finite-task",
            WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
            job,
        )
        .unwrap()
    }
    fn occupied(&self) {
        let owner = self.service.open_session("replacement").unwrap();
        assert!(matches!(
            self.service.acquire(&owner, &self.worktree(), "replacement", TTL),
            Err(LeaseError::OccupiedByAgent { worktree, owner, task_id })
                if worktree == self._root.path().canonicalize().unwrap()
                    && owner == "fixture-owner" && task_id == "finite-task"
        ));
        assert_eq!(self.service.snapshot().unwrap().len(), 1);
    }
    fn reacquire(&self, previous_fence: u64) {
        assert!(self.service.snapshot().unwrap().is_empty());
        let owner = self.service.open_session("replacement").unwrap();
        let lease = self.service.acquire(&owner, &self.worktree(), "replacement", TTL).unwrap();
        assert!(lease.fence() > previous_fence);
    }
}
async fn until(mut ready: impl FnMut() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !ready() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
}
type SignalSender = mpsc::Sender<()>;
type SignalReceiver = mpsc::Receiver<()>;
type HeldJob = (SignalSender, SignalReceiver, SignalSender, SignalReceiver);

fn held_job() -> HeldJob {
    let (entered, started) = mpsc::channel();
    let (release, released) = mpsc::channel();
    (entered, started, release, released)
}

#[tokio::test]
async fn populated_worker_renews_twice_then_join_releases_with_new_fence() {
    let fixture = Fixture::new();
    let (entered, started, release, released) = held_job();
    let worker = fixture.spawn(move |context| {
        context.checkpoint()?;
        entered.send(()).unwrap();
        released.recv_timeout(WAIT).unwrap();
        Ok(())
    });
    started.recv_timeout(WAIT).unwrap();
    let initial = fixture.service.snapshot().unwrap();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].lease_id, worker.id());
    let mut observed = Vec::new();
    for second in [5, 10] {
        fixture.clock.0.store(second, Ordering::Release);
        until(|| {
            let snapshot = fixture.service.snapshot().unwrap();
            assert_eq!(snapshot.len(), 1);
            snapshot[0].remaining == TTL
        })
        .await;
        let snapshot = fixture.service.snapshot().unwrap();
        assert_eq!(snapshot[0].status, LeaseStatus::Active);
        observed.push(snapshot[0].remaining);
        fixture.occupied();
    }
    assert_eq!(observed, vec![TTL, TTL]);
    release.send(()).unwrap();
    tokio::time::timeout(WAIT, worker.wait()).await.unwrap().unwrap();
    fixture.reacquire(initial[0].fence);
    assert!(matches!(worker.wait().await, Err(WorkerError::AlreadyObserved)));
}

#[tokio::test]
async fn cancelled_observer_can_retry_and_cancellation_waits_for_actual_job() {
    let fixture = Fixture::new();
    let (entered, started, release, released) = held_job();
    let worker = fixture.spawn(move |context| {
        entered.send(()).unwrap();
        released.recv_timeout(WAIT).unwrap();
        assert!(context.cancellation_requested()?);
        assert!(matches!(context.begin_mutation(), Err(WorkerError::Cancelled)));
        Ok(())
    });
    started.recv_timeout(WAIT).unwrap();
    let initial = fixture.service.snapshot().unwrap();
    assert_eq!(initial.len(), 1);
    worker.cancel();
    assert!(tokio::time::timeout(Duration::from_millis(20), worker.wait()).await.is_err());
    fixture.occupied();
    release.send(()).unwrap();
    assert!(matches!(
        tokio::time::timeout(WAIT, worker.wait()).await.unwrap(),
        Err(WorkerError::Cancelled)
    ));
    fixture.reacquire(initial[0].fence);
}

#[tokio::test]
async fn non_cooperative_job_keeps_quarantined_lease_until_thread_finishes() {
    let fixture = Fixture::new();
    let (entered, started) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let worker = fixture.spawn(move |context| {
        drop(context);
        entered.send(()).unwrap();
        released.recv().unwrap();
        Ok(())
    });
    started.recv_timeout(WAIT).unwrap();
    let initial = fixture.service.snapshot().unwrap();
    assert_eq!(initial.len(), 1);
    worker.cancel();
    let started_waiting = Instant::now();
    let result = tokio::time::timeout(WAIT, worker.wait()).await.unwrap();
    assert!(matches!(result, Err(WorkerError::ShutdownTimedOut)));
    assert!(started_waiting.elapsed() < SHUTDOWN_BOUND);
    let blocked = fixture.service.snapshot().unwrap();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].status, LeaseStatus::Quarantined);
    fixture.occupied();
    release.send(()).unwrap();
    until(|| fixture.service.snapshot().unwrap().is_empty()).await;
    fixture.reacquire(initial[0].fence);
}

#[tokio::test]
async fn broken_worker_joins_but_escaped_mutation_permit_still_blocks_replacement() {
    let fixture = Fixture::new();
    let (entered, started) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let worker = fixture.spawn(move |context| {
        entered.send(context.begin_mutation()?).unwrap();
        released.recv_timeout(WAIT).unwrap();
        assert!(context.cancellation_requested()?);
        assert!(context.begin_mutation().is_err());
        Ok(())
    });
    let permit = started.recv_timeout(WAIT).unwrap();
    let initial = fixture.service.snapshot().unwrap();
    assert_eq!(initial.len(), 1);
    fixture.service.break_lease(worker.id()).unwrap();
    fixture.occupied();
    assert!(matches!(permit.checkpoint(), Err(LeaseError::Fenced)));
    release.send(()).unwrap();
    assert!(matches!(
        tokio::time::timeout(WAIT, worker.wait()).await.unwrap(),
        Err(WorkerError::Lease(LeaseError::Fenced))
    ));
    fixture.occupied();
    assert_eq!(fixture.service.snapshot().unwrap()[0].status, LeaseStatus::Broken);
    drop(permit);
    fixture.reacquire(initial[0].fence);
}

#[tokio::test]
async fn drop_requests_stop_but_retained_job_keeps_capacity_until_completion() {
    let fixture = Fixture::new();
    let (entered, started, release, released) = held_job();
    let worker = fixture.spawn(move |context| {
        entered.send(()).unwrap();
        released.recv_timeout(WAIT).unwrap();
        assert!(context.cancellation_requested()?);
        Ok(())
    });
    started.recv_timeout(WAIT).unwrap();
    let initial = fixture.service.snapshot().unwrap();
    assert_eq!(initial.len(), 1);
    drop(worker);
    fixture.occupied();
    release.send(()).unwrap();
    until(|| fixture.service.snapshot().unwrap().is_empty()).await;
    fixture.reacquire(initial[0].fence);
}

#[tokio::test]
async fn empty_snapshot_after_retained_completion_always_admits_a_replacement() {
    for _ in 0..REPLACEMENT_ROUNDS {
        let fixture = Fixture::new();
        let (entered, started, release, released) = held_job();
        let worker = fixture.spawn(move |_context| {
            entered.send(()).unwrap();
            released.recv_timeout(WAIT).unwrap();
            Ok(())
        });
        started.recv_timeout(WAIT).unwrap();
        let initial = fixture.service.snapshot().unwrap();
        drop(worker);
        release.send(()).unwrap();
        let deadline = Instant::now() + WAIT;
        while !fixture.service.snapshot().unwrap().is_empty() {
            assert!(Instant::now() < deadline);
        }
        let owner = fixture.service.open_session("replacement").unwrap();
        let lease = fixture.service.acquire(&owner, &fixture.worktree(), "replacement", TTL);
        assert!(lease.unwrap().fence() > initial[0].fence);
    }
}

#[tokio::test]
async fn revoked_authority_and_job_failure_preserve_both_sources_after_join() {
    let fixture = Fixture::new();
    let (entered, started, release, released) = held_job();
    let (noticed, stopped) = mpsc::channel();
    let worker = fixture.spawn(move |context| {
        entered.send(()).unwrap();
        let end = std::time::Instant::now() + WAIT;
        while !context.cancellation_requested()? {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(POLL);
        }
        noticed.send(()).unwrap();
        released.recv_timeout(WAIT).unwrap();
        Err(Error::Git { operation: OPERATION, detail: DETAIL.to_owned() }.into())
    });
    started.recv_timeout(WAIT).unwrap();
    fixture.authority.valid.store(false, Ordering::Release);
    stopped.recv_timeout(WAIT).unwrap();
    assert_eq!(fixture.service.snapshot().unwrap().len(), 1);
    release.send(()).unwrap();
    let result = tokio::time::timeout(WAIT, worker.wait()).await.unwrap();
    match result {
        Err(WorkerError::StoppingFailed { cause, completion }) => {
            assert!(matches!(*cause, WorkerError::Lease(LeaseError::AuthorityRefused)));
            assert!(
                matches!(*completion, WorkerError::Operation(Error::Git { operation: OPERATION, ref detail }) if detail == DETAIL)
            );
        }
        other => panic!("both typed failures required: {other:?}"),
    }
    assert!(fixture.service.snapshot().unwrap().is_empty());
}

#[tokio::test]
async fn job_panic_is_observed_without_payload_and_releases_populated_lease() {
    let fixture = Fixture::new();
    let (entered, started, release, released) = held_job();
    let worker = fixture.spawn(move |_context| {
        entered.send(()).unwrap();
        released.recv_timeout(WAIT).unwrap();
        panic!("private fixture panic payload")
    });
    started.recv_timeout(WAIT).unwrap();
    let initial = fixture.service.snapshot().unwrap();
    assert_eq!(initial.len(), 1);
    release.send(()).unwrap();
    let error = tokio::time::timeout(WAIT, worker.wait()).await.unwrap().unwrap_err();
    assert!(matches!(error, WorkerError::JoinFailed));
    assert!(!error.to_string().contains("private fixture panic payload"));
    fixture.reacquire(initial[0].fence);
}

#[test]
fn invalid_timing_never_starts_job_or_acquires_lease() {
    let fixture = Fixture::new();
    let starts = Arc::new(AtomicU64::new(0));
    let mut outcomes = Vec::new();
    for (ttl, heartbeat_interval) in [
        (Duration::ZERO, HEARTBEAT),
        (TTL, Duration::ZERO),
        (TTL, TTL),
        (Duration::from_secs(3601), HEARTBEAT),
    ] {
        let observed = starts.clone();
        let result = start_owned_worker(
            fixture.service.clone(),
            fixture.worktree(),
            "owner",
            "task",
            WorkerTiming { ttl, heartbeat_interval },
            move |_| {
                observed.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );
        outcomes.push(matches!(result, Err(WorkerError::Lease(LeaseError::InvalidInput))));
    }
    assert_eq!(outcomes, vec![true; 4]);
    assert_eq!(starts.load(Ordering::SeqCst), 0);
    assert!(fixture.service.snapshot().unwrap().is_empty());
}

#[tokio::test]
async fn concurrent_observers_have_one_terminal_result_after_actual_join() {
    let fixture = Fixture::new();
    let (entered, started, release, released) = held_job();
    let worker = Arc::new(fixture.spawn(move |_| {
        entered.send(()).unwrap();
        released.recv_timeout(WAIT).unwrap();
        Ok(())
    }));
    started.recv_timeout(WAIT).unwrap();
    let mut observers = Vec::new();
    for _ in 0..2 {
        let owned = worker.clone();
        let (ready, waiting) = tokio::sync::oneshot::channel();
        let observer = tokio::spawn(async move {
            ready.send(()).unwrap();
            owned.wait().await
        });
        tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
        observers.push(observer);
    }
    fixture.occupied();
    release.send(()).unwrap();
    let mut results = Vec::new();
    for observer in observers {
        results.push(tokio::time::timeout(WAIT, observer).await.unwrap().unwrap());
    }
    assert_eq!(results.len(), 2);
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results.iter().filter(|result| matches!(result, Err(WorkerError::AlreadyObserved))).count(),
        1
    );
    assert!(fixture.service.snapshot().unwrap().is_empty());
}
