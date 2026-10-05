#![cfg(unix)]

use agents::microvm::task_protocol::{GuestTaskProtocol, write_request};
use agents::{
    ContainedFuture, ContainedWorkerBackend, ContainedWorkerSession, GuestTask, LeaseService,
    SystemLeaseClock, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
    WorktreeAuthority, start_owned_process,
};
use std::fs;
use std::io::Cursor;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use git2::{IndexAddOption, Repository, Signature};
use shared_errors::WorkerProcessWaitError;
use shared_errors::{Error, WorkerError};
use shared_errors::{MicroVmSessionId, WorkerResult};
use shared_types::microvm::{SessionEvent, TeardownReport};
use shared_types::remote_workers::WorkerOutcome;
use shared_types::{LocalCheckDefinition, LocalCheckStatus, LocalCheckVerdict};
use tokio::sync::Notify;
use workspace_runtime::local_checks::{
    WorktreeDirectoryIdentity, classify_wait, finish_check, resolve_program, run_local_check_suite,
    run_local_check_suite_with_backend,
};

const PR_ID: &str = "fixture-pr";
const AUTHOR: &str = "GitVane";
const EMAIL: &str = "checks@gitvane.invalid";
const MESSAGE: &str = "fixture";
const FILE_NAME: &str = "tracked.txt";
const FILE_CONTENT: &str = "unchanged\n";
const WORKING_CONTENT: &str = "active checkout change\n";
const ADVISORY_OPERATION: &str = "agent_lease_advisory";
const NONZERO_EXIT: u8 = 7;
const OUTPUT_BURST_COUNT: usize = 100;
const OUTPUT_BURST_PAUSE: &str = "0.02";
const OUTPUT_TAIL: &str = "diagnostic-tail-marker";
const EXECUTABLE_NAME: &str = "check-script";
const EXECUTABLE_ORIGINAL_EXIT: &str = "#!/bin/sh\nexit 0\n";
const EXECUTABLE_REPLACEMENT: &str = "#!/bin/sh\nexit 7\n";
const PINNED_WORKER_TTL: Duration = Duration::from_secs(20);
const PINNED_WORKER_HEARTBEAT: Duration = Duration::from_secs(1);
const PINNED_WORKER_RUNTIME: Duration = Duration::from_secs(10);
const PINNED_WORKER_STOP_WINDOW: Duration = Duration::from_secs(1);
const PINNED_OUTPUT_UPDATES: usize = 8;
const PINNED_WORKER_OWNER: &str = "local-check-test";
const PINNED_WORKER_TASK: &str = "pinned-executable";
const FAKE_SESSION_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DESCENDANT_PROGRAM: &str = "/bin/sleep";
const DESCENDANT_SECONDS: &str = "30";
const FAKE_STOP_WAIT: Duration = Duration::from_secs(5);
const GUEST_ACK: &[u8] = b"ACK1";
const GUEST_EXIT_WITH_RESIDUE: [u8; 6] = [3, 0, 0, 0, 0, 1];

fn guest_frame(payload: &[u8]) -> Vec<u8> {
    let mut frame = u32::try_from(payload.len()).expect("frame length").to_be_bytes().to_vec();
    frame.extend_from_slice(payload);
    frame
}

fn guest_channel() -> Cursor<Vec<u8>> {
    let mut bytes = guest_frame(GUEST_ACK);
    bytes.extend_from_slice(&guest_frame(&GUEST_EXIT_WITH_RESIDUE));
    Cursor::new(bytes)
}

fn fake_session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(FAKE_SESSION_ID.to_owned()).expect("session id")
}

fn clean_report() -> TeardownReport {
    TeardownReport {
        session_id: fake_session_id(),
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    }
}

struct DelayedCheckBackend {
    gate: Arc<Notify>,
    stopping: Arc<AtomicBool>,
    descendant: Arc<Mutex<Child>>,
}

struct DelayedCheckSession {
    gate: Arc<Notify>,
    stopping: Arc<AtomicBool>,
    descendant: Arc<Mutex<Child>>,
    protocol: GuestTaskProtocol,
    channel: Cursor<Vec<u8>>,
    request: Vec<u8>,
}

impl ContainedWorkerSession for DelayedCheckSession {
    fn session_id(&self) -> MicroVmSessionId {
        fake_session_id()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let written = write_request(&mut self.request, task);
        Box::pin(async move {
            written?;
            self.protocol.acknowledge(&mut self.channel)
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async move {
            let (event, residue) = self.protocol.next(&mut self.channel)?;
            assert!(residue);
            Ok(Some(event))
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stopping.store(true, Ordering::Release);
        let gate = Arc::clone(&self.gate);
        let descendant = Arc::clone(&self.descendant);
        Box::pin(async move {
            gate.notified().await;
            let mut child = descendant.lock().expect("descendant lock");
            child.kill().expect("stop descendant");
            child.wait().expect("reap descendant");
            Ok(clean_report())
        })
    }
}

impl ContainedWorkerBackend for DelayedCheckBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        assert_eq!(task.profile().executable(), Path::new("/bin/sh"));
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(fake_session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        let session = DelayedCheckSession {
            gate: Arc::clone(&self.gate),
            stopping: Arc::clone(&self.stopping),
            descendant: Arc::clone(&self.descendant),
            protocol: GuestTaskProtocol::new(),
            channel: guest_channel(),
            request: Vec::new(),
        };
        Box::pin(async move { Ok(Box::new(session) as Box<dyn ContainedWorkerSession>) })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}

struct RejectedAckBackend;

struct RejectedAckSession;

impl ContainedWorkerSession for RejectedAckSession {
    fn session_id(&self) -> MicroVmSessionId {
        fake_session_id()
    }

    fn acknowledge(&mut self, _task: &GuestTask) -> ContainedFuture<'_, ()> {
        Box::pin(async {
            let mut channel = Cursor::new(guest_frame(b"NOPE"));
            GuestTaskProtocol::new().acknowledge(&mut channel)
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async {
            Err(Error::MicroVmRefused {
                stage: shared_errors::MicroVmStage::Stream,
                reason: shared_errors::MicroVmRefusal::InvalidGuestProtocol,
            })
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_report()) })
    }
}

impl ContainedWorkerBackend for RejectedAckBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        agents::microvm::task_protocol::encode_request(task)
            .map(|_| ())
            .map_err(WorkerError::Operation)
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(fake_session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        Box::pin(async { Ok(Box::new(RejectedAckSession) as Box<dyn ContainedWorkerSession>) })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}

#[test]
fn pinned_worktree_identity_rejects_same_path_directory_replacement() {
    let parent = tempfile::tempdir().expect("worktree parent");
    let worktree = parent.path().join("check");
    let replacement = parent.path().join("original");
    fs::create_dir(&worktree).expect("original worktree");
    let identity = WorktreeDirectoryIdentity::capture(&worktree).expect("pin worktree");
    assert!(identity.matches(&worktree));
    fs::rename(&worktree, &replacement).expect("move original worktree");
    fs::create_dir(&worktree).expect("replacement worktree");
    assert!(!identity.matches(&worktree));
}

struct ProcessAuthority(PathBuf);

impl WorktreeAuthority for ProcessAuthority {
    fn canonical_path(&self) -> &Path {
        &self.0
    }

    fn common_repository_path(&self) -> &Path {
        &self.0
    }

    fn validate(&self) -> Result<(), agents::LeaseError> {
        if self.0.is_dir() { Ok(()) } else { Err(agents::LeaseError::AuthorityRefused) }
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
async fn validated_local_check_executable_stays_pinned_after_path_replacement() {
    let directory = tempfile::tempdir().expect("executable directory");
    let executable_path = directory.path().join(EXECUTABLE_NAME);
    fs::write(&executable_path, EXECUTABLE_ORIGINAL_EXIT).expect("write original executable");
    fs::set_permissions(&executable_path, fs::Permissions::from_mode(0o755))
        .expect("make executable");
    let search_path = std::env::join_paths([directory.path()]).expect("encode path");
    let pinned = resolve_program(&search_path, EXECUTABLE_NAME, &[]).expect("validate executable");
    let original_path = directory.path().join("original");
    fs::rename(&executable_path, original_path).expect("replace executable path");
    fs::write(&executable_path, EXECUTABLE_REPLACEMENT).expect("replace executable");
    fs::set_permissions(&executable_path, fs::Permissions::from_mode(0o755))
        .expect("make replacement executable");
    assert_ne!(
        pinned.metadata().expect("pinned executable metadata").ino(),
        fs::metadata(&executable_path).expect("replacement metadata").ino()
    );
    let root = tempfile::tempdir().expect("worker root");
    let canonical = root.path().canonicalize().expect("canonical worker root");
    let service = Arc::new(
        LeaseService::new(1, Arc::new(SystemLeaseClock::default())).expect("lease service"),
    );
    let handle = service
        .register_worktree(Arc::new(ProcessAuthority(canonical)))
        .expect("register worker root");
    let profile =
        WorkerProcessProfile::new_pinned(pinned, Vec::new(), Vec::new()).expect("pinned profile");
    let (process, _output) = start_owned_process(
        service,
        handle,
        PINNED_WORKER_OWNER,
        PINNED_WORKER_TASK,
        WorkerTiming { ttl: PINNED_WORKER_TTL, heartbeat_interval: PINNED_WORKER_HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(profile),
            input: None,
            limits: WorkerProcessLimits {
                max_runtime: PINNED_WORKER_RUNTIME,
                termination_grace: PINNED_WORKER_STOP_WINDOW,
                drain_deadline: PINNED_WORKER_STOP_WINDOW,
                output_updates: PINNED_OUTPUT_UPDATES,
            },
        },
    )
    .expect("start pinned process");
    assert_eq!(
        process.wait().await.expect("wait for pinned process"),
        WorkerOutcome::Exited { code: 0 }
    );
}

struct Fixture {
    directory: tempfile::TempDir,
    head_oid: String,
    index_before: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let repository = Repository::init(directory.path()).expect("fixture repository");
        fs::write(directory.path().join(FILE_NAME), FILE_CONTENT).expect("fixture file");
        let mut index = repository.index().expect("fixture index");
        index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage fixture");
        index.write().expect("write index");
        let tree_oid = index.write_tree().expect("write tree");
        let tree = repository.find_tree(tree_oid).expect("find tree");
        let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
        let head_oid = repository
            .commit(Some("HEAD"), &signature, &signature, MESSAGE, &tree, &[])
            .expect("commit fixture")
            .to_string();
        let index_before = fs::read(repository.path().join("index")).expect("read index");
        fs::write(directory.path().join(FILE_NAME), WORKING_CONTENT).expect("working change");
        Self { directory, head_oid, index_before }
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }

    fn definition(&self, name: &str, script: &str, timeout_secs: u64) -> LocalCheckDefinition {
        LocalCheckDefinition {
            name: name.to_owned(),
            program: "sh".to_owned(),
            args: vec!["-c".to_owned(), script.to_owned()],
            timeout_secs,
        }
    }

    fn assert_untouched_and_cleaned(&self) {
        assert_eq!(
            fs::read_to_string(self.path().join(FILE_NAME)).expect("read tracked file"),
            WORKING_CONTENT
        );
        let repository = Repository::open(self.path()).expect("reopen fixture");
        assert_eq!(
            fs::read(repository.path().join("index")).expect("read index"),
            self.index_before
        );
        let worktrees = repository.worktrees().expect("list worktrees");
        assert_eq!(worktrees.len(), 0, "temporary worktree population");
        let references = repository
            .references()
            .expect("list references")
            .map(|reference| {
                reference.expect("reference").name().expect("reference name").to_owned()
            })
            .collect::<Vec<_>>();
        assert!(!references.is_empty(), "source reference population");
        let temporary_references = references
            .iter()
            .filter(|name| {
                name.starts_with("refs/heads/gitvane/") || name.starts_with("refs/gitvane/")
            })
            .collect::<Vec<_>>();
        assert_eq!(temporary_references.len(), 0, "temporary reference population");
    }
}

#[tokio::test]
async fn configured_checks_refuse_without_a_contained_vm() {
    let fixture = Fixture::new();
    let path = fixture.path().to_str().expect("fixture path");
    let first = run_local_check_suite(
        path,
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("test", "cat >/dev/null; cat tracked.txt", 10)],
    )
    .await
    .expect("first run");
    assert_eq!(first.checks.len(), 1, "first check population");
    assert!(matches!(first.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert_eq!(first.verdict, LocalCheckVerdict::Red { failed: vec!["test".to_owned()] });
    assert!(first.checks[0].output_excerpt.is_empty());

    let second = run_local_check_suite(
        path,
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("lint", "cat >/dev/null; printf fail >&2; exit 7", 10)],
    )
    .await
    .expect("second run");
    assert_eq!(second.checks.len(), 1, "second check population");
    assert!(matches!(second.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert_eq!(second.verdict, LocalCheckVerdict::Red { failed: vec!["lint".to_owned()] });
    let rejected = run_local_check_suite_with_backend(
        path,
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("guest-ack", "exit 0", 10)],
        Some(Arc::new(RejectedAckBackend)),
    )
    .await
    .expect("rejected acknowledgement run");
    assert_eq!(rejected.checks.len(), 1);
    assert!(matches!(rejected.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    fixture.assert_untouched_and_cleaned();
}

#[tokio::test]
async fn missing_vm_local_check_reports_launch_failure_without_spawn() {
    let fixture = Fixture::new();
    let path = fixture.path().to_str().expect("fixture path");
    let script = format!(
        "i=0; while [ \"$i\" -lt {OUTPUT_BURST_COUNT} ]; do printf x; sleep {OUTPUT_BURST_PAUSE}; i=$((i+1)); done; printf {OUTPUT_TAIL}"
    );
    let run = run_local_check_suite(
        path,
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("output", script.as_str(), 10)],
    )
    .await
    .expect("output run");
    assert_eq!(run.checks.len(), 1, "output check population");
    assert!(matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert!(run.checks[0].output_excerpt.is_empty());
    fixture.assert_untouched_and_cleaned();
}

#[tokio::test]
async fn local_check_setsid_descendant_retains_worktree_until_stop() {
    let fixture = Fixture::new();
    let mut command = Command::new(DESCENDANT_PROGRAM);
    command.arg(DESCENDANT_SECONDS);
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
        });
    }
    let descendant = Arc::new(Mutex::new(command.spawn().expect("setsid descendant")));
    let gate = Arc::new(Notify::new());
    let stopping = Arc::new(AtomicBool::new(false));
    let backend: Arc<dyn ContainedWorkerBackend> = Arc::new(DelayedCheckBackend {
        gate: Arc::clone(&gate),
        stopping: Arc::clone(&stopping),
        descendant: Arc::clone(&descendant),
    });
    let path = fixture.path().to_str().expect("fixture path").to_owned();
    let head_oid = fixture.head_oid.clone();
    let definition = fixture.definition("contained", "exit 0", 10);
    let running = tokio::spawn(async move {
        run_local_check_suite_with_backend(&path, PR_ID, &head_oid, vec![definition], Some(backend))
            .await
    });
    tokio::time::timeout(FAKE_STOP_WAIT, async {
        while !stopping.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stop entered");
    let repository = Repository::open(fixture.path()).expect("open fixture");
    assert_eq!(repository.worktrees().expect("worktrees").len(), 1);
    assert!(descendant.lock().expect("descendant lock").try_wait().expect("probe").is_none());
    gate.notify_one();
    let run = running.await.expect("task join").expect("check run");
    assert_eq!(run.checks.len(), 1);
    assert_eq!(run.checks[0].status, LocalCheckStatus::Passed);
    fixture.assert_untouched_and_cleaned();
}

#[tokio::test]
async fn prunable_missing_worktree_does_not_change_vm_refusal() {
    let fixture = Fixture::new();
    let stale_parent = tempfile::tempdir().expect("stale worktree parent");
    let stale_path = stale_parent.path().join("linked");
    let repository = Repository::open(fixture.path()).expect("open fixture");
    repository.worktree("stale", &stale_path, None).expect("create linked worktree");
    fs::remove_dir_all(&stale_path).expect("remove linked worktree directory");
    let worktrees = git_engine::list_worktrees(fixture.path().to_str().expect("fixture path"))
        .expect("list worktrees");
    assert!(!worktrees.is_empty(), "worktree population");
    assert!(worktrees.iter().any(|worktree| worktree.prunable));

    let run = run_local_check_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("test", "cat tracked.txt", 10)],
    )
    .await
    .expect("contained launch refusal");

    assert_eq!(run.checks.len(), 1, "check population");
    assert_eq!(run.verdict, LocalCheckVerdict::Red { failed: vec!["test".to_owned()] });
    assert!(matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
}

#[tokio::test]
async fn sleeping_check_refuses_before_worktree_creation_without_vm() {
    let fixture = Fixture::new();
    let run = run_local_check_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("slow", "sleep 3", 1)],
    )
    .await
    .expect("refused run");
    assert_eq!(run.checks.len(), 1, "refused check population");
    assert!(matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert_eq!(run.verdict, LocalCheckVerdict::Red { failed: vec!["slow".to_owned()] });
    fixture.assert_untouched_and_cleaned();
}

#[test]
fn completed_check_keeps_exit_status_when_advisory_release_fails() {
    let release_error = |outcome| {
        let error = WorkerProcessWaitError {
            outcome: Some(outcome),
            error: WorkerError::Operation(Error::Repo {
                operation: ADVISORY_OPERATION,
                path: None,
                detail: "release failed".to_owned(),
            }),
        };
        classify_wait(Err(error))
    };
    assert_eq!(release_error(WorkerOutcome::Exited { code: 0 }), LocalCheckStatus::Passed);
    assert_eq!(
        release_error(WorkerOutcome::Exited { code: NONZERO_EXIT }),
        LocalCheckStatus::Failed { exit_code: i32::from(NONZERO_EXIT) }
    );
}

#[test]
fn recorded_zero_exit_does_not_pass_after_worker_failure() {
    let failures = [
        WorkerError::StoppingFailed {
            cause: Box::new(WorkerError::Cancelled),
            completion: Box::new(WorkerError::JoinFailed),
        },
        WorkerError::JoinFailed,
        WorkerError::ReleaseFailed {
            cause: Box::new(WorkerError::JoinFailed),
            release: Box::new(WorkerError::Cancelled),
        },
    ];
    let expected = failures.len();
    assert!(expected > 0);
    let actual = failures
        .into_iter()
        .map(|error| {
            classify_wait(Err(WorkerProcessWaitError {
                outcome: Some(WorkerOutcome::Exited { code: 0 }),
                error,
            }))
        })
        .filter(|status| matches!(status, LocalCheckStatus::LaunchFailed { .. }))
        .count();
    assert_eq!(actual, expected);
}

#[test]
fn check_and_cleanup_failures_are_both_preserved() {
    let check =
        Error::Repo { operation: "run_local_check", path: None, detail: "check marker".to_owned() };
    let cleanup = Error::Worktree {
        operation: "remove_local_check_worktree",
        detail: "cleanup marker".to_owned(),
    };
    let error = finish_check(Err(check), Err(cleanup)).expect_err("both failures");
    match error {
        Error::LocalCheckCleanupFailed { check, cleanup } => {
            assert!(check.to_string().contains("check marker"));
            assert!(cleanup.to_string().contains("cleanup marker"));
        }
        other => panic!("wrong error: {other}"),
    }
}

#[tokio::test]
async fn empty_definitions_are_not_run_and_do_not_create_a_worktree() {
    let fixture = Fixture::new();
    let run = run_local_check_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
    )
    .await
    .expect("empty run");
    assert_eq!(run.checks.len(), 0, "empty check population");
    assert_eq!(run.verdict, LocalCheckVerdict::NotRun);
    fixture.assert_untouched_and_cleaned();
}

#[tokio::test]
async fn empty_definitions_reject_an_invalid_head_oid() {
    let fixture = Fixture::new();
    let path = fixture.path().to_str().expect("fixture path");
    let result = run_local_check_suite(path, PR_ID, "invalid", Vec::new()).await;
    assert!(matches!(result, Err(Error::Validation { .. })));
}
