#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use shared_errors::{Error, Result};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneFailure,
    CloneJobUpdate, CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use workspace_runtime::clone_operation::{CloneJobRegistry, CloneProgressPublisher};

const CLONE_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../git-engine/tests/fixtures/clone-shim.sh");
const FIXTURE_URL: &str = "ssh://fixture.example.test/srv/repo.git";
const WAIT_DEADLINE: Duration = Duration::from_secs(10);
const JOB_A: &str = "ngg291-job-aaaaa";
const JOB_B: &str = "ngg291-job-bbbbb";
const JOB_C: &str = "ngg291-job-ccccc";
// see NGG-291: below the production retry budget in clone_operation.rs, so
// the mitigation must still deliver the terminal update within it.
const FLAKY_PUBLISH_FAILURES: u32 = 2;
const FLAKY_PUBLISH_REFUSAL: &str = "flaky publisher: simulated terminal publish refusal";

static SHIM_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

fn ensure_shim_on_path() {
    let shim_directory = SHIM_DIRECTORY.get_or_init(|| {
        let directory =
            std::env::temp_dir().join(format!("ngg-291-git-shim-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let git_path = directory.join("git");
        fs::copy(CLONE_SHIM, &git_path).unwrap();
        let mut permissions = fs::metadata(&git_path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&git_path, permissions).unwrap();
        directory
    });
    let shim_directory = shim_directory.to_str().unwrap();
    let current = std::env::var("PATH").unwrap_or_default();
    if !current.split(':').any(|segment| segment == shim_directory) {
        std::env::set_var("PATH", format!("{shim_directory}:{current}"));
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

#[derive(Default)]
struct RecordingPublisher {
    finished: Mutex<Option<CloneCompletion>>,
    delivered: Condvar,
}

impl RecordingPublisher {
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

impl CloneProgressPublisher for RecordingPublisher {
    fn publish(&self, _job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()> {
        if let CloneJobUpdate::Finished(completion) = update {
            *self.finished.lock().unwrap() = Some(completion);
            self.delivered.notify_all();
        }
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

// see NGG-291
#[test]
fn start_refuses_a_destination_already_claimed_by_an_active_job() {
    ensure_shim_on_path();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("mode"), "stall").unwrap();
    let destination = root.path().join("dest");
    let registry = Arc::new(CloneJobRegistry::new());
    let publisher: Arc<dyn CloneProgressPublisher> = Arc::new(RecordingPublisher::default());

    registry.start(job_id(JOB_A), request(&destination), publisher.clone()).unwrap();
    let error = registry.start(job_id(JOB_B), request(&destination), publisher).unwrap_err();
    assert!(error.to_string().contains("already active"), "{error}");

    registry.cancel_all();
}

// see NGG-291
#[test]
fn a_destination_whose_parent_is_missing_at_runtime_is_reported_as_destination_refused() {
    let missing_parent = std::env::temp_dir()
        .join(format!("ngg-291-missing-parent-{}", std::process::id()))
        .join("nested")
        .join("dest");
    let registry = Arc::new(CloneJobRegistry::new());
    let publisher = Arc::new(RecordingPublisher::default());
    let handle: Arc<dyn CloneProgressPublisher> = publisher.clone();

    registry.start(job_id(JOB_C), request(&missing_parent), handle).unwrap();

    match publisher.wait_for_finished() {
        CloneCompletion::Failed { failure, .. } => {
            assert_eq!(failure, CloneFailure::DestinationRefused);
        }
        other => panic!("unexpected completion {other:?}"),
    }
}

// see NGG-291
#[test]
fn a_terminal_update_survives_a_bounded_number_of_publish_refusals() {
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
