use agents::{
    ContainedFuture, ContainedWorkerBackend, ContainedWorkerSession, DirectoryIdentity, GuestTask,
    LeaseClock, LeaseError, LeaseResult, LeaseService, MAX_WORKER_PROCESS_STOP_WINDOW,
    MIN_WORKER_OUTPUT_UPDATES, OwnedProcess, SystemLeaseClock, WORKER_PROCESS_OUTPUT_OPERATION,
    WORKER_PROCESS_RUNTIME_OPERATION, WorkerAdmission, WorkerOutputReceiver, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile, WorkerStartChecks, WorkerTiming, WorktreeAuthority,
    WorktreeHandle, start_owned_contained_worker, start_owned_contained_worker_with_start_check,
    start_owned_process, start_owned_process_with_recorder_for_test,
    start_owned_process_with_start_check,
};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, kill_process_group, test_kill_process,
    test_kill_process_group, waitid,
};
use shared_errors::{
    AgentRunError, Error, InvalidRequestSite, MicroVmSessionId, WorkerError, WorkerResult,
};
use shared_types::microvm::{GuestExit, SessionEvent, TeardownReport};
use shared_types::remote_workers::{
    MAX_WORKER_TASK_INPUT_BYTES, WorkerOutcome, WorkerOutputUpdate, WorkerStream, WorkerTaskInput,
};
use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, oneshot};

const WAIT: Duration = Duration::from_secs(20);
const TTL: Duration = Duration::from_secs(20);
const HEARTBEAT: Duration = Duration::from_millis(5);
const ADVISORY_HEARTBEAT: Duration = Duration::from_secs(10);
const RUNTIME: Duration = Duration::from_secs(60);
const SHORT_RUNTIME: Duration = Duration::from_millis(200);
const GRACE: Duration = Duration::from_millis(400);
const TERM_IGNORED_GRACE: Duration = Duration::from_millis(1500);
const GRACE_PROBE: Duration = Duration::from_millis(300);
const DRAIN: Duration = Duration::from_secs(10);
const UPDATES: usize = 64;
const FLOOD_BYTES: usize = 1024 * 1024;
const NONZERO_EXIT: u8 = 7;
const SUCCESS_EXIT: u8 = 0;
const SHELL: &str = "/bin/sh";
const MISSING_EXECUTABLE: &str = "/nonexistent/gitvane-worker-fixture";
const SEARCH_PATH: &str = "/usr/bin:/bin";
const INPUT: &str = "fixture task input\n";
const BUFFERED_INPUT_EXIT: &str =
    "perl -MIO::Select -e 'IO::Select->new(\\*STDIN)->can_read; close STDIN; exit 0'";
const RELEASE_FILE: &str = "release";
const ADVISORY_FILE: &str = "gitvane-lease.json";
const STDERR_TEXT: &str = "diagnostic";
const LAUNCH_MARKER: &str = "launched";
const REGISTER_AND_ACQUIRE_VALIDATIONS: usize = 2;
const PROBE_WAIT: Duration = Duration::from_secs(8);
const DESTRUCTOR_WAIT: Duration = Duration::from_secs(1);
const SHORT_DRAIN: Duration = Duration::from_millis(100);
const MONITOR_THREAD: &str = "gitvane-worker-process";
const PANIC_TRIGGER: &str = "monitor-panic-trigger";
const PANIC_RELEASE: &str = "monitor-panic-release";
const PANIC_POLL_SECONDS: &str = "0.01";
const FILE_DESCRIPTOR_DIRECTORY: &str = "/dev/fd";
const UNRELATED_PROCESS_SCRIPT: &str = "exec sleep 10";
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

enum StartupGate {
    SessionId { entered: mpsc::Sender<()>, release: Mutex<mpsc::Receiver<()>> },
    Start { entered: Mutex<Option<oneshot::Sender<()>>>, release: Arc<Notify>, fail: bool },
    Open,
}

struct StartupBackend {
    gate: StartupGate,
    starts: AtomicUsize,
    stops: Arc<AtomicUsize>,
    acknowledgements: Arc<AtomicUsize>,
}

struct StartupSession {
    stops: Arc<AtomicUsize>,
    acknowledgements: Arc<AtomicUsize>,
}

impl ContainedWorkerSession for StartupSession {
    fn session_id(&self) -> MicroVmSessionId {
        escaped_session_id()
    }

    fn acknowledge(&mut self, _task: &GuestTask) -> ContainedFuture<'_, ()> {
        self.acknowledgements.fetch_add(1, Ordering::AcqRel);
        Box::pin(async { Ok(()) })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async { std::future::pending().await })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stops.fetch_add(1, Ordering::AcqRel);
        Box::pin(async { Ok(escaped_report()) })
    }
}

impl ContainedWorkerBackend for StartupBackend {
    fn preflight(&self, _task: &GuestTask) -> WorkerResult<()> {
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        if let StartupGate::SessionId { entered, release } = &self.gate {
            entered.send(()).expect("session id entered");
            release.lock().expect("session id gate").recv().expect("session id released");
        }
        Ok(escaped_session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        self.starts.fetch_add(1, Ordering::AcqRel);
        let session = StartupSession {
            stops: Arc::clone(&self.stops),
            acknowledgements: Arc::clone(&self.acknowledgements),
        };
        match &self.gate {
            StartupGate::Start { entered, release, fail } => {
                entered
                    .lock()
                    .expect("start gate")
                    .take()
                    .expect("start entered")
                    .send(())
                    .expect("start observed");
                let release = Arc::clone(release);
                let fail = *fail;
                Box::pin(async move {
                    release.notified().await;
                    if fail {
                        Err(Error::MicroVmRefused {
                            stage: shared_errors::MicroVmStage::Boot,
                            reason: shared_errors::MicroVmRefusal::InsufficientIsolation,
                        })
                    } else {
                        Ok(Box::new(session) as Box<dyn ContainedWorkerSession>)
                    }
                })
            }
            StartupGate::SessionId { .. } | StartupGate::Open => {
                Box::pin(async move { Ok(Box::new(session) as Box<dyn ContainedWorkerSession>) })
            }
        }
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        self.stops.fetch_add(1, Ordering::AcqRel);
        Box::pin(async { Ok(escaped_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}

fn startup_task() -> GuestTask {
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(shell("exit 0")),
        input: None,
        limits: limits(),
    })
    .expect("startup task")
}

fn startup_backend(gate: StartupGate) -> Arc<StartupBackend> {
    Arc::new(StartupBackend {
        gate,
        starts: AtomicUsize::new(0),
        stops: Arc::new(AtomicUsize::new(0)),
        acknowledgements: Arc::new(AtomicUsize::new(0)),
    })
}

struct ResidueBackend {
    code: u8,
    exits: Arc<AtomicUsize>,
}

struct ResidueSession {
    code: u8,
    exits: Arc<AtomicUsize>,
}

fn vm_residue() -> Vec<shared_errors::TeardownResidue> {
    vec![shared_errors::TeardownResidue {
        kind: shared_errors::microvm::ResidueKind::VmProcess,
        identifier: ESCAPED_SESSION_ID.to_owned(),
    }]
}

impl ContainedWorkerSession for ResidueSession {
    fn session_id(&self) -> MicroVmSessionId {
        escaped_session_id()
    }

    fn acknowledge(&mut self, _task: &GuestTask) -> ContainedFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        self.exits.fetch_add(1, Ordering::AcqRel);
        let code = i32::from(self.code);
        Box::pin(async move {
            Ok(Some(SessionEvent::Exited { sequence: 1, outcome: GuestExit::Code { code } }))
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async {
            Err(Error::MicroVmTeardown { session_id: escaped_session_id(), residue: vm_residue() })
        })
    }
}

impl ContainedWorkerBackend for ResidueBackend {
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
        let session = ResidueSession { code: self.code, exits: Arc::clone(&self.exits) };
        Box::pin(async move { Ok(Box::new(session) as Box<dyn ContainedWorkerSession>) })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(escaped_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}

async fn assert_exit_survives_teardown_residue(code: u8) {
    let fixture = Fixture::new();
    let exits = Arc::new(AtomicUsize::new(0));
    let (worker, mut output) = start_owned_contained_worker(
        Arc::clone(&fixture.service),
        fixture.worktree(),
        "fixture-owner",
        "exit-with-residue",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        startup_task(),
        Arc::new(ResidueBackend { code, exits: Arc::clone(&exits) }),
    )
    .expect("contained worker");
    let completion = tokio::time::timeout(WAIT, worker.wait()).await.expect("worker completion");
    assert_eq!(exits.load(Ordering::Acquire), 1);
    assert!(!completion.teardown_confirmed);
    let error = completion.outcome.expect_err("typed teardown refusal");
    assert_eq!(error.outcome, Some(WorkerOutcome::Exited { code }));
    let WorkerError::Operation(Error::MicroVmTeardown { session_id, residue }) = *error.error
    else {
        panic!("expected teardown refusal");
    };
    assert_eq!(session_id, escaped_session_id());
    assert_eq!(residue.len(), 1);
    assert_eq!(residue, vm_residue());
    assert!(tokio::time::timeout(WAIT, output.recv()).await.expect("output closed").is_none());
    assert_eq!(fixture.service.snapshot().expect("retained lease").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn contained_success_exit_survives_teardown_residue() {
    assert_exit_survives_teardown_residue(SUCCESS_EXIT).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn contained_failure_exit_survives_teardown_residue() {
    assert_exit_survives_teardown_residue(NONZERO_EXIT).await;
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
    root: tempfile::TempDir,
    authority: Arc<Authority>,
    service: Arc<LeaseService>,
}

struct AdjustableClock(AtomicU64);
impl LeaseClock for AdjustableClock {
    fn now(&self) -> agents::LeaseResult<Duration> {
        Ok(Duration::from_secs(self.0.load(Ordering::Acquire)))
    }
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let authority = Arc::new(Authority(root.path().canonicalize().unwrap(), None));
        let clock = Arc::new(SystemLeaseClock);
        let service = Arc::new(LeaseService::new(1, clock).unwrap());
        Self { root, authority, service }
    }
    fn worktree(&self) -> WorktreeHandle {
        self.service.register_worktree(self.authority.clone()).unwrap()
    }
    fn launch(
        &self,
        profile: WorkerProcessProfile,
        input: Option<&str>,
        limits: WorkerProcessLimits,
    ) -> WorkerResult<(OwnedProcess, WorkerOutputReceiver)> {
        start_owned_process(
            self.service.clone(),
            self.worktree(),
            "fixture-owner",
            "process-task",
            WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
            WorkerProcessLaunch {
                profile: Arc::new(profile),
                input: input.map(|value| WorkerTaskInput::try_from(value.to_owned()).unwrap()),
                limits,
            },
        )
    }
    fn start(
        &self,
        script: &str,
        limits: WorkerProcessLimits,
    ) -> (OwnedProcess, WorkerOutputReceiver) {
        self.launch(shell(script), None, limits).unwrap()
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

#[test]
fn cancelled_start_check_after_advisory_publication_prevents_process_spawn() {
    let fixture = Fixture::new();
    let directory = File::open(fixture.root.path()).unwrap();
    let authority =
        Arc::new(Authority(fixture.root.path().canonicalize().unwrap(), Some(directory)));
    let worktree = fixture.service.register_worktree(authority).unwrap();
    let checked = AtomicBool::new(false);
    let result = start_owned_process_with_start_check(
        WorkerAdmission {
            service: Arc::clone(&fixture.service),
            worktree,
            owner: "fixture-owner".to_owned(),
            task: "cancelled-after-advisory".to_owned(),
            timing: WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&format!(": > {LAUNCH_MARKER}"))),
            input: None,
            limits: limits(),
        },
        WorkerStartChecks {
            before_spawn: &|| {
                checked.store(true, Ordering::Release);
                Err(WorkerError::Cancelled)
            },
            worker_start: Arc::new(|| Ok(())),
        },
    );
    assert!(matches!(result, Err(WorkerError::Cancelled)));
    assert!(checked.load(Ordering::Acquire));
    assert!(fixture.service.snapshot().unwrap().is_empty());
    assert!(!fixture.root.path().join(ADVISORY_FILE).exists());
    assert!(!fixture.root.path().join(LAUNCH_MARKER).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_after_begin_mutation_before_process_spawn_never_starts_child() {
    let root = tempfile::tempdir().expect("root");
    let (entered, observed) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let authority = Arc::new(PausingDirectoryAuthority {
        path: root.path().canonicalize().expect("path"),
        entered,
        release: Mutex::new(held),
    });
    let service =
        Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).expect("lease service"));
    let worktree = service.register_worktree(authority).expect("worktree");
    let (process, _output) = start_owned_process(
        Arc::clone(&service),
        worktree,
        "fixture-owner",
        "before-child-spawn",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&format!(": > {LAUNCH_MARKER}"))),
            input: None,
            limits: limits(),
        },
    )
    .expect("process");
    tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || observed.recv_timeout(WAIT)))
        .await
        .expect("directory validation entered")
        .expect("directory validation task")
        .expect("directory validation signal");
    assert_eq!(service.snapshot().expect("lease snapshot").len(), 1);
    process.cancel();
    release.send(()).expect("directory validation released");
    let error = tokio::time::timeout(WAIT, process.wait())
        .await
        .expect("process completion")
        .expect_err("cancelled process");
    assert!(cancelled(&error.error));
    assert!(!root.path().join(LAUNCH_MARKER).exists());
    assert!(service.snapshot().expect("released lease").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_after_process_spawn_reaps_child_before_launch_result() {
    let fixture = Fixture::new();
    let (entered, observed) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let held = Arc::new(Mutex::new(held));
    fixture
        .service
        .observe_process_after_spawn(Arc::new(move |pid| {
            entered.send(pid).expect("spawn observed");
            held.lock().expect("spawn gate").recv().expect("spawn released");
        }))
        .expect("spawn observer");
    let (process, _output) =
        fixture.launch(shell(UNRELATED_PROCESS_SCRIPT), None, limits()).expect("process launch");
    let pid = tokio::time::timeout(
        WAIT,
        tokio::task::spawn_blocking(move || observed.recv_timeout(WAIT)),
    )
    .await
    .expect("spawn entered")
    .expect("spawn entry task")
    .expect("spawn signal");
    process.cancel();
    release.send(()).expect("spawn released");
    let error = tokio::time::timeout(WAIT, process.wait())
        .await
        .expect("process completion")
        .expect_err("cancelled process");
    assert!(cancelled(&error.error));
    let pid = Pid::from_raw(i32::try_from(pid).expect("pid range")).expect("pid");
    assert!(test_kill_process(pid).is_err());
    assert!(fixture.service.snapshot().expect("released lease").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_during_worker_start_never_starts_vm() {
    let fixture = Fixture::new();
    let backend = startup_backend(StartupGate::Open);
    let entered = Arc::new(Barrier::new(2));
    let released = Arc::new(Barrier::new(2));
    let worker_entered = Arc::clone(&entered);
    let worker_released = Arc::clone(&released);
    let armed = AtomicBool::new(true);
    let (worker, _output) = start_owned_contained_worker_with_start_check(
        WorkerAdmission {
            service: Arc::clone(&fixture.service),
            worktree: fixture.worktree(),
            owner: "fixture-owner".to_owned(),
            task: "worker-start-gate".to_owned(),
            timing: WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        },
        startup_task(),
        backend.clone(),
        WorkerStartChecks {
            before_spawn: &|| Ok(()),
            worker_start: Arc::new(move || {
                if armed.swap(false, Ordering::AcqRel) {
                    worker_entered.wait();
                    worker_released.wait();
                }
                Ok(())
            }),
        },
    )
    .expect("contained worker");
    tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || entered.wait()))
        .await
        .expect("worker entered")
        .expect("worker entry task");
    worker.cancel();
    tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || released.wait()))
        .await
        .expect("worker released")
        .expect("worker release task");
    let completion = tokio::time::timeout(WAIT, worker.wait()).await.expect("worker completion");
    assert!(matches!(completion.outcome, Err(error) if cancelled(&error.error)));
    assert_eq!(backend.starts.load(Ordering::Acquire), 0);
    assert!(fixture.service.snapshot().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_after_begin_mutation_before_backend_start_never_starts_vm() {
    let fixture = Fixture::new();
    let (entered, observed) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let backend = startup_backend(StartupGate::SessionId { entered, release: Mutex::new(held) });
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&fixture.service),
        fixture.worktree(),
        "fixture-owner",
        "before-vm-start",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        startup_task(),
        backend.clone(),
    )
    .expect("contained worker");
    tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || observed.recv_timeout(WAIT)))
        .await
        .expect("session id entered")
        .expect("session id entry task")
        .expect("session id signal");
    assert_eq!(fixture.service.snapshot().unwrap().len(), 1);
    worker.cancel();
    release.send(()).expect("session id released");
    let completion = tokio::time::timeout(WAIT, worker.wait()).await.expect("worker completion");
    assert!(matches!(completion.outcome, Err(error) if cancelled(&error.error)));
    assert_eq!(backend.starts.load(Ordering::Acquire), 0);
    assert_eq!(backend.stops.load(Ordering::Acquire), 0);
    assert!(fixture.service.snapshot().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_during_backend_start_stops_vm_with_typed_result() {
    let failures = [false, true];
    let expected = failures.len();
    let mut observed = 0;
    for fail in failures {
        let fixture = Fixture::new();
        let (entered, started) = oneshot::channel();
        let release = Arc::new(Notify::new());
        let backend = startup_backend(StartupGate::Start {
            entered: Mutex::new(Some(entered)),
            release: Arc::clone(&release),
            fail,
        });
        let (worker, _output) = start_owned_contained_worker(
            Arc::clone(&fixture.service),
            fixture.worktree(),
            "fixture-owner",
            "in-vm-start",
            WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
            startup_task(),
            backend.clone(),
        )
        .expect("contained worker");
        tokio::time::timeout(WAIT, started).await.expect("start entered").expect("start signal");
        worker.cancel();
        release.notify_one();
        let completion =
            tokio::time::timeout(WAIT, worker.wait()).await.expect("worker completion");
        assert!(matches!(completion.outcome, Err(error) if cancelled(&error.error)));
        assert!(completion.teardown_confirmed);
        assert_eq!(backend.starts.load(Ordering::Acquire), 1);
        assert_eq!(backend.stops.load(Ordering::Acquire), 1);
        assert_eq!(backend.acknowledgements.load(Ordering::Acquire), 0);
        assert!(fixture.service.snapshot().unwrap().is_empty());
        observed += 1;
    }
    assert_eq!(observed, expected);
}

enum Gate {
    Hold(Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>),
    Refuse,
}
struct GatedAuthority {
    path: PathBuf,
    validations: AtomicUsize,
    gate: Gate,
}
impl WorktreeAuthority for GatedAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }
    fn common_repository_path(&self) -> &Path {
        &self.path
    }
    fn validate(&self) -> LeaseResult<()> {
        if self.validations.fetch_add(1, Ordering::AcqRel) < REGISTER_AND_ACQUIRE_VALIDATIONS {
            return Ok(());
        }
        match &self.gate {
            Gate::Hold(held) => {
                let gate = held.lock().unwrap().take();
                if let Some((entered, release)) = gate {
                    entered.send(()).unwrap();
                    release.recv().unwrap();
                }
                Ok(())
            }
            Gate::Refuse => Err(LeaseError::AuthorityRefused),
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

struct PausingDirectoryAuthority {
    path: PathBuf,
    entered: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl WorktreeAuthority for PausingDirectoryAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }

    fn common_repository_path(&self) -> &Path {
        &self.path
    }

    fn validate(&self) -> LeaseResult<()> {
        Ok(())
    }

    fn validate_directory(&self, directory: &File) -> LeaseResult<()> {
        if std::thread::current().name() == Some(MONITOR_THREAD) {
            self.entered.send(()).expect("directory validation entered");
            self.release
                .lock()
                .expect("directory gate")
                .recv()
                .expect("directory validation released");
        }
        if directory.metadata().map_err(|_| LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(LeaseError::AuthorityRefused)
        }
    }
}

struct PausingAuthority {
    path: PathBuf,
    armed: AtomicBool,
    entered: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl WorktreeAuthority for PausingAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }
    fn common_repository_path(&self) -> &Path {
        &self.path
    }
    fn validate(&self) -> LeaseResult<()> {
        if std::thread::current().name() == Some(MONITOR_THREAD)
            && self.armed.swap(false, Ordering::AcqRel)
        {
            self.entered.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
        }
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

struct DescriptorAuthority(PathBuf);
impl WorktreeAuthority for DescriptorAuthority {
    fn canonical_path(&self) -> &Path {
        &self.0
    }
    fn common_repository_path(&self) -> &Path {
        &self.0
    }
    fn validate(&self) -> LeaseResult<()> {
        if std::thread::current().name() == Some(MONITOR_THREAD) {
            let path = fs::symlink_metadata(&self.0).unwrap();
            let descriptors = fs::read_dir(FILE_DESCRIPTOR_DIRECTORY).unwrap();
            let pinned = descriptors.filter_map(Result::ok).any(|descriptor| {
                File::open(descriptor.path()).and_then(|file| file.metadata()).is_ok_and(
                    |metadata| metadata.dev() == path.dev() && metadata.ino() == path.ino(),
                )
            });
            if !pinned {
                return Err(LeaseError::AuthorityRefused);
            }
        }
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

struct SwapBackAuthority {
    path: PathBuf,
    expected: DirectoryIdentity,
    armed: AtomicBool,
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
        if std::thread::current().name() == Some(MONITOR_THREAD)
            && self.armed.swap(false, Ordering::AcqRel)
        {
            self.entered.send(()).unwrap();
            self.inspect.lock().unwrap().recv().unwrap();
            let metadata = fs::symlink_metadata(&self.path).unwrap();
            assert!(metadata.is_dir());
            assert!(DirectoryIdentity::from_metadata(&metadata) == self.expected);
            self.checked.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
        }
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

fn swap_back_gate(path: PathBuf) -> SwapBackGate {
    swap_back_gate_with_registration(path, false)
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
            armed: AtomicBool::new(true),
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

fn has_wait_error(error: &WorkerError) -> bool {
    match error {
        WorkerError::Operation(Error::Agent {
            operation: agents::WORKER_PROCESS_WAIT_OPERATION,
            ..
        }) => true,
        WorkerError::StoppingFailed { cause, completion }
        | WorkerError::ReleaseFailed { cause, release: completion } => {
            has_wait_error(cause) || has_wait_error(completion)
        }
        _ => false,
    }
}

#[cfg(target_os = "linux")]
fn has_retention_timeout(error: &WorkerError) -> bool {
    match error {
        WorkerError::ProcessGroupRetentionTimedOut => true,
        WorkerError::StoppingFailed { cause, completion }
        | WorkerError::ReleaseFailed { cause, release: completion } => {
            has_retention_timeout(cause) || has_retention_timeout(completion)
        }
        _ => false,
    }
}

fn has_monitor_panic(error: &WorkerError) -> bool {
    match error {
        WorkerError::JoinFailed => true,
        WorkerError::StoppingFailed { cause, completion }
        | WorkerError::ReleaseFailed { cause, release: completion } => {
            has_monitor_panic(cause) || has_monitor_panic(completion)
        }
        _ => false,
    }
}

fn has_group_signal_failure(error: &WorkerError) -> bool {
    match error {
        WorkerError::Operation(Error::Agent {
            operation: agents::WORKER_PROCESS_SIGNAL_OPERATION,
            ..
        }) => true,
        WorkerError::StoppingFailed { cause, completion }
        | WorkerError::ReleaseFailed { cause, release: completion } => {
            has_group_signal_failure(cause) || has_group_signal_failure(completion)
        }
        _ => false,
    }
}

#[tokio::test]
async fn persistent_reap_error_quarantines_and_completes_after_bounded_probes() {
    let root = tempfile::tempdir().unwrap();
    let (entered_sender, entered) = mpsc::channel();
    let (release_sender, release) = mpsc::channel();
    let authority = Arc::new(PausingAuthority {
        path: root.path().canonicalize().unwrap(),
        armed: AtomicBool::new(false),
        entered: entered_sender,
        release: Mutex::new(release),
    });
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let worktree = service.register_worktree(authority.clone()).unwrap();
    let (process, mut output) = start_owned_process(
        service.clone(),
        worktree,
        "fixture-owner",
        "process-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell("echo \"$$\"; exec sleep 60")),
            input: Some(WorkerTaskInput::try_from(INPUT.to_owned()).unwrap()),
            limits: WorkerProcessLimits { drain_deadline: SHORT_DRAIN, ..limits() },
        },
    )
    .unwrap();
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 1);
    let group = Pid::from_raw(ids[0]).unwrap();
    authority.armed.store(true, Ordering::Release);
    entered.recv_timeout(WAIT).unwrap();
    kill_process_group(group, Signal::KILL).unwrap();
    assert!(waitid(WaitId::Pid(group), WaitIdOptions::EXITED).unwrap().is_some());
    release_sender.send(()).unwrap();
    let error = tokio::time::timeout(PROBE_WAIT, process.wait()).await.unwrap().unwrap_err();
    assert!(has_wait_error(&error.error));
    let snapshot = service.snapshot().unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(format!("{:?}", snapshot[0].status), "Quarantined");
    let worktree = service.register_worktree(authority).unwrap();
    assert!(matches!(
        service.reserve_repository(&worktree),
        Err(LeaseError::OccupiedByAgent { .. })
    ));
}

fn cancelled(error: &WorkerError) -> bool {
    match error {
        WorkerError::Cancelled => true,
        WorkerError::StoppingFailed { cause, completion } => {
            cancelled(cause) && cancelled(completion)
        }
        _ => false,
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

async fn next(output: &mut WorkerOutputReceiver) -> Option<WorkerOutputUpdate> {
    tokio::time::timeout(WAIT, output.recv()).await.unwrap()
}

async fn collect(
    service: &LeaseService,
    output: &mut WorkerOutputReceiver,
) -> Vec<WorkerOutputUpdate> {
    let updates = drain(output).await;
    if updates.iter().any(WorkerOutputUpdate::is_terminal) {
        assert!(service.snapshot().unwrap().is_empty());
    }
    updates
}

async fn drain(output: &mut WorkerOutputReceiver) -> Vec<WorkerOutputUpdate> {
    let mut updates = Vec::new();
    while let Some(update) = next(output).await {
        updates.push(update);
    }
    updates
}

async fn first_line(output: &mut WorkerOutputReceiver) -> (Vec<i32>, Vec<WorkerOutputUpdate>) {
    let mut updates = Vec::new();
    while !text(&updates, WorkerStream::Stdout).contains('\n') {
        updates.push(next(output).await.unwrap());
    }
    let stdout = text(&updates, WorkerStream::Stdout);
    let line = stdout.lines().next().unwrap();
    (line.split_whitespace().map(|id| id.parse().unwrap()).collect(), updates)
}

#[tokio::test]
async fn monitor_panic_kills_and_reaps_child_group_before_releasing_lease() {
    struct PanickingAuthority(PathBuf);
    impl WorktreeAuthority for PanickingAuthority {
        fn canonical_path(&self) -> &Path {
            &self.0
        }
        fn common_repository_path(&self) -> &Path {
            &self.0
        }
        fn validate(&self) -> LeaseResult<()> {
            if std::thread::current().name() == Some(MONITOR_THREAD)
                && self.0.join(PANIC_TRIGGER).exists()
            {
                panic!("controlled monitor panic");
            }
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
    let authority = Arc::new(PanickingAuthority(root.path().canonicalize().unwrap()));
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let worktree = service.register_worktree(authority).unwrap();
    let script = format!(
        "echo $$; while [ ! -e {PANIC_RELEASE} ]; do sleep {PANIC_POLL_SECONDS}; done; \
         touch {PANIC_TRIGGER}; exec sleep 60"
    );
    let (process, mut output) = start_owned_process(
        service.clone(),
        worktree,
        "fixture-owner",
        "process-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&script)),
            input: Some(WorkerTaskInput::try_from(INPUT.to_owned()).unwrap()),
            limits: limits(),
        },
    )
    .unwrap();
    let snapshot = service.snapshot().unwrap();
    assert!(!snapshot.is_empty());
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 1);
    std::fs::write(root.path().join(PANIC_RELEASE), b"").unwrap();
    let error = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap_err();
    assert!(matches!(*error.error, WorkerError::JoinFailed));
    assert!(group_gone(ids[0]));
    assert!(service.snapshot().unwrap().is_empty());
}

#[tokio::test]
async fn monitor_panic_does_not_wait_forever_after_process_group_kill_fails() {
    struct PanickingAuthority(PathBuf);
    impl WorktreeAuthority for PanickingAuthority {
        fn canonical_path(&self) -> &Path {
            &self.0
        }
        fn common_repository_path(&self) -> &Path {
            &self.0
        }
        fn validate(&self) -> LeaseResult<()> {
            if std::thread::current().name() == Some(MONITOR_THREAD)
                && self.0.join(PANIC_TRIGGER).exists()
            {
                panic!("controlled monitor panic");
            }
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
    let authority = Arc::new(PanickingAuthority(root.path().canonicalize().unwrap()));
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let worktree = service.register_worktree(authority).unwrap();
    let script = format!(
        "exec perl -MPOSIX -e 'pipe($reader, $writer) or die; \
         $child = fork(); defined $child or die; \
         if (!$child) {{ close $reader; setpgid(0, 0) == 0 or die; \
         syswrite($writer, \"x\", 1) == 1 or die; close $writer; exec \"sleep\", \"60\" }} \
         close $writer; sysread($reader, $ready, 1) == 1 or die; close $reader; \
         setpgid(0, $child) == 0 or die; $| = 1; print \"$$ $child\\n\"; \
         while (! -e \"{PANIC_RELEASE}\") {{ select undef, undef, undef, {PANIC_POLL_SECONDS} }} \
         open my $marker, \">\", \"{PANIC_TRIGGER}\" or die; close $marker; sleep 60'"
    );
    let (process, mut output) = start_owned_process(
        service.clone(),
        worktree,
        "fixture-owner",
        "process-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&script)),
            input: Some(WorkerTaskInput::try_from(INPUT.to_owned()).unwrap()),
            limits: limits(),
        },
    )
    .unwrap();
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 2);
    let original_group = Pid::from_raw(ids[0]).unwrap();
    let escaped_group = Pid::from_raw(ids[1]).unwrap();
    assert!(matches!(test_kill_process_group(original_group), Err(Errno::SRCH)));
    std::fs::write(root.path().join(PANIC_RELEASE), b"").unwrap();
    let completion = tokio::time::timeout(DESTRUCTOR_WAIT, process.wait()).await;
    let _stopped = kill_process_group(escaped_group, Signal::KILL);
    if completion.is_err() {
        let _recovered = tokio::time::timeout(WAIT, process.wait()).await;
    }
    assert!(completion.is_ok());
    let error = completion.unwrap().unwrap_err().error;
    assert!(has_monitor_panic(&error), "{error:?}");
    assert!(has_group_signal_failure(&error), "{error:?}");
    let snapshot = service.snapshot().unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(format!("{:?}", snapshot[0].status), "Quarantined");
}

fn text(updates: &[WorkerOutputUpdate], wanted: WorkerStream) -> String {
    updates
        .iter()
        .filter_map(|update| match update {
            WorkerOutputUpdate::Chunk { stream, text: chunk } if *stream == wanted => {
                Some(chunk.as_str())
            }
            _ => None,
        })
        .collect()
}

fn terminal(updates: &[WorkerOutputUpdate]) -> WorkerOutcome {
    assert!(!updates.is_empty());
    assert_eq!(updates.iter().filter(|update| update.is_terminal()).count(), 1);
    match updates.last().unwrap() {
        WorkerOutputUpdate::Finished { outcome } => *outcome,
        other => panic!("terminal update must be last: {other:?}"),
    }
}

#[tokio::test]
async fn pinned_working_directory_survives_same_path_replacement() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("check");
    let moved = root.path().join("moved");
    fs::create_dir(&worktree).unwrap();
    let original = fs::metadata(&worktree).unwrap();
    let (entered_sender, entered) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel();
    let authority = Arc::new(PausingAuthority {
        path: worktree.canonicalize().unwrap(),
        armed: AtomicBool::new(true),
        entered: entered_sender,
        release: Mutex::new(release_receiver),
    });
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle = service.register_worktree(authority).unwrap();
    let pinned = Arc::new(File::open(&worktree).unwrap());
    let profile = shell(&format!("pwd -P; : > {LAUNCH_MARKER}")).with_working_directory(pinned);
    let (process, mut output) = start_owned_process(
        service.clone(),
        handle,
        "fixture-owner",
        "same-path-replacement-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch { profile: Arc::new(profile), input: None, limits: limits() },
    )
    .unwrap();
    entered.recv_timeout(WAIT).unwrap();
    fs::rename(&worktree, &moved).unwrap();
    fs::create_dir(&worktree).unwrap();
    release.send(()).unwrap();
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    let updates = collect(&service, &mut output).await;
    assert_eq!(outcome, WorkerOutcome::Exited { code: SUCCESS_EXIT });
    assert_eq!(terminal(&updates), outcome);
    let observed = fs::metadata(text(&updates, WorkerStream::Stdout).trim()).unwrap();
    assert_eq!(observed.dev(), original.dev());
    assert_eq!(observed.ino(), original.ino());
    assert!(moved.join(LAUNCH_MARKER).exists());
    assert!(!worktree.join(LAUNCH_MARKER).exists());
}

#[tokio::test]
async fn active_checkout_swapped_at_pin_and_after_validation_uses_pinned_directory() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("worktree");
    let moved = root.path().join("moved");
    let active_checkout = root.path().join("active-checkout");
    fs::create_dir(&worktree).unwrap();
    fs::create_dir(&active_checkout).unwrap();
    let pinned = fs::metadata(&worktree).unwrap();
    let gate = swap_back_gate(worktree.canonicalize().unwrap());
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle = service.register_worktree(gate.authority.clone()).unwrap();
    fs::rename(&worktree, &moved).unwrap();
    fs::rename(&active_checkout, &worktree).unwrap();
    let (process, mut output) = start_owned_process(
        service.clone(),
        handle,
        "fixture-owner",
        "swap-back-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&format!("pwd -P; : > {LAUNCH_MARKER}"))),
            input: None,
            limits: limits(),
        },
    )
    .unwrap();
    gate.entered.recv_timeout(WAIT).unwrap();
    fs::rename(&worktree, &active_checkout).unwrap();
    fs::rename(&moved, &worktree).unwrap();
    gate.inspect.send(()).unwrap();
    gate.checked.recv_timeout(WAIT).unwrap();
    fs::rename(&worktree, &moved).unwrap();
    fs::rename(&active_checkout, &worktree).unwrap();
    gate.release.send(()).unwrap();
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    let updates = collect(&service, &mut output).await;
    assert_eq!(outcome, WorkerOutcome::Exited { code: SUCCESS_EXIT });
    assert_eq!(terminal(&updates), outcome);
    let observed = fs::metadata(text(&updates, WorkerStream::Stdout).trim()).unwrap();
    assert_eq!(observed.dev(), pinned.dev());
    assert_eq!(observed.ino(), pinned.ino());
    assert!(!worktree.join(LAUNCH_MARKER).exists());
    assert!(moved.join(LAUNCH_MARKER).exists());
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

#[tokio::test]
async fn registration_keeps_validated_directory_identity_after_path_swap() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("worktree");
    let moved = root.path().join("moved");
    let active_checkout = root.path().join("active-checkout");
    fs::create_dir(&worktree).unwrap();
    fs::create_dir(&active_checkout).unwrap();
    let pinned = fs::metadata(&worktree).unwrap();
    let gate = swap_back_gate_with_registration(worktree.canonicalize().unwrap(), true);
    gate.authority.armed.store(false, Ordering::Release);
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let registration_service = Arc::clone(&service);
    let authority = gate.authority.clone();
    let registration =
        std::thread::spawn(move || registration_service.register_worktree(authority));
    gate.entered.recv_timeout(WAIT).unwrap();
    gate.inspect.send(()).unwrap();
    gate.checked.recv_timeout(WAIT).unwrap();
    fs::rename(&worktree, &moved).unwrap();
    fs::rename(&active_checkout, &worktree).unwrap();
    gate.release.send(()).unwrap();
    let handle = registration.join().unwrap().unwrap();
    let (process, mut output) = start_owned_process(
        service.clone(),
        handle,
        "fixture-owner",
        "registration-identity-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&format!("pwd -P; : > {LAUNCH_MARKER}"))),
            input: None,
            limits: limits(),
        },
    )
    .unwrap();
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    let updates = collect(&service, &mut output).await;
    assert_eq!(outcome, WorkerOutcome::Exited { code: SUCCESS_EXIT });
    assert_eq!(terminal(&updates), outcome);
    let observed = fs::metadata(text(&updates, WorkerStream::Stdout).trim()).unwrap();
    assert_eq!(observed.dev(), pinned.dev());
    assert_eq!(observed.ino(), pinned.ino());
    assert!(!worktree.join(LAUNCH_MARKER).exists());
    assert!(moved.join(LAUNCH_MARKER).exists());
}

#[tokio::test]
async fn profile_working_directory_must_match_leased_worktree() {
    let fixture = Fixture::new();
    let active_checkout = fixture.root.path().join("active-checkout");
    fs::create_dir(&active_checkout).unwrap();
    let profile = shell(&format!(": > {LAUNCH_MARKER}"))
        .with_working_directory(Arc::new(File::open(&active_checkout).unwrap()));
    let (process, mut output) = fixture.launch(profile, None, limits()).unwrap();
    let error = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap_err();
    assert!(matches!(*error.error, WorkerError::Lease(LeaseError::AuthorityRefused)));
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(terminal(&updates), WorkerOutcome::LaunchFailed {});
    assert!(!active_checkout.join(LAUNCH_MARKER).exists());
    assert!(!fixture.root.path().join(LAUNCH_MARKER).exists());
}

#[tokio::test]
async fn worktree_symlink_swap_during_launch_uses_pinned_directory() {
    swapped_worktree_launch_uses_pinned_directory(Replacement::Symlink).await;
}

#[tokio::test]
async fn worktree_directory_is_pinned_before_monitor_validation() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("worktree");
    fs::create_dir(&worktree).unwrap();
    let authority = Arc::new(DescriptorAuthority(worktree.canonicalize().unwrap()));
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle = service.register_worktree(authority).unwrap();
    let (process, mut output) = start_owned_process(
        service.clone(),
        handle,
        "fixture-owner",
        "pinned-before-validation-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch { profile: Arc::new(shell("pwd -P")), input: None, limits: limits() },
    )
    .unwrap();
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    let updates = collect(&service, &mut output).await;
    assert_eq!(outcome, WorkerOutcome::Exited { code: SUCCESS_EXIT });
    assert_eq!(
        text(&updates, WorkerStream::Stdout).trim(),
        worktree.canonicalize().unwrap().to_str().unwrap()
    );
}

#[tokio::test]
async fn worktree_directory_swap_during_launch_uses_pinned_directory() {
    swapped_worktree_launch_uses_pinned_directory(Replacement::Directory).await;
}

enum Replacement {
    Symlink,
    Directory,
}

async fn swapped_worktree_launch_uses_pinned_directory(replacement: Replacement) {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("worktree");
    let moved = root.path().join("moved");
    let target = root.path().join("target");
    fs::create_dir(&worktree).unwrap();
    fs::create_dir(&target).unwrap();
    let pinned = fs::metadata(&worktree).unwrap();
    let (entered_sender, entered) = mpsc::channel();
    let (release_sender, release) = mpsc::channel();
    let authority = Arc::new(PausingAuthority {
        path: worktree.canonicalize().unwrap(),
        armed: AtomicBool::new(true),
        entered: entered_sender,
        release: Mutex::new(release),
    });
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let handle = service.register_worktree(authority).unwrap();
    let (process, mut output) = start_owned_process(
        service.clone(),
        handle,
        "fixture-owner",
        "symlink-swap-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&format!("pwd -P; : > {LAUNCH_MARKER}"))),
            input: None,
            limits: limits(),
        },
    )
    .unwrap();
    entered.recv_timeout(WAIT).unwrap();
    fs::rename(&worktree, &moved).unwrap();
    match replacement {
        Replacement::Symlink => symlink(&target, &worktree).unwrap(),
        Replacement::Directory => fs::create_dir(&worktree).unwrap(),
    }
    release_sender.send(()).unwrap();
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    let updates = collect(&service, &mut output).await;
    assert_eq!(outcome, WorkerOutcome::Exited { code: SUCCESS_EXIT });
    assert_eq!(terminal(&updates), outcome);
    assert_eq!(
        text(&updates, WorkerStream::Stdout).trim(),
        moved.canonicalize().unwrap().to_str().unwrap()
    );
    let observed = fs::metadata(text(&updates, WorkerStream::Stdout).trim()).unwrap();
    assert_eq!(observed.dev(), pinned.dev());
    assert_eq!(observed.ino(), pinned.ino());
    assert!(!target.join(LAUNCH_MARKER).exists());
    assert!(moved.join(LAUNCH_MARKER).exists());
    assert!(!worktree.join(LAUNCH_MARKER).exists());
}

#[tokio::test]
async fn worktree_symlink_swap_before_registration_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("worktree");
    let target = root.path().join("target");
    fs::create_dir(&worktree).unwrap();
    fs::create_dir(&target).unwrap();
    fs::remove_dir(&worktree).unwrap();
    symlink(&target, &worktree).unwrap();
    let authority = Arc::new(Authority(worktree.clone(), None));
    let service = LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap();
    assert!(matches!(service.register_worktree(authority), Err(LeaseError::AuthorityRefused)));
}

fn group_gone(group: i32) -> bool {
    matches!(test_kill_process_group(Pid::from_raw(group).unwrap()), Err(Errno::SRCH))
}

fn process_gone(process: i32) -> bool {
    matches!(test_kill_process(Pid::from_raw(process).unwrap()), Err(Errno::SRCH))
}

fn terminated() -> WorkerOutcome {
    let signal = u8::try_from(Signal::TERM.as_raw()).unwrap();
    WorkerOutcome::Signaled { signal: signal.try_into().unwrap() }
}

#[tokio::test]
async fn natural_exit_kills_leftover_members_and_finishes_after_release() {
    let fixture = Fixture::new();
    let script = format!("sleep 60 & echo \"$$ $!\"; printf {STDERR_TEXT} >&2; exit 0");
    let (process, mut output) = fixture.start(&script, limits());
    let (ids, mut updates) = first_line(&mut output).await;
    assert_eq!(ids.len(), 2);
    updates.extend(collect(&fixture.service, &mut output).await);
    assert_eq!(terminal(&updates), WorkerOutcome::Exited { code: 0 });
    assert_eq!(text(&updates, WorkerStream::Stderr), STDERR_TEXT);
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    assert_eq!(outcome, WorkerOutcome::Exited { code: 0 });
    assert!(group_gone(ids[0]));
    assert!(process_gone(ids[1]));
    assert!(fixture.released());
}

#[tokio::test]
async fn completed_worker_does_not_signal_unrelated_process_group() {
    let fixture = Fixture::new();
    let (process, mut output) = fixture.start("exit 0", limits());
    let mut unrelated = Command::new(SHELL)
        .arg("-c")
        .arg(UNRELATED_PROCESS_SCRIPT)
        .process_group(0)
        .spawn()
        .expect("unrelated process launches");
    let outcome = tokio::time::timeout(WAIT, process.wait())
        .await
        .expect("worker wait")
        .expect("worker exit");
    assert_eq!(outcome, WorkerOutcome::Exited { code: SUCCESS_EXIT });
    assert_eq!(terminal(&collect(&fixture.service, &mut output).await), outcome);
    assert!(unrelated.try_wait().expect("unrelated process status").is_none());
    unrelated.kill().expect("unrelated process stops");
    unrelated.wait().expect("unrelated process reaped");
}

#[tokio::test]
async fn active_process_blocks_repository_mutation_until_child_exits() {
    let fixture = Fixture::new();
    let script = format!("echo \"$$\"; while [ ! -e {RELEASE_FILE} ]; do sleep 0.01; done");
    let (process, mut output) = fixture.start(&script, limits());
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 1);
    let snapshot = fixture.service.snapshot().unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].lease_id, process.id());
    assert!(fixture.occupied());
    let owner = fixture.service.open_session("replacement").unwrap();
    assert!(matches!(
        fixture.service.acquire(&owner, &fixture.worktree(), "replacement", TTL),
        Err(LeaseError::OccupiedByAgent { worktree, owner, task_id })
            if worktree == fixture.root.path().canonicalize().unwrap()
                && owner == "fixture-owner" && task_id == "process-task"
    ));
    std::fs::write(fixture.root.path().join(RELEASE_FILE), b"").unwrap();
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    assert_eq!(outcome, WorkerOutcome::Exited { code: 0 });
    assert_eq!(terminal(&collect(&fixture.service, &mut output).await), outcome);
    assert!(group_gone(ids[0]));
    assert!(fixture.released());
}

#[tokio::test]
async fn broken_lease_stays_fenced_while_term_ignoring_group_drains() {
    let fixture = Fixture::new();
    let limits = WorkerProcessLimits { termination_grace: TERM_IGNORED_GRACE, ..limits() };
    let (process, mut output) =
        fixture.start("trap '' TERM; sleep 60 & echo \"$$ $!\"; wait", limits);
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 2);
    let broken = Instant::now();
    fixture.service.break_lease(process.id()).unwrap();
    assert!(fixture.occupied());
    std::thread::sleep(GRACE_PROBE);
    assert!(test_kill_process_group(Pid::from_raw(ids[0]).unwrap()).is_ok());
    assert!(fixture.occupied());
    let result = tokio::time::timeout(WAIT, process.wait()).await.unwrap();
    assert!(
        matches!(result, Err(error) if matches!(*error.error, WorkerError::Lease(LeaseError::Fenced)))
    );
    assert!(broken.elapsed() >= TERM_IGNORED_GRACE);
    assert_eq!(terminal(&collect(&fixture.service, &mut output).await), WorkerOutcome::Fenced {});
    assert!(group_gone(ids[0]));
    assert!(process_gone(ids[1]));
    assert!(fixture.released());
}

#[tokio::test]
async fn cancel_terminates_group_then_releases() {
    let fixture = Fixture::new();
    let (process, mut output) = fixture.start("echo \"$$\"; sleep 60", limits());
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 1);
    process.cancel();
    let result = tokio::time::timeout(WAIT, process.wait()).await.unwrap();
    assert!(matches!(result, Err(error) if matches!(*error.error, WorkerError::Cancelled)));
    assert_eq!(terminal(&collect(&fixture.service, &mut output).await), terminated());
    assert!(group_gone(ids[0]));
    assert!(fixture.released());
}

#[tokio::test]
async fn cancel_propagates_non_fencing_checkpoint_failure() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    let authority = Arc::new(Authority(path, None));
    let clock = Arc::new(AdjustableClock(AtomicU64::new(10)));
    let service = Arc::new(LeaseService::new(1, clock.clone()).unwrap());
    let fixture = Fixture { root, authority, service };
    let worktree = fixture.worktree();
    let (process, mut output) = start_owned_process(
        fixture.service.clone(),
        worktree,
        "fixture-owner",
        "process-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: ADVISORY_HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell("echo \"$$\"; sleep 60")),
            input: Some(WorkerTaskInput::try_from(INPUT.to_owned()).unwrap()),
            limits: limits(),
        },
    )
    .unwrap();
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 1);
    clock.0.store(0, Ordering::Release);
    process.cancel();
    let result = tokio::time::timeout(WAIT, process.wait()).await.unwrap();
    assert!(
        matches!(result, Err(ref error) if matches!(*error.error, WorkerError::StoppingFailed { ref cause, ref completion }
            if matches!(**cause, WorkerError::Cancelled | WorkerError::Lease(LeaseError::InvalidClock))
                && matches!(**completion, WorkerError::Lease(LeaseError::InvalidClock))))
    );
    assert_eq!(terminal(&drain(&mut output).await), terminated());
    assert!(group_gone(ids[0]));
    assert!(matches!(fixture.service.snapshot(), Err(LeaseError::InvalidClock)));
}

#[tokio::test]
async fn dropped_handle_stops_group_and_still_delivers_terminal_update() {
    let fixture = Fixture::new();
    let (process, mut output) = fixture.start("echo \"$$\"; sleep 60", limits());
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 1);
    drop(process);
    assert_eq!(terminal(&collect(&fixture.service, &mut output).await), terminated());
    assert!(group_gone(ids[0]));
    assert!(fixture.released());
}

#[tokio::test]
async fn dropped_receiver_stops_group_with_typed_transport_failure() {
    let fixture = Fixture::new();
    let script = "echo \"$$\"; while :; do echo tick; sleep 0.01; done";
    let (process, mut output) = fixture.start(script, limits());
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 1);
    drop(output);
    let result = tokio::time::timeout(WAIT, process.wait()).await.unwrap();
    assert!(matches!(
        result,
        Err(shared_errors::WorkerProcessWaitError { error, .. })
            if matches!(*error, WorkerError::Operation(Error::Agent {
                operation: WORKER_PROCESS_OUTPUT_OPERATION,
                ..
            }))
    ));
    assert!(group_gone(ids[0]));
    assert!(fixture.released());
}

#[tokio::test]
async fn runtime_limit_stops_group_with_typed_failure() {
    let fixture = Fixture::new();
    let limits = WorkerProcessLimits { max_runtime: SHORT_RUNTIME, ..limits() };
    let (process, mut output) = fixture.start("echo \"$$\"; sleep 60", limits);
    let (ids, _) = first_line(&mut output).await;
    assert_eq!(ids.len(), 1);
    let result = tokio::time::timeout(WAIT, process.wait()).await.unwrap();
    assert!(matches!(
        result,
        Err(shared_errors::WorkerProcessWaitError { error, .. })
            if matches!(*error, WorkerError::Operation(Error::Agent {
                operation: WORKER_PROCESS_RUNTIME_OPERATION,
                ..
            }))
    ));
    assert_eq!(terminal(&collect(&fixture.service, &mut output).await), terminated());
    assert!(group_gone(ids[0]));
    assert!(fixture.released());
}

#[tokio::test]
async fn nonzero_exit_is_reported_with_its_code() {
    let fixture = Fixture::new();
    let (process, mut output) =
        fixture.start(&format!("cat >/dev/null; exit {NONZERO_EXIT}"), limits());
    let expected = WorkerOutcome::Exited { code: NONZERO_EXIT };
    assert_eq!(tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap(), expected);
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(updates.len(), 1);
    assert_eq!(terminal(&updates), expected);
    assert!(fixture.released());
}

#[tokio::test]
async fn advisory_release_failure_keeps_process_exit_and_output() {
    let fixture = Fixture::new();
    let advisory = fixture.root.path().join("advisory");
    std::fs::create_dir(&advisory).unwrap();
    let worktree = fixture
        .service
        .register_worktree(Arc::new(Authority(
            fixture.authority.0.clone(),
            Some(std::fs::File::open(&advisory).unwrap()),
        )))
        .unwrap();
    let (process, mut output) = start_owned_process(
        fixture.service.clone(),
        worktree,
        "fixture-owner",
        "process-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: ADVISORY_HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&format!(
                "cat >/dev/null; while [ ! -e {RELEASE_FILE} ]; do sleep 0.01; done; printf {STDERR_TEXT}; exit {NONZERO_EXIT}"
            ))),
            input: Some(WorkerTaskInput::try_from(INPUT.to_owned()).unwrap()),
            limits: limits(),
        },
    )
    .unwrap();
    let target = advisory.join(ADVISORY_FILE);
    assert!(target.is_file());
    std::fs::write(&target, b"{malformed").unwrap();
    std::fs::write(fixture.root.path().join(RELEASE_FILE), b"").unwrap();
    let error = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap_err();
    let expected = WorkerOutcome::Exited { code: NONZERO_EXIT };
    assert_eq!(error.outcome, Some(expected));
    assert!(matches!(
        *error.error,
        WorkerError::Operation(Error::Repo { operation: "agent_lease_advisory", .. })
    ));
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(terminal(&updates), expected);
    assert_eq!(text(&updates, WorkerStream::Stdout), STDERR_TEXT);
    assert!(!target.exists());
    assert!(fixture.released());
}

#[tokio::test]
async fn spawn_failure_reports_launch_failed_and_releases() {
    let fixture = Fixture::new();
    let profile =
        WorkerProcessProfile::new(PathBuf::from(MISSING_EXECUTABLE), Vec::new(), Vec::new())
            .unwrap();
    let (process, mut output) = fixture.launch(profile, Some(INPUT), limits()).unwrap();
    let result = tokio::time::timeout(WAIT, process.wait()).await.unwrap();
    assert!(
        matches!(result, Err(shared_errors::WorkerProcessWaitError { error, .. }) if matches!(error.as_ref(), WorkerError::Spawn(source) if source.kind() == std::io::ErrorKind::NotFound))
    );
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(updates.len(), 1);
    assert_eq!(terminal(&updates), WorkerOutcome::LaunchFailed {});
    assert!(fixture.released());
}

#[tokio::test]
async fn launch_readiness_requires_a_spawned_child() {
    let fixture = Fixture::new();
    let (process, mut output) = fixture.start(":", limits());
    tokio::time::timeout(WAIT, process.wait_started()).await.unwrap().unwrap();
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    assert_eq!(outcome, WorkerOutcome::Exited { code: 0 });
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(updates.len(), 1);
    let profile =
        WorkerProcessProfile::new(PathBuf::from(MISSING_EXECUTABLE), Vec::new(), Vec::new())
            .unwrap();
    let (failed, mut failed_output) = fixture.launch(profile, None, limits()).unwrap();
    assert!(matches!(
        tokio::time::timeout(WAIT, failed.wait_started()).await.unwrap(),
        Err(WorkerError::JoinFailed)
    ));
    let result = tokio::time::timeout(WAIT, failed.wait()).await.unwrap();
    assert!(result.is_err());
    let updates = collect(&fixture.service, &mut failed_output).await;
    assert_eq!(updates.len(), 1);
}

#[tokio::test]
async fn failed_identity_recording_quarantines_when_descendant_escapes_group_cleanup() {
    let fixture = Fixture::new();
    let marker = fixture.root.path().join(LAUNCH_MARKER);
    let recorder = Arc::new(move || {
        let started = Instant::now();
        while !marker.exists() && started.elapsed() < WAIT {
            std::thread::sleep(HEARTBEAT);
        }
        Err(WorkerError::JoinFailed)
    });
    let script = format!(
        "exec perl -MPOSIX -e 'pipe($reader, $writer) or die; \
         $child = fork(); defined $child or die; \
         if (!$child) {{ close $reader; setpgid(0, 0) == 0 or die; \
         syswrite($writer, \"x\", 1) == 1 or die; close $writer; \
         exec \"sleep\", \"{ESCAPED_DESCENDANT_SECONDS}\" }} \
         close $writer; sysread($reader, $ready, 1) == 1 or die; close $reader; \
         setpgid(0, $child) == 0 or die; \
         open my $marker, \">\", \"{LAUNCH_MARKER}\" or die; \
         print $marker \"$$ $child\\n\"; close $marker; \
         sleep {ESCAPED_DESCENDANT_SECONDS}'"
    );
    let (process, mut output) = start_owned_process_with_recorder_for_test(
        Arc::clone(&fixture.service),
        fixture.worktree(),
        "fixture-owner",
        "process-task",
        WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        WorkerProcessLaunch { profile: Arc::new(shell(&script)), input: None, limits: limits() },
        recorder,
    )
    .unwrap();
    assert!(matches!(
        tokio::time::timeout(WAIT, process.wait_started()).await.unwrap(),
        Err(WorkerError::JoinFailed)
    ));
    let error = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap_err();
    let ids: Vec<i32> = fs::read_to_string(fixture.root.path().join(LAUNCH_MARKER))
        .unwrap()
        .split_whitespace()
        .map(|id| id.parse().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    let descendant = Pid::from_raw(ids[1]).unwrap();
    let survivor = test_kill_process_group(descendant);
    let _stopped = kill_process_group(descendant, Signal::KILL);
    assert!(survivor.is_ok());
    assert!(has_group_signal_failure(&error.error));
    assert_eq!(terminal(&drain(&mut output).await), WorkerOutcome::LaunchFailed {});
    let snapshot = fixture.service.snapshot().unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(format!("{:?}", snapshot[0].status), "Quarantined");
    assert!(fixture.occupied());
}

#[tokio::test]
async fn prestart_cancel_or_revocation_delivers_launch_failed_after_release() {
    let (entered, gated) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let gates = [Gate::Hold(Mutex::new(Some((entered, held)))), Gate::Refuse];
    let offered = gates.len();
    let mut observed = 0;
    for gate in gates {
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(SystemLeaseClock);
        let service = Arc::new(LeaseService::new(1, clock).unwrap());
        let refusing = matches!(gate, Gate::Refuse);
        let path = root.path().canonicalize().unwrap();
        let authority = Arc::new(GatedAuthority { path, validations: AtomicUsize::new(0), gate });
        let worktree = service.register_worktree(authority).unwrap();
        let (process, mut output) = start_owned_process(
            service.clone(),
            worktree,
            "fixture-owner",
            "prestart-task",
            WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
            WorkerProcessLaunch {
                profile: Arc::new(shell(&format!(": > {LAUNCH_MARKER}"))),
                input: Some(WorkerTaskInput::try_from(INPUT.to_owned()).unwrap()),
                limits: limits(),
            },
        )
        .unwrap();
        if !refusing {
            gated.recv_timeout(WAIT).unwrap();
            process.cancel();
            release.send(()).unwrap();
        }
        let error = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap_err();
        if refusing {
            assert!(matches!(*error.error, WorkerError::Lease(LeaseError::AuthorityRefused)));
        } else {
            assert!(cancelled(&error.error));
        }
        let updates = collect(&service, &mut output).await;
        assert_eq!(updates.len(), 1);
        assert_eq!(terminal(&updates), WorkerOutcome::LaunchFailed {});
        assert!(!root.path().join(LAUNCH_MARKER).exists());
        assert!(service.snapshot().unwrap().is_empty());
        observed += 1;
    }
    assert_eq!(observed, offered);
}

// Linux keeps zombie-only groups signalable; XNU skips zombies. See NGG-243.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn retention_timeout_quarantines_worktree_while_group_is_alive() {
    const DRAIN_DEADLINE: Duration = Duration::from_millis(200);
    const ESCAPEE_SECONDS: u64 = 3;
    let fixture = Fixture::new();
    let limits = WorkerProcessLimits { drain_deadline: DRAIN_DEADLINE, ..limits() };
    let script = format!(
        "perl -MPOSIX -e '$g = getpgrp; setpgid(0, 0) or die; $c = fork; defined $c or die; \
         if (!$c) {{ setpgid(0, $g) or die; exec \"sleep\", \"60\" }} \
         select(undef, undef, undef, 0.01) until getpgrp($c) == $g; \
         $| = 1; print \"$g $$ $c\\n\"; close STDOUT; close STDERR; sleep {ESCAPEE_SECONDS}' & wait"
    );
    let (process, mut output) = fixture.start(&script, limits);
    let (ids, mut updates) = first_line(&mut output).await;
    assert_eq!(ids.len(), 3);
    let (group, escapee, _member) = (ids[0], ids[1], ids[2]);
    process.cancel();
    std::thread::sleep(GRACE + DRAIN_DEADLINE + GRACE_PROBE);
    assert!(test_kill_process_group(Pid::from_raw(group).unwrap()).is_ok());
    assert!(test_kill_process(Pid::from_raw(escapee).unwrap()).is_ok());
    assert_eq!(fixture.service.snapshot().unwrap().len(), 1);
    assert!(fixture.occupied());
    assert!(tokio::time::timeout(GRACE_PROBE, process.wait()).await.is_err());
    while let Ok(update) = output.try_recv() {
        assert!(!update.is_terminal());
        updates.push(update);
    }
    let error = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap_err();
    assert!(has_retention_timeout(&error.error));
    let snapshot = fixture.service.snapshot().unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(format!("{:?}", snapshot[0].status), "Quarantined");
    assert!(fixture.occupied());
    updates.extend(drain(&mut output).await);
    assert_eq!(terminal(&updates), terminated());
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

#[tokio::test]
async fn maximum_task_input_reaches_stdin_whole_and_is_closed() {
    let fixture = Fixture::new();
    assert!(WorkerTaskInput::try_from("a".repeat(MAX_WORKER_TASK_INPUT_BYTES + 1)).is_err());
    let input = "a".repeat(MAX_WORKER_TASK_INPUT_BYTES);
    let (process, mut output) = fixture.launch(shell("wc -c"), Some(&input), limits()).unwrap();
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    assert_eq!(outcome, WorkerOutcome::Exited { code: 0 });
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(terminal(&updates), outcome);
    let counted: usize = text(&updates, WorkerStream::Stdout).trim().parse().unwrap();
    assert_eq!(counted, MAX_WORKER_TASK_INPUT_BYTES);
    assert!(fixture.released());
}

#[tokio::test]
async fn early_stdin_close_with_successful_exit_fails_task_delivery() {
    let fixture = Fixture::new();
    let input = "a".repeat(MAX_WORKER_TASK_INPUT_BYTES);
    let (process, mut output) =
        fixture.launch(shell("exec 0<&-; exit 0"), Some(&input), limits()).unwrap();
    let error = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap_err();
    assert!(matches!(
        *error.error,
        WorkerError::Operation(Error::Agent {
            operation: agents::WORKER_PROCESS_INPUT_OPERATION,
            ..
        })
    ));
    assert_eq!(error.outcome, Some(WorkerOutcome::Exited { code: 0 }));
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(terminal(&updates), WorkerOutcome::Exited { code: 0 });
    assert!(fixture.released());
}

#[tokio::test]
async fn buffered_input_unread_by_successful_child_fails_task_delivery() {
    let fixture = Fixture::new();
    let (process, mut output) =
        fixture.launch(shell(BUFFERED_INPUT_EXIT), Some(INPUT), limits()).unwrap();
    let error = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap_err();
    assert!(matches!(
        *error.error,
        WorkerError::Operation(Error::Agent {
            operation: agents::WORKER_PROCESS_INPUT_OPERATION,
            ..
        })
    ));
    assert_eq!(error.outcome, Some(WorkerOutcome::Exited { code: 0 }));
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(terminal(&updates), WorkerOutcome::Exited { code: 0 });
    assert!(fixture.released());
}

#[tokio::test]
async fn output_flood_is_truncated_explicitly_without_blocking_child() {
    let fixture = Fixture::new();
    let limits = WorkerProcessLimits { output_updates: MIN_WORKER_OUTPUT_UPDATES, ..limits() };
    let (process, mut output) = fixture.start(&format!("yes a | head -c {FLOOD_BYTES}"), limits);
    let outcome = tokio::time::timeout(WAIT, process.wait()).await.unwrap().unwrap();
    assert_eq!(outcome, WorkerOutcome::Exited { code: 0 });
    let updates = collect(&fixture.service, &mut output).await;
    assert_eq!(updates.len(), MIN_WORKER_OUTPUT_UPDATES);
    assert!(matches!(updates[0], WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, .. }));
    let dropped = match &updates[1] {
        WorkerOutputUpdate::Truncated { dropped_bytes } => dropped_bytes.value(),
        other => panic!("explicit truncation required: {other:?}"),
    };
    assert_eq!(terminal(&updates), outcome);
    let delivered = text(&updates, WorkerStream::Stdout).len();
    assert_eq!(delivered as u64 + dropped, FLOOD_BYTES as u64);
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
        .map(|limits| fixture.launch(shell("exit 0"), Some(INPUT), limits))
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
