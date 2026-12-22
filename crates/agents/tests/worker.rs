use agents::{
    LeaseClock, LeaseError, LeaseService, LeaseStatus, OwnedWorker, WorkerContext, WorkerTiming,
    WorktreeAuthority, WorktreeHandle, start_owned_worker,
};
use shared_errors::{WorkerError, WorkerResult};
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
async fn supervisor_authority_panic_retains_job_and_lease_until_observed_join() {
    struct PanickingAuthority {
        path: PathBuf,
        panic: AtomicBool,
        entered_panic: mpsc::Sender<()>,
    }
    impl WorktreeAuthority for PanickingAuthority {
        fn canonical_path(&self) -> &Path {
            &self.path
        }
        fn common_repository_path(&self) -> &Path {
            &self.path
        }
        fn validate(&self) -> agents::LeaseResult<()> {
            if self.panic.load(Ordering::Acquire) {
                self.entered_panic.send(()).unwrap();
                panic!("controlled authority panic");
            }
            Ok(())
        }
        fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
            if directory.metadata().map_err(|_| LeaseError::AuthorityRefused)?.is_dir() {
                Ok(())
            } else {
                Err(LeaseError::AuthorityRefused)
            }
        }
    }
    let root = tempfile::tempdir().unwrap();
    let (entered_panic, panicking) = mpsc::channel();
    let authority = Arc::new(PanickingAuthority {
        path: root.path().canonicalize().unwrap(),
        panic: AtomicBool::new(false),
        entered_panic,
    });
    let service = Arc::new(LeaseService::new(1, Arc::new(agents::SystemLeaseClock)).unwrap());
    let worktree = service.register_worktree(authority.clone()).unwrap();
    let (entered, started) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let (finished, completed) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        worktree,
        "owner",
        "task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        move |context| {
            drop(context);
            entered.send(()).unwrap();
            released.recv_timeout(WAIT).unwrap();
            finished.send(()).unwrap();
            Ok(())
        },
    )
    .unwrap();
    started.recv_timeout(WAIT).unwrap();
    assert_eq!(service.snapshot().unwrap().len(), 1);
    authority.panic.store(true, Ordering::Release);
    panicking.recv_timeout(WAIT).unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(20), worker.wait()).await.is_err());
    assert_eq!(service.snapshot().unwrap().len(), 1);
    assert!(matches!(completed.try_recv(), Err(mpsc::TryRecvError::Empty)));
    release.send(()).unwrap();
    completed.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        tokio::time::timeout(WAIT, worker.wait()).await.unwrap(),
        Err(WorkerError::JoinFailed)
    ));
    assert!(service.snapshot().unwrap().is_empty());
}
