use agents::{LeaseClock, LeaseError, LeaseService, LeaseStatus, WorktreeAuthority};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;
use store::lease_ledger::{
    LEDGER_ID_BYTES, LeaseLedger, LeaseLedgerStore, LedgerLease, LedgerLeaseState, LedgerProcess,
};

const CONTENDERS: usize = 4;
const FENCE_CYCLES: usize = 5;
const STALE_FENCE: u64 = 7;

#[derive(Default)]
struct Clock(AtomicU64);
impl Clock {
    fn set(&self, seconds: u64) {
        self.0.store(seconds, Ordering::SeqCst);
    }
}
impl LeaseClock for Clock {
    fn now(&self) -> agents::LeaseResult<Duration> {
        Ok(Duration::from_secs(self.0.load(Ordering::SeqCst)))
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
        Err(LeaseError::OccupiedByAgent { owner, task_id, .. }) if owner == "first" && task_id == "held"
    ));
    drop(held);

    let replacement = second.acquire(&second_owner, &second_worktree, "racing", ttl()).unwrap();
    assert!(matches!(
        first.acquire(&first_owner, &first_worktree, "late", ttl()),
        Err(LeaseError::OccupiedByAgent { owner, task_id, .. }) if owner == "second" && task_id == "racing"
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

#[test]
fn contending_services_on_one_worktree_admit_exactly_one_holder() {
    let root = tempfile::tempdir().unwrap();
    let attempt = Arc::new(Barrier::new(CONTENDERS));
    let attempted = Arc::new(Barrier::new(CONTENDERS));
    let contenders: Vec<_> = (0..CONTENDERS)
        .map(|index| {
            let path = root.path().to_path_buf();
            let attempt = Arc::clone(&attempt);
            let attempted = Arc::clone(&attempted);
            std::thread::spawn(move || {
                let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
                let owner = service.open_session("agent").unwrap();
                let worktree = service.register_worktree(authority(&path)).unwrap();
                attempt.wait();
                let outcome = service.acquire(&owner, &worktree, &format!("task-{index}"), ttl());
                let verdict = match &outcome {
                    Ok(_) => Ok(true),
                    Err(LeaseError::Occupied | LeaseError::OccupiedByAgent { .. }) => Ok(false),
                    Err(error) => Err(error.to_string()),
                };
                attempted.wait();
                drop(outcome);
                verdict
            })
        })
        .collect();
    let verdicts: Vec<bool> =
        contenders.into_iter().map(|contender| contender.join().unwrap().unwrap()).collect();
    assert_eq!(verdicts.len(), CONTENDERS);
    assert_eq!(verdicts.iter().filter(|won| **won).count(), 1, "{verdicts:?}");
}

#[test]
fn fences_strictly_increase_across_release_and_reacquire() {
    let root = tempfile::tempdir().unwrap();
    let services = [
        LeaseService::new(1, Arc::new(Clock::default())).unwrap(),
        LeaseService::new(1, Arc::new(Clock::default())).unwrap(),
    ];
    let owners: Vec<_> =
        services.iter().map(|service| service.open_session("agent").unwrap()).collect();
    let worktrees: Vec<_> = services
        .iter()
        .map(|service| service.register_worktree(authority(root.path())).unwrap())
        .collect();
    let fences: Vec<u64> = (0..FENCE_CYCLES)
        .map(|cycle| {
            let side = cycle % services.len();
            services[side].acquire(&owners[side], &worktrees[side], "cycle", ttl()).unwrap().fence()
        })
        .collect();
    assert_eq!(fences.len(), FENCE_CYCLES);
    assert!(fences.windows(2).all(|pair| pair[0] < pair[1]), "{fences:?}");
}

#[test]
fn expired_lease_of_a_vanished_holder_is_reclaimed() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("agent").unwrap();
    let worktree = service.register_worktree(authority(root.path())).unwrap();
    let mut vanished = std::process::Command::new("true").spawn().unwrap();
    let pid = vanished.id();
    vanished.wait().unwrap();
    let stale = LeaseLedger {
        fence: STALE_FENCE,
        leases: vec![LedgerLease {
            id: [7; LEDGER_ID_BYTES],
            worktree: path.clone(),
            owner_id: [9; LEDGER_ID_BYTES],
            owner: "vanished".to_owned(),
            task: "stale".to_owned(),
            fence: STALE_FENCE,
            deadline_nanos: 0,
            state: LedgerLeaseState::Active,
            holder: LedgerProcess { pid, start_time: 1 },
        }],
        holds: Vec::new(),
    };
    let ledger = LeaseLedgerStore::open(&path).unwrap();
    let version = ledger.read().unwrap().version;
    ledger.write(version, &stale).unwrap();
    let before = service.snapshot().unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].status, LeaseStatus::OwnerClosed);
    drop(service.reserve_repository(&worktree).unwrap());
    let fresh = service.acquire(&owner, &worktree, "fresh", ttl()).unwrap();
    assert_eq!(fresh.fence(), STALE_FENCE + 1);
    let after = service.snapshot().unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].task_id, "fresh");
    assert_eq!(after[0].status, LeaseStatus::Active);
}

#[test]
fn a_stale_fence_is_refused_for_a_mutation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("agent").unwrap();
    let worktree = service.register_worktree(authority(root.path())).unwrap();
    let worker = service.acquire(&owner, &worktree, "task", ttl()).unwrap();
    let permit = worker.begin_mutation().unwrap();
    permit.checkpoint().unwrap();
    let ledger = LeaseLedgerStore::open(&path).unwrap();
    let record = ledger.read().unwrap();
    let mut usurped = record.value.clone();
    assert_eq!(usurped.leases.len(), 1);
    let fence = usurped.fence + 1;
    usurped.fence = fence;
    usurped.leases[0].fence = fence;
    usurped.leases[0].id = [3; LEDGER_ID_BYTES];
    ledger.write(record.version, &usurped).unwrap();
    assert!(matches!(permit.checkpoint(), Err(LeaseError::Fenced)));
    assert!(matches!(worker.begin_mutation(), Err(LeaseError::Fenced)));
    assert!(matches!(worker.heartbeat(ttl()), Err(LeaseError::Fenced)));
}

#[test]
fn release_unlocks_the_worktree_while_a_forked_child_shares_the_descriptor() {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    let root = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("agent").unwrap();
    let worktree = service.register_worktree(authority(root.path())).unwrap();
    let held = service.acquire(&owner, &worktree, "task", ttl()).unwrap();
    let (mut ready_reader, ready_writer) = std::io::pipe().unwrap();
    let (gate_reader, mut gate_writer) = std::io::pipe().unwrap();
    let ready = ready_writer.as_raw_fd();
    let gate = gate_reader.as_raw_fd();
    let mut command = std::process::Command::new("true");
    unsafe {
        command.pre_exec(move || {
            let mut byte = [0_u8; 1];
            if libc::write(ready, byte.as_ptr().cast(), 1) != 1
                || libc::read(gate, byte.as_mut_ptr().cast(), 1) != 1
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = std::thread::spawn(move || command.status());
    let mut signal = [0_u8; 1];
    ready_reader.read_exact(&mut signal).unwrap();
    drop(held);
    let reacquired = service.acquire(&owner, &worktree, "task", ttl());
    gate_writer.write_all(&signal).unwrap();
    assert!(child.join().unwrap().unwrap().success());
    drop(ready_writer);
    drop(gate_reader);
    assert!(reacquired.is_ok(), "{:?}", reacquired.err());
}

#[test]
fn failed_release_write_restores_capacity_after_mutation_drain_without_losing_fencing() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let contender = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("agent").unwrap();
    let rival = contender.open_session("rival").unwrap();
    let worktree = service.register_worktree(authority(root.path())).unwrap();
    let alias = contender.register_worktree(authority(root.path())).unwrap();
    let spare = service.register_worktree(authority(other.path())).unwrap();
    let worker = service.acquire(&owner, &worktree, "original", ttl()).unwrap();
    let fence = worker.fence();
    let old_id = worker.id();
    let permit = worker.begin_mutation().unwrap();
    let ledger = LeaseLedgerStore::open(worktree.common_repository_path()).unwrap();
    drop(worker);
    assert!(matches!(service.acquire(&owner, &spare, "early", ttl()), Err(LeaseError::Capacity)));
    assert!(matches!(
        contender.acquire(&rival, &alias, "early", ttl()),
        Err(LeaseError::OccupiedByAgent { .. })
    ));
    assert!(matches!(permit.checkpoint(), Err(LeaseError::Fenced)));
    let original = ledger.read().unwrap();
    assert_eq!(original.value.leases.len(), 1);
    store::lease_ledger::FAIL_NEXT_LEASE_LEDGER_WRITE.set(true);
    drop(permit);
    assert!(!store::lease_ledger::FAIL_NEXT_LEASE_LEDGER_WRITE.get());
    let unreleased = ledger.read().unwrap();
    assert_eq!(unreleased.version, original.version);
    assert_eq!(unreleased.value, original.value);
    let replacement = service.acquire(&owner, &worktree, "replacement", ttl()).unwrap();
    assert!(replacement.fence() > fence);
    assert!(matches!(service.break_lease(old_id), Err(LeaseError::NotFound)));
    replacement.checkpoint().unwrap();
    assert!(matches!(
        contender.acquire(&rival, &alias, "concurrent", ttl()),
        Err(LeaseError::OccupiedByAgent { .. })
    ));
    assert!(matches!(
        service.acquire(&owner, &spare, "concurrent", ttl()),
        Err(LeaseError::Capacity)
    ));
    let active = service.snapshot().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].lease_id, replacement.id());
    drop(replacement);
    assert!(service.snapshot().unwrap().is_empty());
}
