#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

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
const DUPLICATE_JOB_ID_REFUSAL: &str = "remote clone job id is already active";
const ID_REUSE_RACE_ATTEMPTS: usize = 128;

static SHIM_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

fn ensure_shim_on_path() {
    let shim_directory = SHIM_DIRECTORY.get_or_init(|| {
        let directory =
            std::env::temp_dir().join(format!("ngg-291-git-shim-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let git_path = directory.join("git");
        symlink(CLONE_SHIM, &git_path).unwrap();
        directory
    });
    assert_eq!(fs::read_link(shim_directory.join("git")).unwrap(), Path::new(CLONE_SHIM));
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

#[derive(Default)]
struct GatedTerminalPublisher {
    entered: Mutex<bool>,
    entered_event: Condvar,
    released: Mutex<bool>,
    release_event: Condvar,
}

impl GatedTerminalPublisher {
    fn wait_for_terminal(&self) {
        let (entered, outcome) = self
            .entered_event
            .wait_timeout_while(self.entered.lock().unwrap(), WAIT_DEADLINE, |entered| !*entered)
            .unwrap();
        assert!(*entered && !outcome.timed_out());
    }

    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.release_event.notify_all();
    }
}

impl CloneProgressPublisher for GatedTerminalPublisher {
    fn publish(&self, _job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()> {
        if let CloneJobUpdate::Finished(_) = update {
            *self.entered.lock().unwrap() = true;
            self.entered_event.notify_all();
            let (released, outcome) = self
                .release_event
                .wait_timeout_while(self.released.lock().unwrap(), WAIT_DEADLINE, |released| {
                    !*released
                })
                .unwrap();
            assert!(*released && !outcome.timed_out());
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

#[test]
fn duplicate_active_job_id_preserves_the_first_job() {
    let root = tempfile::tempdir().unwrap();
    let first_destination = root.path().join("first");
    let second_destination = root.path().join("second");
    let registry = Arc::new(CloneJobRegistry::new());
    let publisher: Arc<dyn CloneProgressPublisher> = Arc::new(RecordingPublisher::default());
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
    assert_eq!(registry.active_job_count(), 1);
    assert!(registry.cancel(&id).unwrap().accepted);
    release_sender.send(()).unwrap();
    assert!(cancelled_receiver.recv_timeout(WAIT_DEADLINE).unwrap());
    registry.cancel_all_and_join();
    assert_eq!(registry.active_job_count(), 0);
}

#[test]
fn finishing_job_cannot_remove_a_reused_id() {
    let root = tempfile::tempdir().unwrap();
    let id = job_id(JOB_A);

    for attempt in 0..ID_REUSE_RACE_ATTEMPTS {
        let registry = Arc::new(CloneJobRegistry::new());
        let first_publisher = Arc::new(GatedTerminalPublisher::default());
        let first_destination = root.path().join(format!("first-{attempt}"));
        let second_destination = root.path().join(format!("second-{attempt}"));
        registry
            .start_with_run(
                id.clone(),
                request(&first_destination),
                first_publisher.clone(),
                |_, _| Ok(CloneCompletion::Cancelled),
            )
            .unwrap();
        first_publisher.wait_for_terminal();

        let (attempted_sender, attempted_receiver) = mpsc::channel();
        let (release_sender, release_receiver) = mpsc::channel();
        let release_receiver = Arc::new(Mutex::new(release_receiver));
        let contender_registry = Arc::clone(&registry);
        let contender_id = id.clone();
        let contender = std::thread::spawn(move || {
            let publisher: Arc<dyn CloneProgressPublisher> =
                Arc::new(RecordingPublisher::default());
            let mut first_attempt = Some(attempted_sender);
            loop {
                let release_receiver = Arc::clone(&release_receiver);
                match contender_registry.start_with_run(
                    contender_id.clone(),
                    request(&second_destination),
                    publisher.clone(),
                    move |_, _| {
                        release_receiver.lock().unwrap().recv_timeout(WAIT_DEADLINE).unwrap();
                        Ok(CloneCompletion::Cancelled)
                    },
                ) {
                    Ok(_) => return,
                    Err(Error::RemoteTransport { reason })
                        if reason == DUPLICATE_JOB_ID_REFUSAL =>
                    {
                        if let Some(sender) = first_attempt.take() {
                            sender.send(()).unwrap();
                        }
                    }
                    Err(error) => panic!("unexpected clone start refusal: {error}"),
                }
            }
        });
        attempted_receiver.recv_timeout(WAIT_DEADLINE).unwrap();
        first_publisher.release();
        contender.join().unwrap();

        let deadline = Instant::now() + WAIT_DEADLINE;
        while Arc::strong_count(&first_publisher) != 1 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(Arc::strong_count(&first_publisher), 1);
        let active_jobs = registry.active_job_count();
        let accepted = registry.cancel(&id).unwrap().accepted;
        release_sender.send(()).unwrap();
        registry.cancel_all_and_join();
        assert_eq!(active_jobs, 1, "reused job was removed on attempt {attempt}");
        assert!(accepted, "reused job was not cancellable on attempt {attempt}");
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
    ensure_shim_on_path();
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
