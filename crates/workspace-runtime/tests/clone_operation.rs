#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use shared_errors::{Error, Result};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneJobUpdate,
    CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use workspace_runtime::clone_operation::{CloneJobRegistry, CloneProgressPublisher};

const CLONE_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../git-engine/tests/fixtures/clone-shim.sh");
const FIXTURE_URL: &str = "https://fixture.example.test/srv/repo.git";
const WAIT_DEADLINE: Duration = Duration::from_secs(10);
const JOB_A: &str = "ngg291-job-aaaaa";
const JOB_B: &str = "ngg291-job-bbbbb";
// see NGG-291: below the production retry budget in clone_operation.rs, so
// the mitigation must still deliver the terminal update within it.
const FLAKY_PUBLISH_FAILURES: u32 = 2;
const FLAKY_PUBLISH_REFUSAL: &str = "flaky publisher: simulated terminal publish refusal";
const DUPLICATE_JOB_ID_REFUSAL: &str = "remote clone job id is already active";
const DESTINATION_CONFLICT_REFUSAL: &str = "remote clone destination is already active";

static SHIM_DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
const SHIM_WORKER: &str = "GV_CLONE_SHIM_WORKER";

fn run_with_isolated_shim(test: &str) -> bool {
    if std::env::var(SHIM_WORKER).as_deref() == Ok("1") {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--nocapture", "--test-threads=1"])
        .env(SHIM_WORKER, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    true
}

fn ensure_shim_on_path() {
    let shim_directory = SHIM_DIRECTORY.get_or_init(|| {
        let directory = tempfile::tempdir().unwrap();
        let git_path = directory.path().join("git");
        symlink(CLONE_SHIM, &git_path).unwrap();
        directory
    });
    assert_eq!(fs::read_link(shim_directory.path().join("git")).unwrap(), Path::new(CLONE_SHIM));
    let shim_directory = shim_directory.path().to_str().unwrap();
    let current = std::env::var("PATH").unwrap_or_default();
    if !current.split(':').any(|segment| segment == shim_directory) {
        unsafe { std::env::set_var("PATH", format!("{shim_directory}:{current}")) };
    }
}

fn job_id(value: &str) -> RemoteCloneJobId {
    RemoteCloneJobId::try_from(value.to_owned()).unwrap()
}

fn request(destination: &Path) -> RemoteCloneRequest {
    RemoteCloneRequest::new(
        CloneUrl::try_from(FIXTURE_URL.to_owned()).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap()
}

struct SilentPublisher;

impl CloneProgressPublisher for SilentPublisher {
    fn publish(&self, _job_id: RemoteCloneJobId, _update: CloneJobUpdate) -> Result<()> {
        Ok(())
    }
}

struct FlakyThenOkPublisher {
    remaining_failures: Mutex<u32>,
    finished: Mutex<Option<CloneCompletion>>,
    delivered: Condvar,
}

impl FlakyThenOkPublisher {
    fn new(remaining_failures: u32) -> Self {
        Self {
            remaining_failures: Mutex::new(remaining_failures),
            finished: Mutex::new(None),
            delivered: Condvar::new(),
        }
    }

    fn wait_for_finished(&self) -> CloneCompletion {
        let (guard, outcome) = self
            .delivered
            .wait_timeout_while(self.finished.lock().unwrap(), WAIT_DEADLINE, |value| {
                value.is_none()
            })
            .unwrap();
        assert!(!outcome.timed_out(), "terminal clone update was never delivered");
        guard.clone().unwrap()
    }
}

impl CloneProgressPublisher for FlakyThenOkPublisher {
    fn publish(&self, _job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()> {
        let CloneJobUpdate::Finished(completion) = update else {
            return Ok(());
        };
        let mut remaining = self.remaining_failures.lock().unwrap();
        if *remaining > 0 {
            *remaining -= 1;
            return Err(Error::RemoteTransport { reason: FLAKY_PUBLISH_REFUSAL });
        }
        drop(remaining);
        *self.finished.lock().unwrap() = Some(completion);
        self.delivered.notify_all();
        Ok(())
    }
}

#[test]
fn duplicate_active_job_id_preserves_the_first_job() {
    let root = tempfile::tempdir().unwrap();
    let first_destination = root.path().join("first");
    let second_destination = root.path().join("second");
    let registry = Arc::new(CloneJobRegistry::new());
    let publisher: Arc<dyn CloneProgressPublisher> = Arc::new(SilentPublisher);
    let id = job_id(JOB_A);
    let (started_sender, started_receiver) = mpsc::channel();
    let (release_sender, release_receiver) = mpsc::channel();
    let (cancelled_sender, cancelled_receiver) = mpsc::channel();

    registry
        .start_with_run(
            id.clone(),
            request(&first_destination),
            publisher.clone(),
            move |process, _| {
                let handle = process.cancel_handle();
                started_sender.send(()).unwrap();
                release_receiver.recv_timeout(WAIT_DEADLINE).unwrap();
                cancelled_sender.send(handle.is_cancelled()).unwrap();
                Ok(CloneCompletion::Cancelled)
            },
        )
        .unwrap();
    started_receiver.recv_timeout(WAIT_DEADLINE).unwrap();

    let duplicate =
        registry.start_with_run(id.clone(), request(&second_destination), publisher, |_, _| {
            Ok(CloneCompletion::Cancelled)
        });
    assert!(
        matches!(&duplicate, Err(Error::RemoteTransport { reason }) if *reason == DUPLICATE_JOB_ID_REFUSAL),
        "duplicate active clone job ID was accepted: {duplicate:?}"
    );
    assert_eq!(registry.active_job_count().unwrap(), 1);
    assert!(registry.cancel(&id).unwrap().accepted);
    release_sender.send(()).unwrap();
    assert!(cancelled_receiver.recv_timeout(WAIT_DEADLINE).unwrap());
    registry.cancel_all_and_join().unwrap();
    assert_eq!(registry.active_job_count().unwrap(), 0);
}

fn assert_overlap_refused(first_destination: &Path, second_destination: &Path) {
    let registry = Arc::new(CloneJobRegistry::new());
    let publisher: Arc<dyn CloneProgressPublisher> = Arc::new(SilentPublisher);
    let (started_sender, started_receiver) = mpsc::channel();
    let (release_sender, release_receiver) = mpsc::channel();
    registry
        .start_with_run(
            job_id(JOB_A),
            request(first_destination),
            publisher.clone(),
            move |_, _| {
                started_sender.send(()).unwrap();
                release_receiver.recv_timeout(WAIT_DEADLINE).unwrap();
                Ok(CloneCompletion::Cancelled)
            },
        )
        .unwrap();
    started_receiver.recv_timeout(WAIT_DEADLINE).unwrap();
    let second =
        registry.start_with_run(job_id(JOB_B), request(second_destination), publisher, |_, _| {
            Ok(CloneCompletion::Cancelled)
        });
    assert!(
        matches!(&second, Err(Error::RemoteTransport { reason }) if *reason == DESTINATION_CONFLICT_REFUSAL),
        "overlapping destination was accepted: {second:?}"
    );
    assert_eq!(registry.active_job_count().unwrap(), 1);
    release_sender.send(()).unwrap();
    registry.cancel_all_and_join().unwrap();
    assert_eq!(registry.active_job_count().unwrap(), 0);
}

#[test]
fn overlapping_active_clone_destinations_are_refused_after_normalization() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    let child = parent.join("child");
    let lexical_child = parent.join(".").join("child");
    let alias = root.path().join("alias");
    symlink(root.path(), &alias).unwrap();
    let aliased_child = alias.join("parent").join("child");

    assert_overlap_refused(&parent, &child);
    assert_overlap_refused(&child, &parent);
    assert!(CloneDestination::try_from(lexical_child.to_str().unwrap().to_owned()).is_err());
    assert_overlap_refused(&parent, &aliased_child);
}

#[test]
fn panicked_clone_job_releases_its_registry_entry() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("panicked");
    let registry = Arc::new(CloneJobRegistry::new());
    let publisher: Arc<dyn CloneProgressPublisher> = Arc::new(SilentPublisher);
    let id = job_id(JOB_A);
    let (started, observed) = mpsc::channel();
    registry
        .start_with_run(id.clone(), request(&destination), publisher, move |_, _| {
            started.send(()).unwrap();
            panic!("mock clone job failed");
        })
        .unwrap();
    observed.recv_timeout(WAIT_DEADLINE).unwrap();
    let deadline = Instant::now() + WAIT_DEADLINE;
    while registry.active_job_count().unwrap() != 0 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(registry.active_job_count().unwrap(), 0);
    assert!(!registry.cancel(&id).unwrap().accepted);
}

// see NGG-291
#[test]
fn a_terminal_update_survives_a_bounded_number_of_publish_refusals() {
    if run_with_isolated_shim("a_terminal_update_survives_a_bounded_number_of_publish_refusals") {
        return;
    }
    ensure_shim_on_path();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("mode"), "success").unwrap();
    let destination = root.path().join("dest");
    let registry = Arc::new(CloneJobRegistry::new());
    let publisher = Arc::new(FlakyThenOkPublisher::new(FLAKY_PUBLISH_FAILURES));
    let handle: Arc<dyn CloneProgressPublisher> = publisher.clone();

    registry.start(job_id(JOB_A), request(&destination), handle).unwrap();

    match publisher.wait_for_finished() {
        CloneCompletion::Succeeded { destination: reported, .. } => {
            assert_eq!(reported.as_str(), destination.to_str().unwrap());
        }
        other => panic!("unexpected completion {other:?}"),
    }
}
