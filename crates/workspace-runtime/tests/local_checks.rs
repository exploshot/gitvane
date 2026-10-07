#![cfg(unix)]

use agents::microvm::task_protocol::{GuestTaskProtocol, write_request};
use agents::{ContainedFuture, ContainedWorkerBackend, ContainedWorkerSession, GuestTask};
use git2::{IndexAddOption, Repository, Signature, WorktreePruneOptions};
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, WorkerError, WorkerProcessWaitError,
    WorkerResult,
};
use shared_types::microvm::{EventBytes, GuestExit, SessionEvent, TeardownReport};
use shared_types::remote_workers::WorkerOutcome;
use shared_types::{
    LocalCheckDefinition, LocalCheckRun, LocalCheckRunRefusal, LocalCheckStatus, LocalCheckVerdict,
    MAX_LOCAL_CHECK_OUTPUT_BYTES, RunLocalChecksOutcome,
};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Cursor;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use workspace_runtime::local_checks::{
    LocalCheckGuest, WorktreeDirectoryIdentity, classify_wait, finish_check,
    resolve_local_check_programs, run_local_check_suite, run_local_check_suite_contained,
    run_local_check_suite_with_backend, run_review_check_suite_contained,
};

const PR_ID: &str = "fixture-pr";
const AUTHOR: &str = "GitVane";
const EMAIL: &str = "checks@gitvane.invalid";
const MESSAGE: &str = "fixture";
const FILE_NAME: &str = "tracked.txt";
const FILE_CONTENT: &str = "unchanged\n";
const WORKING_CONTENT: &str = "active checkout change\n";
const GUEST_PROGRAM: &str = "/bin/sh";
const SESSION_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TIMEOUT_SECS: u64 = 1;
const NORMAL_TIMEOUT_SECS: u64 = 10;
const WAIT_SECS: u64 = 10;
const POLL_MILLIS: u64 = 10;
const EXIT_SEQUENCE: u64 = 1;
const SUCCESS_EXIT_CODE: i32 = 0;
const GUEST_ACK: &[u8] = b"ACK1";
const GUEST_EXIT_WITH_RESIDUE: [u8; 6] = [3, 0, 0, 0, 0, 1];
const DESCENDANT_PROGRAM: &str = "/bin/sleep";
const DESCENDANT_SECONDS: &str = "30";
const FAKE_STOP_WAIT: Duration = Duration::from_secs(5);
const FAKE_EVENT_WAIT: Duration = Duration::from_secs(5);
const SCRIPT_OPTION: &str = "-c";
const ADVISORY_OPERATION: &str = shared_errors::AGENT_LEASE_ADVISORY_OPERATION;
const NONZERO_EXIT: u8 = 7;
const SECOND_MANIFEST_DIRECTORY: &str = "two";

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
        session_id()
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
            let deadline = Instant::now() + FAKE_EVENT_WAIT;
            let (event, residue) = self.protocol.next(&mut self.channel, deadline)?;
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
            {
                let mut child = descendant.lock().expect("descendant lock");
                child.kill().expect("stop descendant");
                child.wait().expect("reap descendant");
            }
            Ok(clean_report())
        })
    }
}

impl ContainedWorkerBackend for DelayedCheckBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        assert_eq!(task.profile().executable(), Path::new(GUEST_PROGRAM));
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(session_id())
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

struct RejectedAckSession {
    request: Vec<u8>,
}

impl ContainedWorkerSession for RejectedAckSession {
    fn session_id(&self) -> MicroVmSessionId {
        session_id()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let written = write_request(&mut self.request, task);
        Box::pin(async move {
            written?;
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
        Ok(session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        Box::pin(async {
            Ok(Box::new(RejectedAckSession { request: Vec::new() })
                as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}
const FAILURE_EXIT_CODE: i32 = 17;
const OUTPUT_BYTE: u8 = b'x';
const OUTPUT_EXIT_SEQUENCE: u64 = 3;
const OUTPUT_EVENTS: usize = 2;

struct Fixture {
    directory: tempfile::TempDir,
    head_oid: String,
    index_before: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_files(&[])
    }

    fn with_files(files: &[(&str, &str)]) -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let repository = Repository::init(directory.path()).expect("fixture repository");
        fs::write(directory.path().join(FILE_NAME), FILE_CONTENT).expect("fixture file");
        for (name, content) in files {
            let path = directory.path().join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("fixture source directory");
            }
            fs::write(path, content).expect("fixture source");
        }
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

    fn definition(&self, name: &str, program: &str, timeout_secs: u64) -> LocalCheckDefinition {
        LocalCheckDefinition {
            name: name.to_owned(),
            program: program.to_owned(),
            args: Vec::new(),
            timeout_secs,
        }
    }

    fn script_definition(
        &self,
        name: &str,
        script: &str,
        timeout_secs: u64,
    ) -> LocalCheckDefinition {
        LocalCheckDefinition {
            name: name.to_owned(),
            program: "sh".to_owned(),
            args: vec![SCRIPT_OPTION.to_owned(), script.to_owned()],
            timeout_secs,
        }
    }

    fn worktree_count(&self) -> usize {
        Repository::open(self.path())
            .expect("open fixture")
            .worktrees()
            .expect("list worktrees")
            .len()
    }

    fn assert_active_checkout_untouched(&self) {
        assert_eq!(
            fs::read_to_string(self.path().join(FILE_NAME)).expect("tracked file"),
            WORKING_CONTENT
        );
        let repository = Repository::open(self.path()).expect("open fixture");
        assert_eq!(fs::read(repository.path().join("index")).expect("index"), self.index_before);
    }
}

#[tokio::test]
async fn review_start_schedules_dependency_and_linter_checks_with_status_reports() {
    let fixture = Fixture::with_files(&[
        ("Cargo.toml", "[package]\nname = 'fixture'\nversion = '1.0.0'\n"),
        (
            "package.json",
            "{\"name\":\"fixture\",\"version\":\"1.0.0\",\"scripts\":{\"lint\":\"true\"}}",
        ),
    ]);
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let outcome = run_review_check_suite_contained(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
    )
    .await
    .expect("review checks");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    let expected = ["npm-dependencies", "npm-lint", "cargo-dependencies", "cargo-lint"];
    assert_eq!(run.checks.len(), expected.len());
    assert_eq!(run.checks.iter().map(|check| check.name.as_str()).collect::<Vec<_>>(), expected);
    assert!(run.checks.iter().all(|check| check.status == LocalCheckStatus::Passed));
    assert_eq!(run.verdict, LocalCheckVerdict::Green);
    let launches = guest.launches.lock().expect("launches");
    assert_eq!(launches.len(), 2);
    assert!(
        launches
            .iter()
            .any(|args| args.iter().any(|arg| arg.to_string_lossy().contains("cargo clippy")))
    );
    assert!(
        launches
            .iter()
            .any(|args| args.iter().any(|arg| arg.to_string_lossy().contains("npm run lint")))
    );
    assert_eq!(fixture.worktree_count(), 0);
    fixture.assert_active_checkout_untouched();
}

#[tokio::test]
async fn review_start_schedules_every_manifest_and_propagates_failure() {
    let fixture = Fixture::with_files(&[
        ("one/Cargo.toml", "[package]\nname = 'one'\nversion = '1.0.0'\n"),
        ("two/Cargo.toml", "[package]\nname = 'two'\nversion = '1.0.0'\n"),
        ("one/package.json", "{\"name\":\"one\",\"version\":\"1.0.0\"}"),
        ("two/package.json", "{\"name\":\"two\",\"version\":\"1.0.0\"}"),
    ]);
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::FailSecondPackage);
    let outcome = run_review_check_suite_contained(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
    )
    .await
    .expect("review checks");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    assert_eq!(run.checks.len(), 4);
    let launches = guest.launches.lock().expect("launches");
    assert_eq!(launches.len(), 4);
    for script in ["cargo clippy", "npm run lint"] {
        let matching = launches
            .iter()
            .filter(|args| args.iter().any(|arg| arg.to_string_lossy().contains(script)))
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 2);
        let directories = matching
            .iter()
            .map(|args| args.last().expect("manifest directory").to_string_lossy().into_owned())
            .collect::<BTreeSet<_>>();
        assert_eq!(directories, BTreeSet::from(["one".to_owned(), "two".to_owned()]));
    }
    assert!(run.checks.iter().any(|check| {
        check.name == "cargo-lint"
            && check.output_excerpt.contains("one: Passed")
            && check.output_excerpt.contains("two: Failed")
    }));
    assert!(run.checks.iter().any(|check| {
        check.name == "npm-lint"
            && check.output_excerpt.contains("one: Passed")
            && check.output_excerpt.contains("two: Failed")
    }));
    for name in ["cargo-lint", "npm-lint"] {
        assert!(run.checks.iter().any(|check| {
            check.name == name
                && check.status == LocalCheckStatus::Failed { exit_code: i32::from(NONZERO_EXIT) }
        }));
    }
    assert!(matches!(run.verdict, LocalCheckVerdict::Red { .. }));
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn review_start_reports_undetected_ecosystem_and_missing_guest_as_unavailable() {
    let fixture =
        Fixture::with_files(&[("Cargo.toml", "[package]\nname = 'fixture'\nversion = '1.0.0'\n")]);
    let outcome = run_review_check_suite_contained(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        None,
    )
    .await
    .expect("review checks");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    assert_eq!(run.checks.len(), 4);
    assert!(matches!(run.checks[0].status, LocalCheckStatus::Unavailable { .. }));
    assert!(matches!(run.checks[1].status, LocalCheckStatus::Unavailable { .. }));
    assert_eq!(run.checks[2].status, LocalCheckStatus::Passed);
    assert!(matches!(run.checks[3].status, LocalCheckStatus::Unavailable { .. }));
    assert!(matches!(run.verdict, LocalCheckVerdict::Red { .. }));
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn configured_review_checks_do_not_replace_builtin_checks() {
    let fixture =
        Fixture::with_files(&[("Cargo.toml", "[package]\nname = 'fixture'\nversion = '1.0.0'\n")]);
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let outcome = run_review_check_suite_contained(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.script_definition("custom", "true", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("review checks");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    assert_eq!(run.checks.len(), 5);
    assert_eq!(run.checks[4].name, "custom");
    assert_eq!(run.checks[4].status, LocalCheckStatus::Passed);
    assert!(matches!(run.checks[0].status, LocalCheckStatus::Unavailable { .. }));
    assert_eq!(run.checks[2].status, LocalCheckStatus::Passed);
    assert_eq!(run.checks[3].status, LocalCheckStatus::Passed);
}

#[tokio::test]
async fn dependency_without_lockfile_is_reported_unavailable() {
    let fixture = Fixture::with_files(&[(
        "Cargo.toml",
        "[package]\nname = 'fixture'\nversion = '1.0.0'\n[dependencies]\nserde = '1.0'\n",
    )]);
    let outcome = run_review_check_suite_contained(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        None,
    )
    .await
    .expect("review checks");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    assert_eq!(run.checks.len(), 4);
    assert_eq!(run.checks[2].name, "cargo-dependencies");
    assert!(matches!(run.checks[2].status, LocalCheckStatus::Unavailable { .. }));
    assert!(run.checks[2].output_excerpt.contains("1 dependencies inspected"));
}

#[tokio::test]
async fn missing_repository_reports_unavailable_checks() {
    let fixture = Fixture::new();
    let missing = fixture.path().join("missing");
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let outcome = run_review_check_suite_contained(
        missing.to_str().expect("missing path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.script_definition("custom", "true", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("unavailable review report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    assert_eq!(run.checks.len(), 5);
    assert!(
        run.checks.iter().all(|check| matches!(check.status, LocalCheckStatus::Unavailable { .. }))
    );
    assert_eq!(fixture.worktree_count(), 0);
    assert!(guest.launches.lock().expect("launches").is_empty());
}

#[derive(Clone, Copy)]
enum Mode {
    Exit,
    FailSecondPackage,
    FailedOutput,
    BootFailure,
    HandshakeFailure,
    StreamRefusal,
    Hang,
    UncertainStop,
}

struct FakeGuest {
    program: Option<PathBuf>,
    mode: Mode,
    launches: Arc<Mutex<Vec<Vec<OsString>>>>,
    stopping: Arc<AtomicBool>,
    stop_gate: Arc<Notify>,
    attempted: Arc<AtomicBool>,
}

impl FakeGuest {
    fn new(program: Option<&str>, mode: Mode) -> Self {
        Self {
            program: program.map(PathBuf::from),
            mode,
            launches: Arc::new(Mutex::new(Vec::new())),
            stopping: Arc::new(AtomicBool::new(false)),
            stop_gate: Arc::new(Notify::new()),
            attempted: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl LocalCheckGuest for FakeGuest {
    fn program_path(&self, program: &str) -> Option<PathBuf> {
        if program == "sh" { self.program.clone() } else { None }
    }

    fn backend(
        &self,
        worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, Error> {
        assert!(worktree_directory.metadata().expect("pinned worktree").is_dir());
        Ok(Arc::new(FakeBackend {
            mode: self.mode,
            launches: Arc::clone(&self.launches),
            stopping: Arc::clone(&self.stopping),
            stop_gate: Arc::clone(&self.stop_gate),
            attempted: Arc::clone(&self.attempted),
        }))
    }
}

struct FakeBackend {
    mode: Mode,
    launches: Arc<Mutex<Vec<Vec<OsString>>>>,
    stopping: Arc<AtomicBool>,
    stop_gate: Arc<Notify>,
    attempted: Arc<AtomicBool>,
}

impl ContainedWorkerBackend for FakeBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        assert_eq!(task.profile().executable(), Path::new(GUEST_PROGRAM));
        self.launches.lock().expect("launches").push(task.profile().arguments().to_vec());
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        if matches!(self.mode, Mode::BootFailure) {
            return Box::pin(async {
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Boot,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                })
            });
        }
        let session = FakeSession {
            mode: self.mode,
            stopping: Arc::clone(&self.stopping),
            stop_gate: Arc::clone(&self.stop_gate),
            request: Vec::new(),
            attempted: Arc::clone(&self.attempted),
            sequence: 0,
            fail: false,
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

struct FakeSession {
    mode: Mode,
    stopping: Arc<AtomicBool>,
    stop_gate: Arc<Notify>,
    request: Vec<u8>,
    attempted: Arc<AtomicBool>,
    sequence: usize,
    fail: bool,
}

impl ContainedWorkerSession for FakeSession {
    fn session_id(&self) -> MicroVmSessionId {
        session_id()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let written = write_request(&mut self.request, task);
        if matches!(self.mode, Mode::FailSecondPackage) {
            self.fail =
                task.profile().arguments().last().is_some_and(|directory| {
                    directory.to_string_lossy() == SECOND_MANIFEST_DIRECTORY
                });
        }
        if matches!(self.mode, Mode::HandshakeFailure) {
            return Box::pin(async move {
                written?;
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Handshake,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                })
            });
        }
        if matches!(self.mode, Mode::StreamRefusal) {
            self.attempted.store(true, Ordering::Release);
            return Box::pin(async move {
                written?;
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Stream,
                    reason: MicroVmRefusal::UnsafeWorktree,
                })
            });
        }
        Box::pin(async move { written })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        if matches!(self.mode, Mode::FailedOutput) {
            self.sequence += 1;
            let sequence = self.sequence;
            if sequence <= OUTPUT_EVENTS {
                return Box::pin(async move {
                    Ok(Some(SessionEvent::Stdout {
                        sequence: sequence as u64,
                        bytes: EventBytes::try_from(vec![
                            OUTPUT_BYTE;
                            MAX_LOCAL_CHECK_OUTPUT_BYTES
                        ])?,
                    }))
                });
            }
            return Box::pin(async {
                Ok(Some(SessionEvent::Exited {
                    sequence: OUTPUT_EXIT_SEQUENCE,
                    outcome: GuestExit::Code { code: FAILURE_EXIT_CODE },
                }))
            });
        }
        match self.mode {
            Mode::Exit | Mode::UncertainStop => Box::pin(async {
                Ok(Some(SessionEvent::Exited {
                    sequence: EXIT_SEQUENCE,
                    outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE },
                }))
            }),
            Mode::FailSecondPackage => {
                let code = if self.fail { i32::from(NONZERO_EXIT) } else { SUCCESS_EXIT_CODE };
                Box::pin(async move {
                    Ok(Some(SessionEvent::Exited {
                        sequence: EXIT_SEQUENCE,
                        outcome: GuestExit::Code { code },
                    }))
                })
            }
            Mode::Hang => Box::pin(async { std::future::pending().await }),
            Mode::FailedOutput
            | Mode::BootFailure
            | Mode::HandshakeFailure
            | Mode::StreamRefusal => unreachable!(),
        }
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stopping.store(true, Ordering::Release);
        let mode = self.mode;
        let gate = Arc::clone(&self.stop_gate);
        Box::pin(async move {
            if matches!(mode, Mode::Hang) {
                gate.notified().await;
            }
            let mut report = clean_report();
            if matches!(mode, Mode::UncertainStop) {
                report.mounts_released = false;
            }
            Ok(report)
        })
    }
}

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id")
}

fn clean_report() -> TeardownReport {
    TeardownReport {
        session_id: session_id(),
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    }
}

async fn run_suite(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
    guest: Option<&dyn LocalCheckGuest>,
) -> Result<LocalCheckRun, Error> {
    let checks = resolve_local_check_programs(definitions, guest);
    match run_local_check_suite_contained(repo_path, pr_id, head_oid, checks, guest).await? {
        RunLocalChecksOutcome::Started { run } => Ok(run),
        RunLocalChecksOutcome::Refused { reason } => panic!("unexpected refusal: {reason:?}"),
    }
}

#[tokio::test]
async fn unsupported_check_is_typed_refusal() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(None, Mode::Exit);
    let checks = resolve_local_check_programs(
        vec![fixture.definition("unsupported", "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    );
    let outcome = run_local_check_suite_contained(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        checks,
        Some(&guest),
    )
    .await
    .expect("outcome");
    assert_eq!(
        outcome,
        RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::GuestTaskUnsupported }
    );
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn missing_guest_is_typed_refusal() {
    let fixture = Fixture::new();
    let checks = resolve_local_check_programs(
        vec![fixture.definition("missing", "sh", NORMAL_TIMEOUT_SECS)],
        None,
    );
    let outcome = run_local_check_suite_contained(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        checks,
        None,
    )
    .await
    .expect("outcome");
    assert_eq!(
        outcome,
        RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::VmUnavailable }
    );
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn relative_guest_program_is_refused_before_worktree_creation() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some("relative/sh"), Mode::Exit);
    let checks = resolve_local_check_programs(
        vec![fixture.definition("relative", "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    );
    let outcome = run_local_check_suite_contained(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        checks,
        Some(&guest),
    )
    .await
    .expect("outcome");
    assert_eq!(
        outcome,
        RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::GuestTaskUnsupported }
    );
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn timeout_waits_for_vm_teardown() {
    let fixture = Fixture::new();
    let guest = Arc::new(FakeGuest::new(Some(GUEST_PROGRAM), Mode::Hang));
    let path = fixture.path().to_str().expect("path").to_owned();
    let head = fixture.head_oid.clone();
    let stopping = Arc::clone(&guest.stopping);
    let gate = Arc::clone(&guest.stop_gate);
    let run = tokio::spawn(async move {
        run_suite(
            &path,
            PR_ID,
            &head,
            vec![LocalCheckDefinition {
                name: "slow".to_owned(),
                program: "sh".to_owned(),
                args: Vec::new(),
                timeout_secs: TIMEOUT_SECS,
            }],
            Some(guest.as_ref()),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(WAIT_SECS), async {
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    })
    .await
    .expect("VM stop began");
    assert_eq!(fixture.worktree_count(), 1);
    assert!(!run.is_finished());
    gate.notify_one();
    let result = run.await.expect("join").expect("run");
    assert_eq!(result.checks.len(), 1);
    assert_eq!(result.checks[0].status, LocalCheckStatus::TimedOut);
    assert_eq!(fixture.worktree_count(), 0);
    fixture.assert_active_checkout_untouched();
}

#[tokio::test]
async fn contained_check_preserves_success_and_cleans_worktree() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let run = run_suite(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("success", "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("run");
    assert_eq!(run.checks.len(), 1);
    assert_eq!(run.checks[0].status, LocalCheckStatus::Passed);
    assert_eq!(run.verdict, LocalCheckVerdict::Green);
    assert_eq!(fixture.worktree_count(), 0);
    fixture.assert_active_checkout_untouched();
}

#[tokio::test]
async fn contained_check_preserves_nonzero_exit_and_bounds_drained_output() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::FailedOutput);
    let run = run_suite(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("failure", "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("run");
    assert_eq!(run.checks.len(), 1);
    assert_eq!(run.checks[0].status, LocalCheckStatus::Failed { exit_code: FAILURE_EXIT_CODE });
    assert_eq!(run.checks[0].output_excerpt.len(), MAX_LOCAL_CHECK_OUTPUT_BYTES);
    assert!(run.checks[0].output_excerpt.bytes().all(|byte| byte == OUTPUT_BYTE));
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn boot_failure_with_confirmed_teardown_removes_check_worktree() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::BootFailure);
    let run = run_suite(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("boot", "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("run");
    assert_eq!(run.checks.len(), 1);
    assert!(matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn handshake_failure_with_confirmed_teardown_removes_check_worktree() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::HandshakeFailure);
    let run = run_suite(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("handshake", "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("run");
    assert_eq!(run.checks.len(), 1);
    assert!(matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn uncertain_stop_retains_check_worktree() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::UncertainStop);
    let run = run_suite(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("uncertain", "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("run");
    assert_eq!(run.checks.len(), 1);
    assert!(matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert_eq!(fixture.worktree_count(), 1);
    let repository = Repository::open(fixture.path()).expect("open fixture");
    let worktrees = repository.worktrees().expect("list retained worktrees");
    assert_eq!(worktrees.len(), 1);
    let name =
        worktrees.get(0).expect("read retained worktree name").expect("retained worktree name");
    let worktree = repository.find_worktree(name).expect("retained worktree");
    assert!(worktree.path().is_dir());
    fixture.assert_active_checkout_untouched();
    fs::remove_dir_all(worktree.path()).expect("remove fake retained worktree");
    let mut options = WorktreePruneOptions::new();
    options.valid(true).working_tree(false);
    worktree.prune(Some(&mut options)).expect("prune fake worktree");
}

#[tokio::test]
async fn fake_guest_stream_refusal_becomes_launch_failed() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::StreamRefusal);
    let run = run_suite(
        fixture.path().to_str().expect("path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("refused", "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("run");
    assert_eq!(run.checks.len(), 1);
    assert!(
        matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { ref reason } if reason.contains(&MicroVmRefusal::UnsafeWorktree.to_string()))
    );
    assert!(guest.attempted.load(Ordering::Acquire));
    assert_eq!(fixture.worktree_count(), 0);
}

#[test]
fn pinned_worktree_identity_rejects_same_path_directory_replacement() {
    let parent = tempfile::tempdir().expect("parent");
    let worktree = parent.path().join("check");
    let replacement = parent.path().join("original");
    fs::create_dir(&worktree).expect("worktree");
    let identity = WorktreeDirectoryIdentity::capture(&worktree).expect("identity");
    assert!(identity.matches(&worktree));
    fs::rename(&worktree, &replacement).expect("rename");
    fs::create_dir(&worktree).expect("replacement");
    assert!(!identity.matches(&worktree));
}

#[test]
fn check_and_cleanup_failures_are_both_preserved() {
    let check = Error::Repo { operation: "check", path: None, detail: "check marker".to_owned() };
    let cleanup = Error::Worktree { operation: "remove", detail: "cleanup marker".to_owned() };
    let error = finish_check(Err(check), Err(cleanup)).expect_err("both failures");
    assert!(matches!(error, Error::LocalCheckCleanupFailed { .. }));
}

#[test]
fn completed_check_keeps_exit_status_when_advisory_release_fails() {
    let release_error = |outcome| {
        classify_wait(Err(WorkerProcessWaitError {
            outcome: Some(outcome),
            error: WorkerError::Operation(Error::Repo {
                operation: ADVISORY_OPERATION,
                path: None,
                detail: "release failed".to_owned(),
            }),
        }))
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

#[tokio::test]
async fn configured_checks_refuse_without_a_contained_vm() {
    let fixture = Fixture::new();
    let path = fixture.path().to_str().expect("fixture path");
    let definitions = [
        fixture.script_definition("test", "cat >/dev/null; cat tracked.txt", NORMAL_TIMEOUT_SECS),
        fixture.script_definition(
            "lint",
            "cat >/dev/null; printf fail >&2; exit 7",
            NORMAL_TIMEOUT_SECS,
        ),
    ];
    assert!(!definitions.is_empty());
    for definition in definitions {
        let outcome = run_local_check_suite(path, PR_ID, &fixture.head_oid, vec![definition])
            .await
            .expect("refusal");
        assert_eq!(
            outcome,
            RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::VmUnavailable }
        );
    }

    let outcome = run_local_check_suite_with_backend(
        path,
        PR_ID,
        &fixture.head_oid,
        vec![fixture.script_definition("guest-ack", "exit 0", NORMAL_TIMEOUT_SECS)],
        Some(Arc::new(RejectedAckBackend)),
    )
    .await
    .expect("rejected acknowledgement run");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected started run");
    };
    assert_eq!(run.checks.len(), 1);
    assert!(matches!(run.checks[0].status, LocalCheckStatus::LaunchFailed { .. }));
    assert_eq!(fixture.worktree_count(), 0);
    fixture.assert_active_checkout_untouched();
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
    let definition = fixture.script_definition("contained", "exit 0", NORMAL_TIMEOUT_SECS);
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
    let outcome = running.await.expect("task join").expect("check run");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected started run");
    };
    assert_eq!(run.checks.len(), 1);
    assert_eq!(run.checks[0].status, LocalCheckStatus::Passed);
    assert_eq!(fixture.worktree_count(), 0);
    fixture.assert_active_checkout_untouched();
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

    let outcome = run_local_check_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.script_definition("test", "cat tracked.txt", NORMAL_TIMEOUT_SECS)],
    )
    .await
    .expect("contained launch refusal");

    assert_eq!(
        outcome,
        RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::VmUnavailable }
    );
}

#[tokio::test]
async fn empty_definitions_are_not_run_and_do_not_create_a_worktree() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let run = run_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
    )
    .await
    .expect("empty run");
    assert_eq!(run.checks.len(), 0, "empty check population");
    assert_eq!(run.verdict, LocalCheckVerdict::NotRun);
    assert_eq!(fixture.worktree_count(), 0);
    fixture.assert_active_checkout_untouched();
}

#[tokio::test]
async fn empty_definitions_reject_an_invalid_head_oid() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let path = fixture.path().to_str().expect("fixture path");
    let checks = resolve_local_check_programs(Vec::new(), Some(&guest));
    let result =
        run_local_check_suite_contained(path, PR_ID, "invalid", checks, Some(&guest)).await;
    assert!(matches!(result, Err(Error::Validation { .. })));
}
