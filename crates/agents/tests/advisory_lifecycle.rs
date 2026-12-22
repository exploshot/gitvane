#![cfg(unix)]

use agents::{
    AdvisoryPublicationStep, LeaseError, LeaseResult, LeaseService, SystemLeaseClock, WorkerTiming,
    WorktreeAuthority, start_owned_worker,
};
use shared_errors::{Error, WorkerError};
use shared_types::agent_lease::{
    AgentLeaseAdvisory, AgentLeaseAdvisoryStatus, decode_agent_lease_advisory,
    encode_agent_lease_advisory,
};
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const ADVISORY_FILE: &str = "gitvane-lease.json";
const PUBLICATION_LOCK_FILE: &str = "gitvane-lease.lock";
const OWNER_LOCK_FILE: &str = "gitvane-lease.owner.lock";
const OWNER: &str = "AgentQ";
const TASK: &str = "run-284";
const TTL: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_millis(50);
const RELEASE_TTL: Duration = Duration::from_secs(20);
const RELEASE_HEARTBEAT: Duration = Duration::from_secs(10);
const OBSERVATION_DEADLINE: Duration = Duration::from_secs(5);
const OBSERVATION_INTERVAL: Duration = Duration::from_millis(20);
const LOCK_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(8);
const LOCK_TEST_PATH: &str = "GITVANE_ADVISORY_LOCK_TEST_PATH";
const LOCK_READY: &str = "GITVANE_ADVISORY_LOCK_READY";

fn removed_directory_after_temporary_open(step: AdvisoryPublicationStep, orphan: bool) {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    if orphan {
        std::fs::write(advisory.join(ADVISORY_FILE), b"orphan").unwrap();
    }
    let observed = Arc::new(AtomicUsize::new(0));
    let signal = Arc::clone(&observed);
    let removed = advisory.clone();
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    service
        .observe_advisory_publication(Arc::new(move |current| {
            if current == step {
                signal.fetch_add(1, Ordering::SeqCst);
                std::fs::remove_dir_all(&removed)?;
            }
            Ok(())
        }))
        .unwrap();
    let handle = service
        .register_worktree(Arc::new(Authority::new(worktree.clone(), common, advisory)))
        .unwrap();
    let result = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: RELEASE_TTL, heartbeat_interval: RELEASE_HEARTBEAT },
        |_| Ok(()),
    );
    assert!(matches!(
        result,
        Err(WorkerError::Operation(Error::RepositoryPathUnavailable { path })) if path == worktree
    ));
    assert_eq!(observed.load(Ordering::SeqCst), 1);
    assert!(service.snapshot().unwrap().is_empty());
}

#[test]
fn removed_directory_after_temporary_open_maps_rename_to_path_unavailable() {
    removed_directory_after_temporary_open(AdvisoryPublicationStep::Rename, true);
}

struct Authority {
    worktree: PathBuf,
    common: PathBuf,
    advisory: PathBuf,
    directory: std::fs::File,
}
impl Authority {
    fn new(worktree: PathBuf, common: PathBuf, advisory: PathBuf) -> Self {
        let directory = std::fs::File::open(&advisory).unwrap();
        Self { worktree, common, advisory, directory }
    }
}
impl WorktreeAuthority for Authority {
    fn canonical_path(&self) -> &Path {
        &self.worktree
    }
    fn common_repository_path(&self) -> &Path {
        &self.common
    }
    fn advisory_directory(&self) -> Option<&std::fs::File> {
        Some(&self.directory)
    }
    fn validate(&self) -> LeaseResult<()> {
        if self.worktree.is_dir() && self.advisory.is_dir() {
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

#[tokio::test]
async fn owned_worker_publishes_renews_and_cleans_its_advisory_after_join() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let target = advisory.join(ADVISORY_FILE);
    let owner_lock_path = advisory.join(OWNER_LOCK_FILE);

    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle = service
        .register_worktree(Arc::new(Authority::new(worktree.clone(), common, advisory)))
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
    assert_eq!(std::fs::read(&owner_lock_path).unwrap(), worker.id().to_hex().as_bytes());
    assert_eq!(initial.status(), AgentLeaseAdvisoryStatus::Active);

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
async fn restarted_worker_replaces_an_orphaned_advisory_before_expiry() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let target = advisory.join(ADVISORY_FILE);
    let foreign = AgentLeaseAdvisory::new(
        worktree.to_str().unwrap().to_owned(),
        OWNER.to_owned(),
        TASK.to_owned(),
        "ffffffffffffffffffffffffffffffff".to_owned(),
        u64::MAX,
        AgentLeaseAdvisoryStatus::Active,
    )
    .unwrap();
    let bytes = encode_agent_lease_advisory(&foreign).unwrap();
    std::fs::write(&target, &bytes).unwrap();
    std::fs::write(advisory.join(OWNER_LOCK_FILE), b"").unwrap();
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle =
        service.register_worktree(Arc::new(Authority::new(worktree, common, advisory))).unwrap();
    let (release, released) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        move |_| {
            released.recv().unwrap();
            Ok(())
        },
    )
    .unwrap();
    let current = decode_agent_lease_advisory(&std::fs::read(&target).unwrap()).unwrap();
    assert_eq!(current.lease_id(), worker.id().to_hex());
    assert_ne!(std::fs::read(&target).unwrap(), bytes);
    release.send(()).unwrap();
    worker.wait().await.unwrap();
    assert!(!target.exists());
    assert!(service.snapshot().unwrap().is_empty());
}

#[tokio::test]
async fn live_publisher_refuses_another_daemon_for_the_same_worktree() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let target = advisory.join(ADVISORY_FILE);
    let first_service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let first_handle = first_service
        .register_worktree(Arc::new(Authority::new(
            worktree.clone(),
            common.clone(),
            advisory.clone(),
        )))
        .unwrap();
    let (release, released) = mpsc::channel();
    let first = start_owned_worker(
        Arc::clone(&first_service),
        first_handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: RELEASE_TTL, heartbeat_interval: RELEASE_HEARTBEAT },
        move |_| {
            released.recv().unwrap();
            Ok(())
        },
    )
    .unwrap();
    let original = std::fs::read(&target).unwrap();
    let second_service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let second_handle = second_service
        .register_worktree(Arc::new(Authority::new(worktree, common, advisory)))
        .unwrap();
    let lease_ids = |service: &LeaseService| {
        service.snapshot().unwrap().into_iter().map(|lease| lease.lease_id).collect::<Vec<_>>()
    };
    let before_refusal = lease_ids(&second_service);
    assert_eq!(before_refusal, lease_ids(&first_service));
    assert!(!before_refusal.is_empty());
    let second = start_owned_worker(
        Arc::clone(&second_service),
        second_handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: RELEASE_TTL, heartbeat_interval: RELEASE_HEARTBEAT },
        |_| Ok(()),
    );
    assert!(second.is_err());
    assert_eq!(std::fs::read(&target).unwrap(), original);
    assert_eq!(lease_ids(&second_service), before_refusal);
    release.send(()).unwrap();
    first.wait().await.unwrap();
}

#[test]
fn publication_does_not_replace_a_symlink() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let victim = root.path().join("victim");
    std::fs::write(&victim, b"untouched").unwrap();
    let target = advisory.join(ADVISORY_FILE);
    std::os::unix::fs::symlink(&victim, &target).unwrap();
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle =
        service.register_worktree(Arc::new(Authority::new(worktree, common, advisory))).unwrap();
    let result = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        |_| Ok(()),
    );
    assert!(result.is_err());
    assert_eq!(std::fs::read_link(&target).unwrap(), victim);
    assert_eq!(std::fs::read(&victim).unwrap(), b"untouched");
}

#[tokio::test]
async fn release_preserves_a_foreign_advisory_replacing_its_own() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let target = advisory.join(ADVISORY_FILE);
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle = service
        .register_worktree(Arc::new(Authority::new(worktree.clone(), common, advisory)))
        .unwrap();
    let (release, released) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: RELEASE_TTL, heartbeat_interval: RELEASE_HEARTBEAT },
        move |_| {
            released.recv().unwrap();
            Ok(())
        },
    )
    .unwrap();
    assert!(root.path().join(".git/worktrees/agent/gitvane-lease.lock").is_file());
    let foreign = AgentLeaseAdvisory::new(
        worktree.to_str().unwrap().to_owned(),
        OWNER.to_owned(),
        TASK.to_owned(),
        "ffffffffffffffffffffffffffffffff".to_owned(),
        u64::MAX,
        AgentLeaseAdvisoryStatus::Active,
    )
    .unwrap();
    let bytes = encode_agent_lease_advisory(&foreign).unwrap();
    std::fs::write(&target, &bytes).unwrap();
    release.send(()).unwrap();
    assert!(worker.wait().await.is_err());
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    assert!(service.snapshot().unwrap().is_empty());
}

#[test]
#[ignore]
fn advisory_lock_holder() {
    let path = std::env::var_os(LOCK_TEST_PATH).unwrap();
    let file = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive).unwrap();
    println!("{LOCK_READY}");
    std::io::stdout().flush().unwrap();
    let mut release = [0_u8];
    std::io::stdin().read_exact(&mut release).unwrap();
}

#[tokio::test]
async fn advisory_lock_timeout_bounds_refresh_and_release() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let target = advisory.join(ADVISORY_FILE);
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle = service
        .register_worktree(Arc::new(Authority::new(worktree, common, advisory.clone())))
        .unwrap();
    let (release, released) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        move |_| {
            released.recv().unwrap();
            Ok(())
        },
    )
    .unwrap();
    let lock_path = advisory.join(PUBLICATION_LOCK_FILE);
    std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(&lock_path).unwrap();
    let mut holder = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "advisory_lock_holder", "--nocapture"])
        .env(LOCK_TEST_PATH, &lock_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = std::io::BufReader::new(holder.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert!(output.read_line(&mut line).unwrap() > 0);
        if line.contains(LOCK_READY) {
            break;
        }
    }
    tokio::time::sleep(HEARTBEAT * 3).await;
    release.send(()).unwrap();
    let result = tokio::time::timeout(LOCK_OBSERVATION_TIMEOUT, worker.wait()).await.unwrap();
    assert!(target.is_file());
    holder.stdin.as_mut().unwrap().write_all(b"x").unwrap();
    assert!(holder.wait().unwrap().success());
    assert!(matches!(
        result,
        Err(WorkerError::ReleaseFailed { cause, release })
            if matches!(*cause, WorkerError::AdvisoryLockTimedOut)
                && matches!(*release, WorkerError::AdvisoryLockTimedOut)
    ));
    assert!(target.is_file());
}

#[tokio::test]
async fn broken_worker_keeps_the_advisory_until_its_job_stops_then_removes_it() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().canonicalize().unwrap();
    let common = worktree.join(".git");
    let advisory = common.join("worktrees").join("agent");
    std::fs::create_dir_all(&advisory).unwrap();
    let target = advisory.join(ADVISORY_FILE);
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle =
        service.register_worktree(Arc::new(Authority::new(worktree, common, advisory))).unwrap();
    let (release, released) = mpsc::channel();
    let (start, started) = mpsc::channel();
    let worker = start_owned_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        move |context| {
            start.send(()).unwrap();
            released.recv().unwrap();
            context.checkpoint()
        },
    )
    .unwrap();
    started.recv().unwrap();
    assert_eq!(service.snapshot().unwrap().len(), 1);
    service.break_lease(worker.id()).unwrap();
    assert!(target.is_file());
    assert_eq!(service.snapshot().unwrap().len(), 1);
    release.send(()).unwrap();
    assert!(worker.wait().await.is_err());
    assert!(!target.exists());
    assert!(service.snapshot().unwrap().is_empty());
}
