#![cfg(unix)]

use agents::{
    start_owned_worker, LeaseError, LeaseResult, LeaseService, SystemLeaseClock, WorkerTiming,
    WorktreeAuthority,
};
use shared_errors::{Error, WorkerError};
use shared_types::agent_lease::{decode_agent_lease_advisory, AgentLeaseAdvisoryStatus};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const ADVISORY_FILE: &str = "gitvane-lease.json";
const OWNER: &str = "AgentQ";
const TASK: &str = "run-284";
const TTL: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_millis(50);
const RELEASE_TTL: Duration = Duration::from_secs(20);
const RELEASE_HEARTBEAT: Duration = Duration::from_secs(10);
const OBSERVATION_DEADLINE: Duration = Duration::from_secs(5);
const OBSERVATION_INTERVAL: Duration = Duration::from_millis(20);

struct Authority {
    worktree: PathBuf,
    common: PathBuf,
    advisory: PathBuf,
}
impl WorktreeAuthority for Authority {
    fn canonical_path(&self) -> &Path {
        &self.worktree
    }
    fn common_repository_path(&self) -> &Path {
        &self.common
    }
    fn advisory_directory(&self) -> Option<&Path> {
        Some(&self.advisory)
    }
    fn validate(&self) -> LeaseResult<()> {
        if self.worktree.is_dir() && self.advisory.is_dir() {
            Ok(())
        } else {
            Err(LeaseError::AuthorityRefused)
        }
    }
}

#[tokio::test]
async fn owned_worker_publishes_renews_and_cleans_its_advisory_after_join() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let victim = root.path().join("victim");
    std::fs::write(&victim, b"untouched").unwrap();
    let target = advisory.join(ADVISORY_FILE);
    std::os::unix::fs::symlink(&victim, &target).unwrap();

    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap());
    let handle = service
        .register_worktree(Arc::new(Authority { worktree: worktree.clone(), common, advisory }))
        .unwrap();
    let (release, released) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        move |context| {
            released.recv().unwrap();
            context.checkpoint()
        },
    )
    .unwrap();
    let initial = decode_agent_lease_advisory(&std::fs::read(&target).unwrap()).unwrap();
    assert_eq!(service.snapshot().unwrap().len(), 1);
    assert_eq!(initial.worktree_path(), worktree.to_str().unwrap());
    assert_eq!(initial.owner(), OWNER);
    assert_eq!(initial.task_id(), TASK);
    assert_eq!(initial.lease_id(), worker.id().to_hex());
    assert_eq!(initial.status(), AgentLeaseAdvisoryStatus::Active);
    assert_eq!(std::fs::read(&victim).unwrap(), b"untouched");

    let deadline = Instant::now() + OBSERVATION_DEADLINE;
    loop {
        let renewed = decode_agent_lease_advisory(&std::fs::read(&target).unwrap()).unwrap();
        if renewed.expires_at_unix_ms() > initial.expires_at_unix_ms() {
            break;
        }
        assert!(Instant::now() < deadline, "heartbeat did not renew the advisory expiry");
        tokio::time::sleep(OBSERVATION_INTERVAL).await;
    }

    release.send(()).unwrap();
    worker.wait().await.unwrap();
    assert!(!target.exists());
    assert!(service.snapshot().unwrap().is_empty());
}

#[tokio::test]
async fn broken_worker_keeps_the_advisory_until_its_job_stops_then_removes_it() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let target = advisory.join(ADVISORY_FILE);
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap());
    let handle =
        service.register_worktree(Arc::new(Authority { worktree, common, advisory })).unwrap();
    let (release, released) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        move |context| {
            released.recv().unwrap();
            context.checkpoint()
        },
    )
    .unwrap();
    assert_eq!(service.snapshot().unwrap().len(), 1);
    service.break_lease(worker.id()).unwrap();
    assert!(target.is_file());
    assert_eq!(service.snapshot().unwrap().len(), 1);
    release.send(()).unwrap();
    assert!(worker.wait().await.is_err());
    assert!(!target.exists());
    assert!(service.snapshot().unwrap().is_empty());
}

#[tokio::test]
async fn advisory_refresh_failure_does_not_stop_the_job() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap());
    let handle = service
        .register_worktree(Arc::new(Authority { worktree, common, advisory: advisory.clone() }))
        .unwrap();
    let (release, released) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        move |context| {
            released.recv().unwrap();
            context.checkpoint()
        },
    )
    .unwrap();
    let obstacle = advisory.join(format!(".gitvane-lease-{}.tmp", worker.id().to_hex()));
    let target = advisory.join(ADVISORY_FILE);
    let initial = std::fs::read(&target).unwrap();
    std::fs::create_dir(&obstacle).unwrap();
    tokio::time::sleep(HEARTBEAT * 3).await;
    assert_eq!(service.snapshot().unwrap().len(), 1);
    assert!(obstacle.is_dir());
    assert_eq!(std::fs::read(&target).unwrap(), initial);
    std::fs::remove_dir(&obstacle).unwrap();
    release.send(()).unwrap();
    worker.wait().await.unwrap();
    assert!(service.snapshot().unwrap().is_empty());
}

#[tokio::test]
async fn malformed_advisory_is_removed_and_reported_after_job_completion() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let target = advisory.join(ADVISORY_FILE);
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap());
    let handle =
        service.register_worktree(Arc::new(Authority { worktree, common, advisory })).unwrap();
    let (release, released) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: RELEASE_TTL, heartbeat_interval: RELEASE_HEARTBEAT },
        move |context| {
            released.recv().unwrap();
            context.checkpoint()
        },
    )
    .unwrap();
    assert_eq!(service.snapshot().unwrap().len(), 1);
    std::fs::write(&target, b"{malformed").unwrap();
    release.send(()).unwrap();
    let result = worker.wait().await;
    assert!(!target.exists());
    assert!(matches!(
        result,
        Err(WorkerError::Operation(Error::Repo {
            operation: "agent_lease_advisory",
            detail,
            ..
        })) if !detail.is_empty()
    ));
    assert!(service.snapshot().unwrap().is_empty());
}

#[tokio::test]
async fn job_failure_survives_successful_and_failed_advisory_release() {
    let scenarios = [false, true];
    let expected = scenarios.len();
    assert!(expected > 0);
    let mut observed = 0;
    for malformed in scenarios {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().canonicalize().unwrap();
        let common = worktree.join(".git");
        let advisory = common.join("worktrees").join("agent");
        std::fs::create_dir_all(&advisory).unwrap();
        let target = advisory.join(ADVISORY_FILE);
        let service =
            Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap());
        let handle =
            service.register_worktree(Arc::new(Authority { worktree, common, advisory })).unwrap();
        let (release, released) = mpsc::channel();
        let worker = start_owned_worker(
            Arc::clone(&service),
            handle,
            OWNER,
            TASK,
            WorkerTiming { ttl: RELEASE_TTL, heartbeat_interval: RELEASE_HEARTBEAT },
            move |_| {
                released.recv().unwrap();
                Err(WorkerError::Cancelled)
            },
        )
        .unwrap();
        assert_eq!(service.snapshot().unwrap().len(), 1);
        if malformed {
            std::fs::write(&target, b"{malformed").unwrap();
        }
        release.send(()).unwrap();
        let result = worker.wait().await;
        if malformed {
            assert!(matches!(
                result,
                Err(WorkerError::ReleaseFailed { cause, release })
                    if matches!(*cause, WorkerError::Cancelled)
                        && matches!(*release, WorkerError::Operation(Error::Repo {
                            operation: "agent_lease_advisory",
                            ..
                        }))
            ));
        } else {
            assert!(matches!(result, Err(WorkerError::Cancelled)));
        }
        assert!(!target.exists());
        assert!(service.snapshot().unwrap().is_empty());
        observed += 1;
    }
    assert_eq!(observed, expected);
}
