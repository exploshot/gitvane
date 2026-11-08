use agents::{
    LeaseClock, LeaseError, LeaseService, LeaseSnapshot, LeaseStatus, SystemLeaseClock,
    WorktreeAuthority,
};
use shared_errors::AgentLeaseAdvisoryError;
use shared_types::agent_lease::{
    AgentLeaseAdvisoryStatus as Status, decode_agent_lease_advisory, encode_agent_lease_advisory,
};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
const OBSERVED_MS: u64 = 1_788_912_000_123;
const TTL: Duration = Duration::from_secs(10);
#[derive(Default)]
struct Clock(AtomicU64);
impl Clock {
    fn set_ns(&self, value: u64) {
        self.0.store(value, Ordering::SeqCst);
    }
}
impl LeaseClock for Clock {
    fn now(&self) -> agents::LeaseResult<Duration> {
        Ok(Duration::from_nanos(self.0.load(Ordering::SeqCst)))
    }
}
struct Authority(PathBuf);
impl WorktreeAuthority for Authority {
    fn canonical_path(&self) -> &Path {
        &self.0
    }
    fn common_repository_path(&self) -> &Path {
        &self.0
    }
    fn validate(&self) -> Result<(), LeaseError> {
        if self.0.is_dir() { Ok(()) } else { Err(LeaseError::AuthorityRefused) }
    }
    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(agents::LeaseError::AuthorityRefused)
        }
    }
}
fn one(service: &LeaseService) -> LeaseSnapshot {
    let mut entries = service.snapshot().unwrap();
    assert_eq!(entries.len(), 1);
    entries.remove(0)
}
#[test]
fn acquired_snapshots_project_all_statuses_without_releasing_authority() {
    let mut observed = Vec::new();
    for (state, expected) in [
        (LeaseStatus::Active, Status::Active),
        (LeaseStatus::Expired, Status::Expired),
        (LeaseStatus::Broken, Status::Broken),
        (LeaseStatus::OwnerClosed, Status::OwnerClosed),
        (LeaseStatus::Draining, Status::Draining),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let clock = Arc::new(Clock::default());
        let service = LeaseService::new(1, clock.clone()).unwrap();
        let owner = service.open_session(" Agent Q ").unwrap();
        let handle = service.register_worktree(Arc::new(Authority(path.clone()))).unwrap();
        let worker = service.acquire(&owner, &handle, "run-284", TTL).unwrap();
        let id = worker.id();
        let permit = worker.begin_mutation().unwrap();
        let mut owner = Some(owner);
        let mut worker = Some(worker);
        match state {
            LeaseStatus::Active => (),
            LeaseStatus::Expired => clock.set_ns(10_000_000_000),
            LeaseStatus::Broken => service.break_lease(id).unwrap(),
            LeaseStatus::OwnerClosed => drop(owner.take()),
            LeaseStatus::Draining => drop(worker.take()),
            LeaseStatus::Quarantined => unreachable!("quarantine is crate-internal"),
        }
        let snapshot = one(&service);
        assert_eq!(snapshot.status, state);
        let advisory = snapshot.to_advisory(OBSERVED_MS).unwrap();
        assert_eq!(advisory.status(), expected);
        assert_eq!(advisory.lease_id(), id.to_hex());
        assert_eq!(advisory.worktree_path(), path.to_str().unwrap());
        assert_eq!(advisory.owner(), " Agent Q ");
        assert_eq!(advisory.task_id(), "run-284");
        assert_eq!(
            advisory.expires_at_unix_ms(),
            OBSERVED_MS + if state == LeaseStatus::Expired { 0 } else { 10_000 }
        );
        assert_eq!(
            decode_agent_lease_advisory(&encode_agent_lease_advisory(&advisory).unwrap()).unwrap(),
            advisory
        );
        let second = one(&service);
        assert_eq!(second.lease_id, id);
        assert_eq!(second.fence, snapshot.fence);
        assert_eq!(second.status, state);
        assert!(matches!(
            service.reserve_repository(&handle),
            Err(LeaseError::OccupiedByAgent { .. })
        ));
        observed.push(advisory.status());
        drop(worker);
        drop(owner);
        drop(permit);
        assert!(service.snapshot().unwrap().is_empty());
    }
    assert_eq!(observed.len(), 5);
}
#[test]
fn heartbeat_and_fractional_remaining_use_explicit_checked_ceiling() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(Clock::default());
    let service = LeaseService::new(1, clock.clone()).unwrap();
    let owner = service.open_session("worker").unwrap();
    let handle = service
        .register_worktree(Arc::new(Authority(root.path().canonicalize().unwrap())))
        .unwrap();
    let worker = service.acquire(&owner, &handle, "task", Duration::from_millis(10)).unwrap();
    clock.set_ns(2_500_000);
    let before = one(&service);
    assert_eq!(before.remaining, Duration::from_micros(7500));
    assert_eq!(before.to_advisory(OBSERVED_MS).unwrap().expires_at_unix_ms(), OBSERVED_MS + 8);
    worker.heartbeat(Duration::from_millis(20)).unwrap();
    clock.set_ns(3_000_000);
    let after = one(&service);
    assert_eq!(after.remaining, Duration::from_micros(19_500));
    assert_eq!(after.to_advisory(OBSERVED_MS).unwrap().expires_at_unix_ms(), OBSERVED_MS + 20);
    assert_eq!(after.lease_id, before.lease_id);
    assert_eq!(after.fence, before.fence);
    clock.set_ns(30_000_000);
    let expired = one(&service);
    assert_eq!(expired.status, LeaseStatus::Expired);
    assert!(expired.remaining.is_zero());
    assert_eq!(expired.to_advisory(OBSERVED_MS).unwrap().expires_at_unix_ms(), OBSERVED_MS);
    assert!(matches!(worker.checkpoint(), Err(LeaseError::Fenced)));
}
#[test]
fn normal_system_clock_snapshots_project_without_fractional_millisecond_refusal() {
    let root = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap();
    let owner = service.open_session("worker").unwrap();
    let handle = service
        .register_worktree(Arc::new(Authority(root.path().canonicalize().unwrap())))
        .unwrap();
    let worker = service.acquire(&owner, &handle, "task", TTL).unwrap();
    let mut samples = Vec::new();
    for _ in 0..32 {
        let snapshot = one(&service);
        let advisory = snapshot.to_advisory(OBSERVED_MS).unwrap();
        let expected = u64::try_from(snapshot.remaining.as_nanos().div_ceil(1_000_000)).unwrap();
        assert_eq!(advisory.expires_at_unix_ms(), OBSERVED_MS + expected);
        samples.push(snapshot.remaining.subsec_nanos() % 1_000_000);
    }
    assert_eq!(samples.len(), 32);
    worker.checkpoint().unwrap();
}
#[test]
fn overflow_refuses_without_saturating_or_mutating_the_real_lease() {
    let root = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("worker").unwrap();
    let handle = service
        .register_worktree(Arc::new(Authority(root.path().canonicalize().unwrap())))
        .unwrap();
    let worker = service.acquire(&owner, &handle, "task", TTL).unwrap();
    let mut snapshot = one(&service);
    let cases = [
        (TTL, u64::MAX),
        (Duration::from_secs(u64::MAX), 0),
        (Duration::from_nanos(1), u64::MAX),
        (Duration::new(u64::MAX / 1000, ((u64::MAX % 1000) as u32) * 1_000_000 + 1), 0),
    ];
    let mut refused = 0;
    for (remaining, observed) in cases {
        snapshot.remaining = remaining;
        assert!(matches!(
            snapshot.to_advisory(observed),
            Err(AgentLeaseAdvisoryError::InvalidField { field: "expires_at" })
        ));
        refused += 1;
    }
    assert_eq!(refused, 4);
    snapshot.remaining = Duration::ZERO;
    assert_eq!(snapshot.to_advisory(u64::MAX).unwrap().expires_at_unix_ms(), u64::MAX);
    worker.checkpoint().unwrap();
    assert_eq!(one(&service).remaining, TTL);
}
#[cfg(unix)]
#[test]
fn actual_non_utf8_worktree_fails_projection_without_lossy_path_fallback() {
    use std::os::unix::ffi::OsStringExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(std::ffi::OsString::from_vec(vec![b'w', 0xff]));
    std::fs::create_dir(&path).unwrap();
    let service = LeaseService::new(1, Arc::new(Clock::default())).unwrap();
    let owner = service.open_session("worker").unwrap();
    let handle =
        service.register_worktree(Arc::new(Authority(path.canonicalize().unwrap()))).unwrap();
    let worker = service.acquire(&owner, &handle, "task", TTL).unwrap();
    assert!(matches!(
        one(&service).to_advisory(OBSERVED_MS),
        Err(AgentLeaseAdvisoryError::InvalidField { field: "worktree_path" })
    ));
    worker.checkpoint().unwrap();
    assert_eq!(one(&service).lease_id, worker.id());
    assert!(path.is_dir());
}
