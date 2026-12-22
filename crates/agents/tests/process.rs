use agents::{
    ContainedFuture, ContainedWorkerBackend, ContainedWorkerSession, DirectoryIdentity, GuestTask,
    LeaseError, LeaseResult, LeaseService, MAX_WORKER_PROCESS_STOP_WINDOW,
    MIN_WORKER_OUTPUT_UPDATES, SystemLeaseClock, WorkerAdmission, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile, WorkerStartChecks, WorkerTiming, WorktreeAuthority,
    WorktreeHandle, start_owned_contained_worker, start_owned_process_with_start_check,
};
use shared_errors::{
    AgentRunError, Error, InvalidRequestSite, MicroVmRefusal, MicroVmSessionId, MicroVmStage,
    WorkerError, WorkerResult,
};
use shared_types::microvm::{GuestExit, SessionEvent, TeardownReport};
use shared_types::remote_workers::WorkerOutcome;
use std::ffi::OsString;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use tokio::sync::Notify;

const WAIT: Duration = Duration::from_secs(20);
const TTL: Duration = Duration::from_secs(20);
const HEARTBEAT: Duration = Duration::from_millis(5);
const RUNTIME: Duration = Duration::from_secs(60);
const GRACE: Duration = Duration::from_millis(400);
const DRAIN: Duration = Duration::from_secs(10);
const UPDATES: usize = 64;
const SHELL: &str = "/bin/sh";
const SEARCH_PATH: &str = "/usr/bin:/bin";
const ESCAPED_SESSION_ID: &str = "cccccccccccccccccccccccccccccccc";
const ESCAPED_DESCENDANT_PROGRAM: &str = "/bin/sleep";
const ESCAPED_DESCENDANT_SECONDS: &str = "30";

fn escaped_session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(ESCAPED_SESSION_ID.to_owned()).expect("session id")
}

fn escaped_report() -> TeardownReport {
    TeardownReport {
        session_id: escaped_session_id(),
        scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    }
}

struct EscapedBackend {
    gate: Arc<Notify>,
    stopping: Arc<AtomicBool>,
    child: Arc<Mutex<Child>>,
}

struct EscapedSession {
    gate: Arc<Notify>,
    stopping: Arc<AtomicBool>,
    child: Arc<Mutex<Child>>,
}

impl ContainedWorkerSession for EscapedSession {
    fn session_id(&self) -> MicroVmSessionId {
        escaped_session_id()
    }

    fn acknowledge(&mut self, _task: &GuestTask) -> ContainedFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async {
            Ok(Some(SessionEvent::Exited { sequence: 1, outcome: GuestExit::Code { code: 0 } }))
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stopping.store(true, Ordering::Release);
        let gate = Arc::clone(&self.gate);
        let child = Arc::clone(&self.child);
        Box::pin(async move {
            gate.notified().await;
            let mut child = child.lock().expect("child lock");
            child.kill().expect("kill child");
            child.wait().expect("reap child");
            Ok(escaped_report())
        })
    }
}

impl ContainedWorkerBackend for EscapedBackend {
    fn preflight(&self, _task: &GuestTask) -> WorkerResult<()> {
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(escaped_session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        let session = EscapedSession {
            gate: Arc::clone(&self.gate),
            stopping: Arc::clone(&self.stopping),
            child: Arc::clone(&self.child),
        };
        Box::pin(async move { Ok(Box::new(session) as Box<dyn ContainedWorkerSession>) })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(escaped_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}

struct Authority(PathBuf, Option<std::fs::File>);
impl WorktreeAuthority for Authority {
    fn canonical_path(&self) -> &Path {
        &self.0
    }
    fn common_repository_path(&self) -> &Path {
        &self.0
    }
    fn advisory_directory(&self) -> Option<&std::fs::File> {
        self.1.as_ref()
    }
    fn validate(&self) -> LeaseResult<()> {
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

struct Fixture {
    _root: tempfile::TempDir,
    authority: Arc<Authority>,
    service: Arc<LeaseService>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let authority = Arc::new(Authority(root.path().canonicalize().unwrap(), None));
        let clock = Arc::new(SystemLeaseClock);
        let service = Arc::new(LeaseService::new(1, clock).unwrap());
        Self { _root: root, authority, service }
    }
    fn worktree(&self) -> WorktreeHandle {
        self.service.register_worktree(self.authority.clone()).unwrap()
    }
    fn occupied(&self) -> bool {
        matches!(
            self.service.reserve_repository(&self.worktree()),
            Err(LeaseError::OccupiedByAgent { .. })
        )
    }
    fn released(&self) -> bool {
        self.service.snapshot().unwrap().is_empty()
            && self.service.reserve_repository(&self.worktree()).is_ok()
    }
}

fn shell(script: &str) -> WorkerProcessProfile {
    WorkerProcessProfile::new(
        PathBuf::from(SHELL),
        vec![OsString::from("-c"), OsString::from(script)],
        vec![(OsString::from("PATH"), OsString::from(SEARCH_PATH))],
    )
    .unwrap()
}

fn limits() -> WorkerProcessLimits {
    WorkerProcessLimits {
        max_runtime: RUNTIME,
        termination_grace: GRACE,
        drain_deadline: DRAIN,
        output_updates: UPDATES,
    }
}

#[tokio::test]
async fn host_setsid_escape_does_not_release_permit() {
    let fixture = Fixture::new();
    let mut command = Command::new(ESCAPED_DESCENDANT_PROGRAM);
    command.arg(ESCAPED_DESCENDANT_SECONDS);
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
        });
    }
    let child = Arc::new(Mutex::new(command.spawn().expect("setsid descendant")));
    let gate = Arc::new(Notify::new());
    let stopping = Arc::new(AtomicBool::new(false));
    let backend: Arc<dyn ContainedWorkerBackend> = Arc::new(EscapedBackend {
        gate: Arc::clone(&gate),
        stopping: Arc::clone(&stopping),
        child: Arc::clone(&child),
    });
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(shell("exit 0")),
        input: None,
        limits: limits(),
    })
    .expect("guest task");
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&fixture.service),
        fixture.worktree(),
        "fixture-owner",
        "setsid-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        task,
        backend,
    )
    .expect("contained worker");
    tokio::time::timeout(WAIT, async {
        while !stopping.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stop entered");
    assert!(fixture.occupied());
    assert!(child.lock().expect("child lock").try_wait().expect("probe").is_none());
    gate.notify_one();
    assert_eq!(
        worker.wait().await.outcome.expect("worker wait"),
        WorkerOutcome::Exited { code: 0 }
    );
    assert!(fixture.released());
}

#[test]
fn invalid_profile_or_limits_never_acquire_the_lease() {
    let fixture = Fixture::new();
    let profiles = [
        WorkerProcessProfile::new(PathBuf::from("sh"), Vec::new(), Vec::new()),
        WorkerProcessProfile::new(PathBuf::from("/bin/../bin/sh"), Vec::new(), Vec::new()),
        WorkerProcessProfile::new(
            PathBuf::from(SHELL),
            Vec::new(),
            vec![(OsString::from("A=B"), OsString::from("value"))],
        ),
    ];
    let offered = profiles.len();
    let rejected = profiles
        .into_iter()
        .filter(|profile| {
            matches!(
                profile,
                Err(WorkerError::Operation(Error::AgentRun {
                    reason: AgentRunError::InvalidRequest {
                        site: InvalidRequestSite::WorkerProfileInvalid
                    }
                }))
            )
        })
        .count();
    assert!(rejected > 0);
    assert_eq!(rejected, offered);
    let refused = [
        WorkerProcessLimits { output_updates: MIN_WORKER_OUTPUT_UPDATES - 1, ..limits() },
        WorkerProcessLimits { drain_deadline: Duration::ZERO, ..limits() },
        WorkerProcessLimits {
            termination_grace: MAX_WORKER_PROCESS_STOP_WINDOW + GRACE,
            ..limits()
        },
        WorkerProcessLimits { max_runtime: Duration::ZERO, ..limits() },
    ];
    let offered = refused.len();
    let rejected = refused
        .into_iter()
        .map(|limits| {
            GuestTask::new(WorkerProcessLaunch {
                profile: Arc::new(shell("exit 0")),
                input: None,
                limits,
            })
        })
        .filter(|result| {
            matches!(
                result,
                Err(WorkerError::Operation(Error::AgentRun {
                    reason: AgentRunError::InvalidRequest {
                        site: InvalidRequestSite::WorkerLimitsInvalid
                    }
                }))
            )
        })
        .count();
    assert!(rejected > 0);
    assert_eq!(rejected, offered);
    assert!(fixture.service.snapshot().unwrap().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn legacy_boottime_identity_is_unproven_not_dead() {
    let current = agents::current_process_identity_json().expect("current identity");
    let mut identity: serde_json::Value = serde_json::from_str(&current).expect("identity json");
    identity["boot_id"] = serde_json::json!("1700000000:123456");
    let legacy = identity.to_string();
    assert!(agents::process_identity_live_json(&legacy).is_err());
}

#[test]
fn direct_process_launch_refuses_insufficient_isolation_without_acquiring_lease() {
    let fixture = Fixture::new();
    let result = start_owned_process_with_start_check(
        WorkerAdmission {
            service: Arc::clone(&fixture.service),
            worktree: fixture.worktree(),
            owner: "owner".to_owned(),
            task: "task".to_owned(),
            timing: WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        },
        WorkerProcessLaunch { profile: Arc::new(shell("exit 0")), input: None, limits: limits() },
        WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
    );
    assert!(matches!(
        result,
        Err(WorkerError::Operation(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation,
        }))
    ));
    assert!(fixture.released());
}

struct SwapBackAuthority {
    path: PathBuf,
    expected: DirectoryIdentity,
    registration_armed: AtomicBool,
    entered: mpsc::Sender<()>,
    inspect: Mutex<mpsc::Receiver<()>>,
    checked: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl WorktreeAuthority for SwapBackAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }
    fn common_repository_path(&self) -> &Path {
        &self.path
    }
    fn validate(&self) -> LeaseResult<()> {
        Ok(())
    }
    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if self.registration_armed.swap(false, Ordering::AcqRel) {
            self.entered.send(()).unwrap();
            self.inspect.lock().unwrap().recv().unwrap();
            let identity = DirectoryIdentity::from_metadata(
                &directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?,
            );
            self.checked.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
            if identity != self.expected {
                return Err(agents::LeaseError::AuthorityRefused);
            }
        }
        Ok(())
    }
}

struct SwapBackGate {
    authority: Arc<SwapBackAuthority>,
    entered: mpsc::Receiver<()>,
    inspect: mpsc::Sender<()>,
    checked: mpsc::Receiver<()>,
    release: mpsc::Sender<()>,
}

fn swap_back_gate_with_registration(path: PathBuf, registration_armed: bool) -> SwapBackGate {
    let (entered_sender, entered) = mpsc::channel();
    let (inspect, inspect_receiver) = mpsc::channel();
    let (checked_sender, checked) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel();
    let expected = DirectoryIdentity::from_metadata(&fs::symlink_metadata(&path).unwrap());
    SwapBackGate {
        authority: Arc::new(SwapBackAuthority {
            path,
            expected,
            registration_armed: AtomicBool::new(registration_armed),
            entered: entered_sender,
            inspect: Mutex::new(inspect_receiver),
            checked: checked_sender,
            release: Mutex::new(release_receiver),
        }),
        entered,
        inspect,
        checked,
        release,
    }
}

#[test]
fn registration_refuses_directory_swapped_during_fd_validation() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("worktree");
    let moved = root.path().join("moved");
    let active_checkout = root.path().join("active-checkout");
    fs::create_dir(&worktree).unwrap();
    fs::create_dir(&active_checkout).unwrap();
    let gate = swap_back_gate_with_registration(worktree.canonicalize().unwrap(), true);
    let service = LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap();
    fs::rename(&worktree, &moved).unwrap();
    fs::rename(&active_checkout, &worktree).unwrap();
    let authority = gate.authority.clone();
    let registration = std::thread::spawn(move || service.register_worktree(authority));
    gate.entered.recv_timeout(WAIT).unwrap();
    fs::rename(&worktree, &active_checkout).unwrap();
    fs::rename(&moved, &worktree).unwrap();
    gate.inspect.send(()).unwrap();
    gate.checked.recv_timeout(WAIT).unwrap();
    gate.release.send(()).unwrap();
    assert!(matches!(registration.join().unwrap(), Err(LeaseError::AuthorityRefused)));
}
