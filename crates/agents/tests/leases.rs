use agents::{LeaseClock, LeaseError, LeaseService, LeaseStatus, WorktreeAuthority};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

#[derive(Default)]
struct Clock(AtomicU64);
impl Clock {
    fn set(&self, seconds: u64) {
        self.0.store(seconds, Ordering::SeqCst);
    }
}
impl LeaseClock for Clock {
    fn now(&self) -> Duration {
        Duration::from_secs(self.0.load(Ordering::SeqCst))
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
        if self.valid.load(Ordering::SeqCst) && self.path.is_dir() {
            Ok(())
        } else {
            Err(LeaseError::AuthorityRefused)
        }
    }
    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(agents::LeaseError::AuthorityRefused)
        }
    }
}
fn authority(path: &Path) -> Arc<Authority> {
    Arc::new(Authority { path: path.canonicalize().unwrap(), valid: AtomicBool::new(true) })
}
fn ttl() -> Duration {
    Duration::from_secs(10)
}

#[test]
fn heartbeat_expiry_and_worker_drain_keep_exclusive_ownership() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let service = LeaseService::new(1, clock.clone()).unwrap();
    let owner = service.open_session("agent").unwrap();
    let authority = authority(root.path());
    let worktree = service.register_worktree(authority.clone()).unwrap();
    let alias = service.register_worktree(authority).unwrap();
    let worker = service.acquire(&owner, &worktree, "task", ttl()).unwrap();
    assert!(matches!(
        service.acquire(&owner, &alias, "duplicate", ttl()),
        Err(LeaseError::OccupiedByAgent { worktree: occupied, owner, task_id })
            if occupied == root.path().canonicalize().unwrap()
                && owner == "agent" && task_id == "task"
    ));
    clock.set(5);
    worker.heartbeat(ttl()).unwrap();
    clock.set(10);
    assert_eq!(service.snapshot().unwrap()[0].remaining, Duration::from_secs(5));
    let permit = worker.begin_mutation().unwrap();
    clock.set(15);
    let expired = service.snapshot().unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].status, LeaseStatus::Expired);
    assert!(matches!(worker.heartbeat(ttl()), Err(LeaseError::Fenced)));
    assert!(matches!(worker.begin_mutation(), Err(LeaseError::Fenced)));
    drop(worker);
    assert!(matches!(
        service.acquire(&owner, &worktree, "replacement", ttl()),
        Err(LeaseError::OccupiedByAgent { worktree: occupied, owner, task_id })
            if occupied == root.path().canonicalize().unwrap()
                && owner == "agent" && task_id == "task"
    ));
    drop(permit);
    assert!(service.snapshot().unwrap().is_empty());
    let next = service.acquire(&owner, &worktree, "replacement", ttl()).unwrap();
    assert!(next.fence() > expired[0].fence);
    assert!(root.path().is_dir(), "expiry never removes the worktree");
}

#[test]
fn takeover_waits_for_actual_job_permit_and_old_owner_cannot_renew() {
    let root = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("agent").unwrap();
    let worktree = service.register_worktree(authority(root.path())).unwrap();
    let worker = service.acquire(&owner, &worktree, "running", ttl()).unwrap();
    let old_id = worker.id();
    let permit = worker.begin_mutation().unwrap();
    let (ready, started) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let job = std::thread::spawn(move || {
        ready.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(permit.checkpoint(), Err(LeaseError::Fenced)));
        drop(permit);
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    service.break_lease(old_id).unwrap();
    assert!(worker.cancellation_requested().unwrap());
    assert!(matches!(worker.heartbeat(ttl()), Err(LeaseError::Fenced)));
    drop(worker);
    assert_eq!(service.snapshot().unwrap()[0].status, LeaseStatus::Broken);
    assert!(
        matches!(service.acquire(&owner, &worktree, "new", ttl()), Err(LeaseError::OccupiedByAgent { worktree: occupied, owner, task_id })
            if occupied == root.path().canonicalize().unwrap()
                && owner == "agent" && task_id == "running")
    );
    release.send(()).unwrap();
    job.join().unwrap();
    let new = service.acquire(&owner, &worktree, "new", ttl()).unwrap();
    assert_ne!(new.id(), old_id);
    assert!(matches!(service.break_lease(old_id), Err(LeaseError::NotFound)));
    new.checkpoint().unwrap();
}

#[test]
fn capacity_session_close_and_authority_are_checked_before_effect_admission() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("agent").unwrap();
    let original = authority(root.path());
    let first = service.register_worktree(original.clone()).unwrap();
    let second = service.register_worktree(authority(other.path())).unwrap();
    let worker = service.acquire(&owner, &first, "one", ttl()).unwrap();
    assert!(matches!(service.acquire(&owner, &second, "two", ttl()), Err(LeaseError::Capacity)));
    original.valid.store(false, Ordering::SeqCst);
    assert!(matches!(worker.begin_mutation(), Err(LeaseError::AuthorityRefused)));
    original.valid.store(true, Ordering::SeqCst);
    drop(owner);
    assert!(matches!(worker.checkpoint(), Err(LeaseError::Fenced)));
    assert_eq!(service.snapshot().unwrap()[0].status, LeaseStatus::OwnerClosed);
    drop(worker);
    assert!(service.snapshot().unwrap().is_empty());
}

#[test]
fn foreign_handles_clock_rollback_and_invalid_labels_refuse() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let first = LeaseService::new(1, clock.clone()).unwrap();
    let second = LeaseService::new(1, clock.clone()).unwrap();
    let owner = first.open_session("agent").unwrap();
    let worktree = second.register_worktree(authority(root.path())).unwrap();
    assert!(matches!(
        second.acquire(&owner, &worktree, "task", ttl()),
        Err(LeaseError::ForeignOwner)
    ));
    assert!(matches!(first.open_session("bad\nlabel"), Err(LeaseError::InvalidInput)));
    let own = first.register_worktree(authority(root.path())).unwrap();
    let worker = first.acquire(&owner, &own, "task", ttl()).unwrap();
    clock.set(5);
    worker.heartbeat(ttl()).unwrap();
    clock.set(4);
    assert!(matches!(worker.heartbeat(ttl()), Err(LeaseError::InvalidClock)));
}

#[test]
fn independent_lease_services_cannot_acquire_the_same_worktree() {
    let root = tempfile::tempdir().unwrap();
    let first = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let second = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let first_owner = first.open_session("first").unwrap();
    let second_owner = second.open_session("second").unwrap();
    let first_worktree = first.register_worktree(authority(root.path())).unwrap();
    let second_worktree = second.register_worktree(authority(root.path())).unwrap();
    let held = first.acquire(&first_owner, &first_worktree, "held", ttl()).unwrap();

    assert!(matches!(
        second.acquire(&second_owner, &second_worktree, "racing", ttl()),
        Err(LeaseError::Occupied)
    ));
    drop(held);

    let replacement = second.acquire(&second_owner, &second_worktree, "racing", ttl()).unwrap();
    assert!(matches!(
        first.acquire(&first_owner, &first_worktree, "late", ttl()),
        Err(LeaseError::Occupied)
    ));
    drop(replacement);
    assert!(first.acquire(&first_owner, &first_worktree, "late", ttl()).is_ok());
}

#[test]
fn panicking_authority_does_not_poison_state_or_prevent_drop_cleanup() {
    struct PanickingAuthority {
        path: PathBuf,
        panic: AtomicBool,
    }
    impl WorktreeAuthority for PanickingAuthority {
        fn canonical_path(&self) -> &Path {
            &self.path
        }
        fn common_repository_path(&self) -> &Path {
            &self.path
        }
        fn validate(&self) -> Result<(), LeaseError> {
            assert!(!self.panic.load(Ordering::SeqCst), "injected backend panic");
            Ok(())
        }
        fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
            if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
                Ok(())
            } else {
                Err(agents::LeaseError::AuthorityRefused)
            }
        }
    }
    let root = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("agent").unwrap();
    let authority = Arc::new(PanickingAuthority {
        path: root.path().canonicalize().unwrap(),
        panic: AtomicBool::new(false),
    });
    let handle = service.register_worktree(authority.clone()).unwrap();
    let baseline = Arc::strong_count(&authority);
    let worker = service.acquire(&owner, &handle, "task", ttl()).unwrap();
    assert_eq!(Arc::strong_count(&authority), baseline + 1);
    authority.panic.store(true, Ordering::SeqCst);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.checkpoint())).is_err()
    );
    let snapshot = service.snapshot().unwrap();
    assert!(!snapshot.is_empty());
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].status, LeaseStatus::Active);
    authority.panic.store(false, Ordering::SeqCst);
    drop(worker);
    assert!(service.snapshot().unwrap().is_empty());
    assert_eq!(Arc::strong_count(&authority), baseline);
}
