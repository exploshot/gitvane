use agents::{
    ContainedFuture, ContainedWorkerBackend, ContainedWorkerSession, DirectoryIdentity, GuestTask,
    LeaseError, LeaseResult, LeaseService, MAX_WORKER_PROCESS_STOP_WINDOW,
    MIN_WORKER_OUTPUT_UPDATES, OwnedProcess, SystemLeaseClock, WORKER_PROCESS_RUNTIME_OPERATION,
    WorkerAdmission, WorkerOutputReceiver, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerProcessProfile, WorkerStartChecks, WorkerTiming, WorktreeAuthority, WorktreeHandle,
    start_owned_contained_worker, start_owned_process_with_start_check,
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

const WAIT: Duration = Duration::from_secs(20);
const TTL: Duration = Duration::from_secs(20);
const HEARTBEAT: Duration = Duration::from_millis(5);
const RUNTIME: Duration = Duration::from_secs(60);
const SHORT_RUNTIME: Duration = Duration::from_millis(200);
const GRACE: Duration = Duration::from_millis(400);
const TERM_IGNORED_GRACE: Duration = Duration::from_millis(1500);
const GRACE_PROBE: Duration = Duration::from_millis(300);
const DRAIN: Duration = Duration::from_secs(10);
const UPDATES: usize = 64;
const FLOOD_BYTES: usize = 1024 * 1024;
const SUCCESS_EXIT: u8 = 0;
const SHELL: &str = "/bin/sh";
const MISSING_EXECUTABLE: &str = "/nonexistent/gitvane-worker-fixture";
const SEARCH_PATH: &str = "/usr/bin:/bin";
const INPUT: &str = "fixture task input\n";
const RELEASE_FILE: &str = "release";
const STDERR_TEXT: &str = "diagnostic";
const LAUNCH_MARKER: &str = "launched";
const PROBE_WAIT: Duration = Duration::from_secs(8);
const SHORT_DRAIN: Duration = Duration::from_millis(100);
const MONITOR_THREAD: &str = "gitvane-worker-process";
const PANIC_TRIGGER: &str = "monitor-panic-trigger";
const PANIC_RELEASE: &str = "monitor-panic-release";
const PANIC_POLL_SECONDS: &str = "0.01";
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
    root: tempfile::TempDir,
    authority: Arc<Authority>,
    service: Arc<LeaseService>,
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
        start_owned_process_with_start_check(
            WorkerAdmission {
                service: self.service.clone(),
                worktree: self.worktree(),
                owner: "fixture-owner".to_owned(),
                task: "process-task".to_owned(),
                timing: WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
            },
            WorkerProcessLaunch {
                profile: Arc::new(profile),
                input: input.map(|value| WorkerTaskInput::try_from(value.to_owned()).unwrap()),
                limits,
            },
            WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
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
    let (process, _output) = start_owned_process_with_start_check(
        WorkerAdmission {
            service: Arc::clone(&service),
            worktree,
            owner: "fixture-owner".to_owned(),
            task: "before-child-spawn".to_owned(),
            timing: WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&format!(": > {LAUNCH_MARKER}"))),
            input: None,
            limits: limits(),
        },
        WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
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
    let (process, mut output) = start_owned_process_with_start_check(
        WorkerAdmission {
            service: service.clone(),
            worktree,
            owner: "fixture-owner".to_owned(),
            task: "process-task".to_owned(),
            timing: WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        },
        WorkerProcessLaunch {
            profile: Arc::new(shell("echo \"$$\"; exec sleep 60")),
            input: Some(WorkerTaskInput::try_from(INPUT.to_owned()).unwrap()),
            limits: WorkerProcessLimits { drain_deadline: SHORT_DRAIN, ..limits() },
        },
        WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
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
    let (process, mut output) = start_owned_process_with_start_check(
        WorkerAdmission {
            service: service.clone(),
            worktree,
            owner: "fixture-owner".to_owned(),
            task: "process-task".to_owned(),
            timing: WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&script)),
            input: Some(WorkerTaskInput::try_from(INPUT.to_owned()).unwrap()),
            limits: limits(),
        },
        WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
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
    let (process, mut output) = start_owned_process_with_start_check(
        WorkerAdmission {
            service: service.clone(),
            worktree: handle,
            owner: "fixture-owner".to_owned(),
            task: "symlink-swap-task".to_owned(),
            timing: WorkerTiming { ttl: TTL, heartbeat_interval: HEARTBEAT },
        },
        WorkerProcessLaunch {
            profile: Arc::new(shell(&format!("pwd -P; : > {LAUNCH_MARKER}"))),
            input: None,
            limits: limits(),
        },
        WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
    )
    .unwrap();
    entered.recv_timeout(WAIT).unwrap();
    fs::rename(&worktree, &moved).unwrap();
    symlink(&target, &worktree).unwrap();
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
