#![cfg(unix)]

use agents::microvm::task_protocol::{GuestTaskProtocol, write_request};
use agents::{ContainedFuture, ContainedWorkerBackend, ContainedWorkerSession, GuestTask};
use base64::Engine;
use git2::{IndexAddOption, Repository, Signature, WorktreePruneOptions};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use shared_errors::microvm::ResidueKind;
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, TeardownResidue, WorkerError,
    WorkerProcessWaitError, WorkerResult,
};
use shared_types::microvm::{EventBytes, GuestExit, SessionEvent, TeardownReport};
use shared_types::remote_workers::{WorkerOutcome, WorkerSignal};
use shared_types::{
    BUILTIN_LOCAL_CHECK_RESULTS, ListLocalCheckDefinitionsRequest, LocalCheckDefinition,
    LocalCheckRun, LocalCheckRunRefusal, LocalCheckStatus, LocalCheckVerdict, LocalCommitOid,
    LocalPullRequestId, LocalRepositoryIdentity, MAX_LOCAL_CHECK_DEFINITIONS,
    MAX_LOCAL_CHECK_OUTPUT_BYTES, MAX_LOCAL_CHECK_RUN_RESULTS, PutLocalCheckDefinitionRequest,
    RunLocalChecksOutcome, RunLocalChecksRequest,
};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::future::Future;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};
use workspace_runtime::flow_execution::{self, FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::local_checks::{
    BackendGuest, LocalCheckGuest, LocalCheckMutationFuture, LocalCheckMutationGate,
    ReviewDependencySources, WorktreeDirectoryIdentity, classify_wait, finish_check,
    list_local_check_definitions, put_local_check_definition, resolve_local_check_programs,
    run_flow_check_suite_contained, run_local_check_suite, run_local_check_suite_contained,
    run_local_check_suite_with_backend, run_review_check_suite_contained,
    run_review_check_suite_contained_with_gate, run_review_check_suite_with_sources,
    run_review_check_suite_with_sources_and_checkpoint, unavailable_review_check_suite,
};
use workspace_runtime::local_review_quality::run_checks_with_gate;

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
const CHECKPOINTS_BEFORE_SECOND_REVIEW_CHECK: usize = 2;
const SCRIPT_OPTION: &str = "-c";
const ADVISORY_OPERATION: &str = shared_errors::AGENT_LEASE_ADVISORY_OPERATION;
const NONZERO_EXIT: u8 = 7;
const SECOND_MANIFEST_DIRECTORY: &str = "two";
const GUEST_WORKTREE_PREFIX: &str = "/worktree/";
const TEST_REGISTRY_ID: &str = "index.crates.io-fixture";
const TEST_CRATE: &str = "serde-1.0.0";
const UNRELATED_CRATE: &str = "other-1.0.0";
const CARGO_NET_OFFLINE_ENV: &str = "CARGO_NET_OFFLINE";
const CARGO_NETWORK_ENABLED: &str = "false";
const CANCELLED_EVENT_OUTPUT: &[u8] = b"guest lint started\n";
const UNSUPPORTED_PROGRAM_CASES: usize = 2;
const FLOW_FAILED_CHECK: &str = "flow-proof";
const FLOW_PASSED_CHECK: &str = "passing-check";
const FLOW_SINGLE_CHECK_FLOOR: usize = 1;
const FLOW_MIXED_CHECK_FLOOR: usize = 2;
const FLOW_GATE_VERSION: u32 = 1;
const FLOW_GATE_TIME: i64 = 1;
const FLOW_GATE_AUTHOR_ATTEMPT: u32 = 1;
const FLOW_GATE_AUTHOR_OUTCOME: &str = "completed";
const FLOW_GATE_WORKERS: usize = 1;
const FLOW_GATE_TARGET: &str = "HEAD";
const FLOW_GATE_FAILED: &str = "failed";
const FLOW_GATE_LABEL: &str = "check diagnostics";
const FLOW_CHECK_OUTPUT_COMMAND: &str = "printf 'check output\\n'";
const FLOW_REASON_CHARACTER: char = '界';
const FLOW_REASON_PREFIX: &str = "launch refused: ";
const FLOW_REASON_PADDING: char = 'x';
const TEARDOWN_CASE_FLOOR: usize = 15;
const UNKNOWN_OUTCOME_CASE_FLOOR: usize = 3;
const TERMINATION_SIGNAL: u8 = 15;
const NATIVE_FORCED_STOP_EXIT_BUDGET: Duration = Duration::from_secs(10);

#[tokio::test]
async fn saved_check_programs_match_production_guest_resolution() {
    let root = tempfile::tempdir().expect("definition fixture");
    let repository = root.path().join("repository");
    Repository::init(&repository).expect("definition repository");
    let repository_path = repository.to_str().expect("repository path").to_owned();
    let store = store::open_app_sql_store(&root.path().join("data")).expect("definition store");
    let guest = BackendGuest::new(Arc::new(RejectedAckBackend));
    let definition = LocalCheckDefinition {
        name: "lint".to_owned(),
        program: "sh".to_owned(),
        args: vec![SCRIPT_OPTION.to_owned(), "true".to_owned()],
        timeout_secs: NORMAL_TIMEOUT_SECS,
    };
    put_local_check_definition(
        &store,
        PutLocalCheckDefinitionRequest {
            repository_path: repository_path.clone(),
            definition: definition.clone(),
        },
    )
    .await
    .expect("supported program saved");
    let saved = list_local_check_definitions(
        &store,
        ListLocalCheckDefinitionsRequest { repository_path: repository_path.clone() },
    )
    .await
    .expect("saved definitions");
    assert!(!saved.is_empty());
    assert_eq!(saved, vec![definition.clone()]);
    assert_eq!(guest.program_path(&definition.program), Some(PathBuf::from(GUEST_PROGRAM)));
    let resolved = resolve_local_check_programs(saved, Some(&guest)).expect("supported resolution");
    assert!(!resolved.is_empty());
    assert_eq!(resolved.len(), 1);
    let mut rejected = 0;
    for program in ["cargo", "other"] {
        let unsupported =
            LocalCheckDefinition { program: program.to_owned(), ..definition.clone() };
        let error = put_local_check_definition(
            &store,
            PutLocalCheckDefinitionRequest {
                repository_path: repository_path.clone(),
                definition: unsupported.clone(),
            },
        )
        .await
        .expect_err("unsupported program refused at set time");
        let Error::Validation { reason } = error else {
            panic!("typed validation error expected");
        };
        assert!(reason.contains(&format!("{:?}", definition.name)));
        assert!(reason.contains(&format!("{program:?}")));
        assert!(reason.contains("use \"sh\" instead"));
        assert_eq!(guest.program_path(program), None);
        assert!(matches!(
            resolve_local_check_programs(vec![unsupported], Some(&guest)),
            Err(LocalCheckRunRefusal::GuestTaskUnsupported)
        ));
        rejected += 1;
    }
    assert!(rejected >= UNSUPPORTED_PROGRAM_CASES);
    let preserved =
        list_local_check_definitions(&store, ListLocalCheckDefinitionsRequest { repository_path })
            .await
            .expect("supported definition preserved");
    assert!(!preserved.is_empty());
    assert_eq!(preserved, vec![definition]);
}

struct CleanupUnavailableGate {
    path: PathBuf,
}

impl LocalCheckMutationGate for CleanupUnavailableGate {
    fn create<'a>(
        &'a self,
        repo_path: &'a str,
        head_oid: &'a str,
    ) -> LocalCheckMutationFuture<'a, git_engine::LocalCheckWorktree> {
        Box::pin(async move {
            git_engine::create_local_check_worktree(
                repo_path,
                head_oid,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
        })
    }

    fn remove(&self, worktree: git_engine::LocalCheckWorktree) -> LocalCheckMutationFuture<'_, ()> {
        Box::pin(async move {
            worktree.remove()?;
            Err(Error::RepositoryPathUnavailable { path: self.path.clone() })
        })
    }
}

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
const LINT_EXIT_SEQUENCE: u64 = 2;
const GUEST_DEPENDENCY_EXIT: i32 = 126;
const GUEST_COMMAND_EXIT: i32 = 127;
const SHIM_EXECUTABLE_MODE: u32 = 0o700;
const NPM_SHIM: &str = "#!/bin/sh\ncase \"$1\" in\n  ls) case \"$PWD\" in */packages/fixture-helper) true ;; *) test -L node_modules/fixture-helper && test -f node_modules/fixture-helper/index.js ;; esac ;;\n  run) test \"$2\" = lint && case \"$PWD\" in */packages/fixture-helper) printf 'npm helper lint executed\\n' ;; *) grep -q 'exports.answer = 42' node_modules/fixture-helper/index.js && printf 'npm lint executed\\n' && printf 'exports.answer = 0\\n' > node_modules/fixture-helper/index.js ;; esac ;;\n  *) false ;;\nesac\n";
const NPM_REGISTRY_SHIM: &str = "#!/bin/sh\ncase \"$1\" in\n  ci) test \"$2\" = --offline && test \"$3\" = --ignore-scripts && test \"$4\" = --cache && test -d \"$5/_cacache/content-v2\" ;;\n  ls) test \"$2\" = --offline ;;\n  run) test \"$2\" = lint && printf 'registry lint executed\\n' ;;\n  *) false ;;\nesac\n";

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

    fn commit_all(&mut self) {
        let repository = Repository::open(self.path()).expect("open fixture");
        fs::write(self.path().join(FILE_NAME), FILE_CONTENT).expect("restore tracked fixture");
        let mut index = repository.index().expect("fixture index");
        index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage fixture");
        index.write().expect("write fixture index");
        let tree = repository.find_tree(index.write_tree().expect("fixture tree")).expect("tree");
        let parent = repository.head().expect("head").peel_to_commit().expect("parent");
        let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
        self.head_oid = repository
            .commit(Some("HEAD"), &signature, &signature, MESSAGE, &tree, &[&parent])
            .expect("commit fixture")
            .to_string();
        self.index_before = fs::read(repository.path().join("index")).expect("read index");
        fs::write(self.path().join(FILE_NAME), WORKING_CONTENT).expect("working change");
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
async fn gated_review_quality_checks_publish_builtin_results_under_common_identity() {
    let mut fixture = Fixture::new();
    let base = fixture.head_oid.clone();
    fixture.commit_all();
    let repository_path = fixture.path().to_str().expect("repository path");
    let created = git_engine::create_local_pull_request(
        repository_path,
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(PR_ID).expect("pull request id"),
            title: "Quality".to_owned(),
            base,
            head: fixture.head_oid.clone(),
        },
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .expect("create review");
    assert!(matches!(created, git_engine::CreateLocalPullRequestOutcome::Created(_)));
    let data = tempfile::tempdir().expect("store directory");
    let store = store::open_app_sql_store(data.path()).expect("store");
    let common = data.path().join("canonical-common");
    let request = RunLocalChecksRequest {
        repository_path: repository_path.to_owned(),
        id: LocalPullRequestId::new(PR_ID),
        expected_head_oid: LocalCommitOid::new(fixture.head_oid.clone()),
    };
    let checkpoints = AtomicUsize::new(0);
    let outcome = run_checks_with_gate(
        fixture.path(),
        &common,
        &store,
        request.clone(),
        None,
        &|| {
            checkpoints.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
        None,
    )
    .await
    .expect("review checks");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review check run")
    };
    assert_eq!(run.checks.len(), BUILTIN_LOCAL_CHECK_RESULTS);
    assert!(checkpoints.load(Ordering::SeqCst) > 0);
    let latest = store
        .latest_local_check_run(
            LocalRepositoryIdentity::new(common.to_str().expect("common path")),
            request.id,
            request.expected_head_oid,
        )
        .await
        .expect("latest check run");
    assert_eq!(latest, Some(run));
}

const REVIEW_MANIFEST_FLOOR: usize = 2;
const REVIEW_MANIFEST_STEP: usize = 1;
const REVIEW_LINT_NAME: &str = "cargo-lint";
const REVIEW_MANIFEST_NAME: &str = "Cargo.toml";
const REVIEW_MANIFEST_CONTENT: &str = "[package]\nname = 'fixture'\nversion = '1.0.0'\n";
const REVIEW_FIXTURE_INVALID: &str = "invalid review aggregation fixture";

struct OrderedReviewGuest {
    modes: Vec<Mode>,
    launches: AtomicUsize,
}

impl LocalCheckGuest for OrderedReviewGuest {
    fn program_path(&self, program: &str) -> Option<PathBuf> {
        FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit).program_path(program)
    }

    fn backend(
        &self,
        worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, Error> {
        let index = self.launches.fetch_add(REVIEW_MANIFEST_STEP, Ordering::SeqCst);
        let mode = self.modes.get(index).ok_or_else(review_fixture_error)?;
        FakeGuest::new(Some(GUEST_PROGRAM), *mode).backend(worktree_directory)
    }
}

fn review_fixture_error() -> Error {
    Error::Validation { reason: REVIEW_FIXTURE_INVALID.to_owned() }
}

async fn assert_review_preserves_teardown(modes: Vec<Mode>) -> Result<(), Error> {
    let manifests = modes
        .iter()
        .enumerate()
        .map(|(index, _)| format!("{index}/{REVIEW_MANIFEST_NAME}"))
        .collect::<Vec<_>>();
    let files =
        manifests.iter().map(|path| (path.as_str(), REVIEW_MANIFEST_CONTENT)).collect::<Vec<_>>();
    let fixture = Fixture::with_files(&files);
    let guest = OrderedReviewGuest { modes, launches: AtomicUsize::new(0) };
    let outcome = run_review_check_suite_with_sources(
        fixture.path().to_str().ok_or_else(review_fixture_error)?,
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
        &ReviewDependencySources::new(None),
    )
    .await?;
    let RunLocalChecksOutcome::Started { run } = outcome else {
        return Err(review_fixture_error());
    };
    let launches = guest.launches.load(Ordering::SeqCst);
    assert!(launches >= REVIEW_MANIFEST_FLOOR);
    assert_eq!(launches, guest.modes.len());
    assert!(run.checks.len() >= BUILTIN_LOCAL_CHECK_RESULTS);
    let lint = run
        .checks
        .iter()
        .find(|check| check.name == REVIEW_LINT_NAME)
        .ok_or_else(review_fixture_error)?;
    let LocalCheckStatus::TeardownFailed { residue, .. } = &lint.status else {
        return Err(review_fixture_error());
    };
    assert!(residue.len() >= FLOW_SINGLE_CHECK_FLOOR);
    assert_eq!(
        lint.status,
        LocalCheckStatus::TeardownFailed {
            exit_code: SUCCESS_EXIT_CODE,
            session_id: session_id(),
            residue: vm_residue(),
        }
    );
    let LocalCheckVerdict::Red { failed } = &run.verdict else {
        return Err(review_fixture_error());
    };
    assert!(failed.len() >= FLOW_SINGLE_CHECK_FLOOR);
    assert!(failed.iter().any(|name| name == REVIEW_LINT_NAME));
    remove_retained_check_worktrees(&fixture);
    Ok(())
}

#[tokio::test]
async fn review_teardown_before_failed_preserves_evidence() -> Result<(), Error> {
    assert_review_preserves_teardown(vec![
        Mode::ExitWithResidue(SUCCESS_EXIT_CODE),
        Mode::LintExit(FAILURE_EXIT_CODE),
    ])
    .await
}

#[tokio::test]
async fn review_teardown_after_failed_preserves_evidence() -> Result<(), Error> {
    assert_review_preserves_teardown(vec![
        Mode::LintExit(FAILURE_EXIT_CODE),
        Mode::ExitWithResidue(SUCCESS_EXIT_CODE),
    ])
    .await
}

#[tokio::test]
async fn review_teardown_after_passed_preserves_evidence_through_failure() -> Result<(), Error> {
    assert_review_preserves_teardown(vec![
        Mode::Exit,
        Mode::ExitWithResidue(SUCCESS_EXIT_CODE),
        Mode::LintExit(FAILURE_EXIT_CODE),
    ])
    .await
}

#[tokio::test]
async fn review_start_schedules_every_manifest_and_propagates_failure() {
    let fixture = Fixture::with_files(&[
        ("one/Cargo.toml", "[package]\nname = 'one'\nversion = '1.0.0'\n"),
        ("two/Cargo.toml", "[package]\nname = 'two'\nversion = '1.0.0'\n"),
        (
            "one/package.json",
            "{\"name\":\"one\",\"version\":\"1.0.0\",\"scripts\":{\"lint\":\"true\"}}",
        ),
        (
            "two/package.json",
            "{\"name\":\"two\",\"version\":\"1.0.0\",\"scripts\":{\"lint\":\"true\"}}",
        ),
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
            .map(|args| {
                args.iter().rev().nth(1).expect("manifest directory").to_string_lossy().into_owned()
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(directories, BTreeSet::from(["one".to_owned(), "two".to_owned()]));
    }
    assert!(run.checks.iter().any(|check| {
        check.name == "cargo-lint"
            && check.output_excerpt.contains("one: passed")
            && check.output_excerpt.contains("two: failed with exit code")
    }));
    assert!(run.checks.iter().any(|check| {
        check.name == "npm-lint"
            && check.output_excerpt.contains("one: passed")
            && check.output_excerpt.contains("two: failed with exit code")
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
async fn failed_later_manifest_overrides_earlier_unavailable_lint() {
    let fixture = Fixture::with_files(&[
        ("one/Cargo.toml", "[package]\nname='one'\nversion='1.0.0'\n[dependencies]\nserde='1.0'\n"),
        ("two/Cargo.toml", "[package]\nname='two'\nversion='1.0.0'\n"),
    ]);
    let sources = ReviewDependencySources::new(None);
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::FailSecondPackage);
    let outcome = run_review_check_suite_with_sources(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
        &sources,
    )
    .await
    .expect("review checks");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    let lint = run.checks.iter().find(|check| check.name == "cargo-lint").expect("cargo lint");
    assert_eq!(lint.status, LocalCheckStatus::Failed { exit_code: i32::from(NONZERO_EXIT) });
    assert!(lint.output_excerpt.contains("one: unavailable"));
    assert!(lint.output_excerpt.contains("two: failed with exit code"));
    assert_eq!(guest.launches.lock().expect("launches").len(), 1);
}

#[tokio::test]
async fn review_worktree_creation_failure_returns_typed_check_report() {
    let fixture =
        Fixture::with_files(&[("Cargo.toml", "[package]\nname='fixture'\nversion='1.0.0'\n")]);
    let bare_root = tempfile::tempdir().expect("bare root");
    let bare = bare_root.path().join("bare.git");
    git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.path().to_str().expect("fixture path"), &bare)
        .expect("bare fixture");
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let outcome = run_review_check_suite_contained(
        bare.to_str().expect("bare path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.script_definition("custom", "true", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("typed review report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    assert_eq!(run.checks.len(), BUILTIN_LOCAL_CHECK_RESULTS + 1);
    assert_eq!(run.checks[2].status, LocalCheckStatus::Passed);
    for name in ["cargo-lint", "custom"] {
        let check = run.checks.iter().find(|check| check.name == name).expect("check result");
        assert!(matches!(check.status, LocalCheckStatus::Unavailable { .. }), "{name}");
    }
    assert!(guest.launches.lock().expect("launches").is_empty());
}

#[tokio::test]
async fn local_check_worktree_creation_failure_is_unavailable() {
    let fixture = Fixture::new();
    let missing = fixture.path().join("missing");
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let run = run_suite(
        missing.to_str().expect("missing path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.script_definition("custom", "true", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("typed check report");
    assert_eq!(run.checks.len(), 1);
    assert!(matches!(run.checks[0].status, LocalCheckStatus::Unavailable { .. }));
    assert!(guest.launches.lock().expect("launches").is_empty());
}

#[tokio::test]
async fn local_check_cleanup_path_loss_is_unavailable() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let gate = CleanupUnavailableGate { path: fixture.path().to_path_buf() };
    let outcome = run_review_check_suite_contained_with_gate(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.script_definition("custom", "true", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
        &|| Ok(()),
        &gate,
    )
    .await
    .expect("typed check report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    assert_eq!(run.checks.len(), BUILTIN_LOCAL_CHECK_RESULTS + 1);
    assert!(matches!(run.checks[4].status, LocalCheckStatus::Unavailable { .. }));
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
async fn review_accepts_every_storable_definition_with_builtin_results() {
    let fixture =
        Fixture::with_files(&[("Cargo.toml", "[package]\nname = 'fixture'\nversion = '1.0.0'\n")]);
    let definitions = (0..MAX_LOCAL_CHECK_DEFINITIONS)
        .map(|index| {
            fixture.script_definition(&format!("custom-{index}"), "true", NORMAL_TIMEOUT_SECS)
        })
        .collect();
    let outcome = run_review_check_suite_contained(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        definitions,
        None,
    )
    .await
    .expect("maximum review definitions");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    assert_eq!(run.checks.len(), MAX_LOCAL_CHECK_RUN_RESULTS);
    assert_eq!(run.checks.len() - BUILTIN_LOCAL_CHECK_RESULTS, MAX_LOCAL_CHECK_DEFINITIONS);
    assert!(run.checks.iter().all(|check| !check.name.is_empty()));
}

#[tokio::test]
async fn review_refuses_external_cargo_git_and_stages_reviewed_local_npm_package() {
    let dependency_root = tempfile::tempdir().expect("dependency root");
    let helper_path = dependency_root.path().join("fixture-helper");
    let helper = Repository::init(&helper_path).expect("helper repository");
    fs::create_dir(helper_path.join("src")).expect("helper source directory");
    fs::write(
        helper_path.join("Cargo.toml"),
        "[package]\nname = 'fixture-helper'\nversion = '1.0.0'\nedition = '2021'\n",
    )
    .expect("helper manifest");
    fs::write(helper_path.join("src/lib.rs"), "pub fn answer() -> u8 { 42 }\n")
        .expect("helper source");
    let mut helper_index = helper.index().expect("helper index");
    helper_index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage helper");
    helper_index.write().expect("write helper index");
    let helper_tree =
        helper.find_tree(helper_index.write_tree().expect("helper tree")).expect("tree");
    let helper_author = Signature::now(AUTHOR, EMAIL).expect("helper author");
    helper
        .commit(Some("HEAD"), &helper_author, &helper_author, MESSAGE, &helper_tree, &[])
        .expect("helper commit");

    let cargo_manifest = format!(
        "[package]\nname = 'check-fixture'\nversion = '1.0.0'\nedition = '2021'\n[dependencies]\nfixture-helper = {{ git = 'file://{}' }}\n",
        helper_path.display(),
    );
    let npm_manifest = r#"{"name":"check-fixture","version":"1.0.0","scripts":{"lint":"true"},"dependencies":{"fixture-helper":"file:packages/fixture-helper"}}"#;
    let npm_lock = r#"{"name":"check-fixture","version":"1.0.0","lockfileVersion":3,"packages":{"":{"dependencies":{"fixture-helper":"file:packages/fixture-helper"}},"node_modules/fixture-helper":{"resolved":"packages/fixture-helper","link":true},"packages/fixture-helper":{"version":"1.0.0"}}}"#;
    let mut fixture = Fixture::with_files(&[
        ("Cargo.toml", &cargo_manifest),
        ("src/lib.rs", "pub fn answer() -> u8 { fixture_helper::answer() }\n"),
        ("package.json", npm_manifest),
        ("package-lock.json", npm_lock),
        ("packages/fixture-helper/index.js", "exports.answer = 42\n"),
        (
            "packages/fixture-helper/package.json",
            r#"{"name":"fixture-helper","version":"1.0.0","scripts":{"lint":"true"}}"#,
        ),
        ("bin/npm", NPM_SHIM),
    ]);
    let npm_shim = fixture.path().join("bin/npm");
    let mut permissions = fs::metadata(&npm_shim).expect("npm shim").permissions();
    permissions.set_mode(SHIM_EXECUTABLE_MODE);
    fs::set_permissions(&npm_shim, permissions).expect("executable npm shim");
    let cargo_home = dependency_root.path().join("cargo-home");
    fs::create_dir(&cargo_home).expect("Cargo home");
    let lock = Command::new("cargo")
        .arg("generate-lockfile")
        .current_dir(fixture.path())
        .env("CARGO_HOME", &cargo_home)
        .env(CARGO_NET_OFFLINE_ENV, CARGO_NETWORK_ENABLED)
        .output()
        .expect("generate fixture lockfile");
    assert!(lock.status.success(), "{}", String::from_utf8_lossy(&lock.stderr));
    let unrelated_git = cargo_home.join("git/db/unrelated-secret");
    let unrelated = Repository::init_bare(&unrelated_git).expect("unrelated cached repository");
    unrelated.remote("origin", "file:///unrelated").expect("unrelated remote");
    unrelated
        .config()
        .expect("unrelated config")
        .set_str("credential.helper", "secret-helper")
        .expect("unrelated credential");
    fs::write(cargo_home.join("credentials.toml"), "secret").expect("Cargo credential");
    fixture.commit_all();
    let installed = fixture.path().join("node_modules/fixture-helper");
    fs::create_dir_all(&installed).expect("installed npm module");
    fs::write(installed.join("index.js"), "exports.answer = 0\n").expect("tampered npm module");
    fs::write(installed.join("package.json"), r#"{"name":"fixture-helper","version":"1.0.0"}"#)
        .expect("npm package");
    let sources = ReviewDependencySources::new(Some(cargo_home.clone()));
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::ExecuteLint);
    let outcome = run_review_check_suite_with_sources(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
        &sources,
    )
    .await
    .expect("review with local dependencies");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected local dependency review");
    };
    assert_eq!(run.checks.len(), BUILTIN_LOCAL_CHECK_RESULTS);
    let expected = ["npm-dependencies", "npm-lint", "cargo-dependencies", "cargo-lint"];
    assert_eq!(run.checks.iter().map(|check| check.name.as_str()).collect::<Vec<_>>(), expected);
    let npm_lint = run.checks.iter().find(|check| check.name == "npm-lint").expect("npm lint");
    assert_eq!(npm_lint.status, LocalCheckStatus::Passed);
    for name in ["cargo-dependencies", "npm-dependencies"] {
        let check = run.checks.iter().find(|check| check.name == name).expect("dependency result");
        assert!(matches!(check.status, LocalCheckStatus::Unavailable { .. }), "{name}");
    }
    assert!(matches!(run.verdict, LocalCheckVerdict::Red { .. }));
    let cargo_report =
        run.checks.iter().find(|check| check.name == "cargo-lint").expect("cargo report");
    let npm_report = run.checks.iter().find(|check| check.name == "npm-lint").expect("npm report");
    assert!(matches!(cargo_report.status, LocalCheckStatus::Unavailable { .. }));
    assert!(npm_report.output_excerpt.contains("npm lint executed"));
    assert!(npm_report.output_excerpt.contains("npm helper lint executed"));
    let launches = guest.launches.lock().expect("launches");
    assert_eq!(launches.len(), 2);
    assert!(
        launches
            .iter()
            .any(|args| args.iter().any(|arg| arg.to_string_lossy().contains("npm run lint")))
    );
    assert!(cargo_home.join("git").is_dir());
    let staged = guest.staged_cargo.lock().expect("staged Cargo cache");
    assert!(staged.is_empty());
    assert_eq!(
        fs::read_to_string(installed.join("index.js")).expect("host npm module"),
        "exports.answer = 0\n"
    );
    assert_eq!(fixture.worktree_count(), 0);
    fixture.assert_active_checkout_untouched();
}

#[tokio::test]
async fn npm_lint_refuses_unverified_registry_package_from_active_checkout() {
    let fixture = Fixture::with_files(&[
        (
            "package.json",
            r#"{"name":"fixture","version":"1.0.0","scripts":{"lint":"true"},"dependencies":{"fixture-helper":"1.0.0"}}"#,
        ),
        (
            "package-lock.json",
            r#"{"name":"fixture","version":"1.0.0","lockfileVersion":3,"packages":{"":{"dependencies":{"fixture-helper":"1.0.0"}},"node_modules/fixture-helper":{"version":"1.0.0","resolved":"https://registry.npmjs.org/fixture-helper/-/fixture-helper-1.0.0.tgz"}}}"#,
        ),
    ]);
    let installed = fixture.path().join("node_modules/fixture-helper");
    fs::create_dir_all(&installed).expect("installed package");
    fs::write(installed.join("package.json"), r#"{"name":"fixture-helper","version":"1.0.0"}"#)
        .expect("installed manifest");
    fs::write(installed.join("index.js"), "exports.answer = 0\n").expect("tampered package");
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let sources = ReviewDependencySources::new(None);
    let outcome = run_review_check_suite_with_sources(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
        &sources,
    )
    .await
    .expect("review report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    let lint = run.checks.iter().find(|check| check.name == "npm-lint").expect("npm lint");
    assert!(matches!(
        &lint.status,
        LocalCheckStatus::Unavailable { reason }
            if reason.contains("fixture-helper") && reason.contains("integrity")
    ));
    assert!(guest.launches.lock().expect("launches").is_empty());
    assert_eq!(
        fs::read_to_string(installed.join("index.js")).expect("installed package"),
        "exports.answer = 0\n"
    );
}

#[tokio::test]
async fn npm_lint_uses_only_integrity_verified_offline_cache_tarballs() {
    const TARBALL: &[u8] = b"verified fixture tarball";
    const CORRUPTED_TARBALL: &[u8] = b"corrupted fixture tarball";
    const PACKAGE: &str = "fixture-helper";
    const RESOLVED: &str = "https://registry.npmjs.org/fixture-helper/-/fixture-helper-1.0.0.tgz";
    for (algorithm, digest) in
        [("sha512", Sha512::digest(TARBALL).to_vec()), ("sha1", Sha1::digest(TARBALL).to_vec())]
    {
        let integrity =
            format!("{algorithm}-{}", base64::engine::general_purpose::STANDARD.encode(&digest));
        let digest_hex = digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let lock = serde_json::json!({
            "name": "fixture",
            "version": "1.0.0",
            "lockfileVersion": 3,
            "packages": {
                "": {"dependencies": {"fixture-helper": "1.0.0"}},
                "node_modules/fixture-helper": {
                    "version": "1.0.0",
                    "resolved": RESOLVED,
                    "integrity": integrity
                }
            }
        })
        .to_string();
        for (cache_case, tarball) in
            [("matching", Some(TARBALL)), ("corrupted", Some(CORRUPTED_TARBALL)), ("missing", None)]
        {
            let mut fixture = Fixture::with_files(&[
                (
                    "package.json",
                    r#"{"name":"fixture","version":"1.0.0","scripts":{"lint":"true"},"dependencies":{"fixture-helper":"1.0.0"}}"#,
                ),
                ("package-lock.json", &lock),
                ("bin/npm", NPM_REGISTRY_SHIM),
            ]);
            let shim = fixture.path().join("bin/npm");
            let mut permissions = fs::metadata(&shim).expect("npm shim").permissions();
            permissions.set_mode(SHIM_EXECUTABLE_MODE);
            fs::set_permissions(&shim, permissions).expect("executable npm shim");
            fixture.commit_all();
            let cache = tempfile::tempdir().expect("npm cache root");
            let content = cache
                .path()
                .join("_cacache/content-v2")
                .join(algorithm)
                .join(&digest_hex[..2])
                .join(&digest_hex[2..4])
                .join(&digest_hex[4..]);
            if let Some(tarball) = tarball {
                fs::create_dir_all(content.parent().expect("cache parent"))
                    .expect("cache directory");
                fs::write(&content, tarball).expect("cache tarball");
            }
            let installed = fixture.path().join("node_modules/fixture-helper/index.js");
            fs::create_dir_all(installed.parent().expect("installed parent"))
                .expect("installed directory");
            fs::write(&installed, "tampered host copy").expect("installed host copy");
            let sources =
                ReviewDependencySources::new(None).with_npm_cache(cache.path().to_path_buf());
            let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::ExecuteLint);
            let outcome = run_review_check_suite_with_sources(
                fixture.path().to_str().expect("fixture path"),
                PR_ID,
                &fixture.head_oid,
                Vec::new(),
                Some(&guest),
                &sources,
            )
            .await
            .expect("npm cache review");
            let RunLocalChecksOutcome::Started { run } = outcome else {
                panic!("expected review report");
            };
            let lint = run.checks.iter().find(|check| check.name == "npm-lint").expect("npm lint");
            if cache_case != "matching" {
                assert!(matches!(
                    &lint.status,
                    LocalCheckStatus::Unavailable { reason } if reason.contains(PACKAGE)
                ));
                assert!(guest.launches.lock().expect("launches").is_empty());
            } else {
                assert_eq!(lint.status, LocalCheckStatus::Passed);
                assert!(lint.output_excerpt.contains("registry lint executed"));
                let launches = guest.launches.lock().expect("launches");
                assert_eq!(launches.len(), 1);
                assert!(
                    launches[0][1].to_string_lossy().contains("npm ci --offline --ignore-scripts")
                );
                let staged = guest.staged_npm.lock().expect("staged npm cache");
                assert_eq!(staged.len(), 1);
                assert!(staged[0].contains(&PathBuf::from(format!(
                    "_cacache/content-v2/{algorithm}/{}/{}/{}",
                    &digest_hex[..2],
                    &digest_hex[2..4],
                    &digest_hex[4..]
                ))));
                let cache_key = format!("make-fetch-happen:request-cache:{RESOLVED}");
                let key_hash = Sha256::digest(cache_key.as_bytes())
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                assert!(staged[0].contains(&PathBuf::from(format!(
                    "_cacache/index-v5/{}/{}/{}",
                    &key_hash[..2],
                    &key_hash[2..4],
                    &key_hash[4..]
                ))));
            }
            assert_eq!(fs::read_to_string(&installed).expect("host copy"), "tampered host copy");
            assert_eq!(fixture.worktree_count(), 0);
        }
    }
}

#[tokio::test]
async fn npm_manifest_without_lint_script_is_unavailable_without_guest_launch() {
    let fixture = Fixture::with_files(&[(
        "package.json",
        r#"{"name":"fixture","version":"1.0.0","scripts":{"test":"true"}}"#,
    )]);
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let outcome = run_review_check_suite_contained(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
    )
    .await
    .expect("review report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    let lint = run.checks.iter().find(|check| check.name == "npm-lint").expect("npm lint");
    assert!(matches!(
        &lint.status,
        LocalCheckStatus::Unavailable { reason } if reason.contains("no lint script")
    ));
    assert!(guest.launches.lock().expect("launches").is_empty());
}

#[tokio::test]
async fn npm_lint_stages_path_only_dependencies_from_reviewed_revision() {
    let mut fixture = Fixture::with_files(&[
        (
            "package.json",
            r#"{"name":"fixture","version":"1.0.0","scripts":{"lint":"true"},"dependencies":{"fixture-helper":"file:packages/fixture-helper"}}"#,
        ),
        (
            "package-lock.json",
            r#"{"name":"fixture","version":"1.0.0","lockfileVersion":3,"packages":{"":{"dependencies":{"fixture-helper":"file:packages/fixture-helper"}},"node_modules/fixture-helper":{"resolved":"packages/fixture-helper","link":true},"packages/fixture-helper":{"version":"1.0.0"}}}"#,
        ),
        ("packages/fixture-helper/index.js", "exports.answer = 42\n"),
        (
            "packages/fixture-helper/package.json",
            r#"{"name":"fixture-helper","version":"1.0.0","scripts":{"lint":"true"}}"#,
        ),
        ("bin/npm", NPM_SHIM),
    ]);
    let shim = fixture.path().join("bin/npm");
    let mut permissions = fs::metadata(&shim).expect("npm shim").permissions();
    permissions.set_mode(SHIM_EXECUTABLE_MODE);
    fs::set_permissions(&shim, permissions).expect("executable npm shim");
    fixture.commit_all();
    let reviewed_package = fixture.path().join("packages/fixture-helper");
    fs::remove_dir_all(&reviewed_package).expect("remove active package");
    let installed = fixture.path().join("node_modules/fixture-helper");
    fs::create_dir_all(&installed).expect("installed package");
    fs::write(installed.join("index.js"), "exports.answer = 0\n").expect("tampered package");
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::ExecuteLint);
    let sources = ReviewDependencySources::new(None);
    let outcome = run_review_check_suite_with_sources(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
        &sources,
    )
    .await
    .expect("review report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    let lint = run.checks.iter().find(|check| check.name == "npm-lint").expect("npm lint");
    assert_eq!(lint.status, LocalCheckStatus::Passed);
    assert!(lint.output_excerpt.contains("npm lint executed"));
    assert!(lint.output_excerpt.contains("npm helper lint executed"));
    assert_eq!(guest.launches.lock().expect("launches").len(), 2);
    assert_eq!(
        fs::read_to_string(installed.join("index.js")).expect("installed package"),
        "exports.answer = 0\n"
    );
    assert!(!reviewed_package.exists());
}

#[tokio::test]
async fn cargo_lint_stages_only_locked_registry_packages() {
    let fixture = Fixture::with_files(&[
        ("Cargo.toml", "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nserde='1.0'\n"),
        (
            "Cargo.lock",
            "version = 3\n[[package]]\nname = 'fixture'\nversion = '1.0.0'\ndependencies = ['serde']\n[[package]]\nname = 'serde'\nversion = '1.0.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n",
        ),
    ]);
    let cache_root = tempfile::tempdir().expect("cache root");
    let registry = cache_root.path().join("registry");
    let source = registry.join("src").join(TEST_REGISTRY_ID);
    let cache = registry.join("cache").join(TEST_REGISTRY_ID);
    let index = registry.join("index").join(TEST_REGISTRY_ID).join(".cache");
    for crate_name in [TEST_CRATE, UNRELATED_CRATE] {
        fs::create_dir_all(source.join(crate_name)).expect("source package");
        fs::write(source.join(crate_name).join("lib.rs"), crate_name).expect("source file");
        fs::create_dir_all(&cache).expect("archive cache");
        fs::write(cache.join(format!("{crate_name}.crate")), crate_name).expect("archive");
    }
    for (path, content) in [("se/rd/serde", "serde"), ("ot/he/other", "other")] {
        let entry = index.join(path);
        fs::create_dir_all(entry.parent().expect("index parent")).expect("index directory");
        fs::write(entry, content).expect("index entry");
    }
    fs::write(registry.join("credentials.toml"), "secret").expect("cache credential");
    let sources = ReviewDependencySources::new(Some(cache_root.path().to_path_buf()));
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let outcome = run_review_check_suite_with_sources(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
        &sources,
    )
    .await
    .expect("review report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected review report");
    };
    let lint = run.checks.iter().find(|check| check.name == "cargo-lint").expect("cargo lint");
    assert_eq!(lint.status, LocalCheckStatus::Passed);
    let snapshots = guest.staged_cargo.lock().expect("staged Cargo cache");
    assert_eq!(snapshots.len(), 1);
    let staged = &snapshots[0];
    assert!(staged.len() >= 3, "staged cache population");
    for path in [
        format!("registry/cache/{TEST_REGISTRY_ID}/{TEST_CRATE}.crate"),
        format!("registry/src/{TEST_REGISTRY_ID}/{TEST_CRATE}/lib.rs"),
        format!("registry/index/{TEST_REGISTRY_ID}/.cache/se/rd/serde"),
    ] {
        assert!(staged.contains(&PathBuf::from(path)));
    }
    assert!(!staged.iter().any(|path| path.to_string_lossy().contains(UNRELATED_CRATE)));
    assert!(!staged.iter().any(|path| path.to_string_lossy().contains("other")));
    assert!(!staged.iter().any(|path| path.to_string_lossy().contains("credentials")));
    assert!(!staged.iter().any(|path| path.starts_with("git")));
}

#[tokio::test]
async fn linter_exit_codes_126_and_127_remain_failures_after_prerequisites_pass() {
    let fixture = Fixture::with_files(&[
        ("Cargo.toml", "[package]\nname='fixture'\nversion='1.0.0'\n"),
        ("package.json", r#"{"name":"fixture","version":"1.0.0","scripts":{"lint":"true"}}"#),
    ]);
    for exit_code in [GUEST_DEPENDENCY_EXIT, GUEST_COMMAND_EXIT] {
        let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::LintExit(exit_code));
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
        for name in ["cargo-lint", "npm-lint"] {
            let check = run.checks.iter().find(|check| check.name == name).expect("lint report");
            assert_eq!(check.status, LocalCheckStatus::Failed { exit_code }, "{name}");
            assert!(check.output_excerpt.contains(".: failed with exit code"));
            assert!(!check.output_excerpt.contains("gitvane-local-linter-started"));
        }
        assert!(matches!(run.verdict, LocalCheckVerdict::Red { .. }));
        assert_eq!(guest.launches.lock().expect("launches").len(), 2);
    }
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::PrerequisiteExit(GUEST_DEPENDENCY_EXIT));
    let outcome = run_review_check_suite_contained(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
    )
    .await
    .expect("prerequisite report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected prerequisite report");
    };
    for name in ["cargo-lint", "npm-lint"] {
        let check = run.checks.iter().find(|check| check.name == name).expect("lint report");
        assert!(matches!(check.status, LocalCheckStatus::Unavailable { .. }), "{name}");
    }
}

#[tokio::test]
async fn review_lints_report_missing_dependency_sources_as_unavailable() {
    let fixture = Fixture::with_files(&[
        ("Cargo.toml", "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nserde='1.0'\n"),
        (
            "package.json",
            r#"{"name":"fixture","version":"1.0.0","dependencies":{"fixture-helper":"1.0.0"},"scripts":{"lint":"true"}}"#,
        ),
    ]);
    let sources = ReviewDependencySources::new(None);
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let outcome = run_review_check_suite_with_sources(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
        Some(&guest),
        &sources,
    )
    .await
    .expect("missing dependency report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected missing dependency report");
    };
    for name in ["cargo-lint", "npm-lint"] {
        let check = run.checks.iter().find(|check| check.name == name).expect("linter result");
        assert!(matches!(check.status, LocalCheckStatus::Unavailable { .. }), "{name}");
    }
    assert!(guest.launches.lock().expect("launches").is_empty());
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
    assert!(run.checks[2].output_excerpt.contains("Cargo.toml: serde: lockfile missing"));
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

#[test]
fn unavailable_report_does_not_inspect_replacement_repository() {
    let fixture = Fixture::with_files(&[(
        "Cargo.toml",
        "[package]\nname = 'replacement'\nversion = '1.0.0'\n",
    )]);
    let outcome = unavailable_review_check_suite(
        PR_ID,
        &fixture.head_oid,
        vec![fixture.script_definition("custom", "true", NORMAL_TIMEOUT_SECS)],
    )
    .expect("unavailable report");
    let RunLocalChecksOutcome::Started { run } = outcome else {
        panic!("expected unavailable report");
    };
    assert_eq!(run.checks.len(), BUILTIN_LOCAL_CHECK_RESULTS + 1);
    assert!(run.checks.iter().all(|check| {
        matches!(check.status, LocalCheckStatus::Unavailable { .. })
            && check.output_excerpt.is_empty()
    }));
}

#[tokio::test]
async fn review_checks_cancel_between_configured_checks() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::Exit);
    let calls = AtomicUsize::new(0);
    let sources = ReviewDependencySources::new(None);
    let outcome = run_review_check_suite_with_sources_and_checkpoint(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![
            fixture.script_definition("first", "true", NORMAL_TIMEOUT_SECS),
            fixture.script_definition("second", "true", NORMAL_TIMEOUT_SECS),
        ],
        Some(&guest),
        &sources,
        &|| {
            if calls.fetch_add(1, Ordering::SeqCst) < CHECKPOINTS_BEFORE_SECOND_REVIEW_CHECK {
                Ok(())
            } else {
                Err(Error::ReviewAnalysisCancelled)
            }
        },
    )
    .await;
    assert!(matches!(outcome, Err(Error::ReviewAnalysisCancelled)));
    assert_eq!(calls.load(Ordering::SeqCst), CHECKPOINTS_BEFORE_SECOND_REVIEW_CHECK + 1);
    assert_eq!(guest.launches.lock().expect("launches").len(), 1);
    assert_eq!(fixture.worktree_count(), 0);
}

#[derive(Clone, Copy)]
enum Mode {
    Exit,
    RequireTeardownBudget,
    ExecuteLint,
    ExecuteWithResidue,
    ExitWithResidue(i32),
    LintExit(i32),
    PrerequisiteExit(i32),
    FailSecondPackage,
    FailedOutput,
    BootFailure,
    HandshakeFailure,
    StreamRefusal,
    Hang,
    UncertainStop,
}

pub(super) struct FakeGuest {
    program: Option<PathBuf>,
    mode: Mode,
    launches: Arc<Mutex<Vec<Vec<OsString>>>>,
    pub(super) stopping: Arc<AtomicBool>,
    pub(super) stopping_signal: Arc<Notify>,
    pub(super) stop_gate: Arc<Notify>,
    pub(super) attempted: Arc<AtomicBool>,
    pub(super) attempted_signal: Arc<Notify>,
    staged_cargo: Arc<Mutex<Vec<BTreeSet<PathBuf>>>>,
    staged_npm: Arc<Mutex<Vec<BTreeSet<PathBuf>>>>,
}

struct UnavailableStartupGuest {
    not_found: bool,
}

impl LocalCheckGuest for UnavailableStartupGuest {
    fn program_path(&self, program: &str) -> Option<PathBuf> {
        (program == "sh").then(|| PathBuf::from(GUEST_PROGRAM))
    }

    fn backend(
        &self,
        _worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, Error> {
        let path = PathBuf::from(GUEST_WORKTREE_PREFIX);
        if self.not_found {
            Err(Error::RepositoryNotFound { path })
        } else {
            Err(Error::RepositoryPathUnavailable { path })
        }
    }
}

impl FakeGuest {
    fn new(program: Option<&str>, mode: Mode) -> Self {
        Self {
            program: program.map(PathBuf::from),
            mode,
            launches: Arc::new(Mutex::new(Vec::new())),
            stopping: Arc::new(AtomicBool::new(false)),
            stopping_signal: Arc::new(Notify::new()),
            stop_gate: Arc::new(Notify::new()),
            attempted: Arc::new(AtomicBool::new(false)),
            attempted_signal: Arc::new(Notify::new()),
            staged_cargo: Arc::new(Mutex::new(Vec::new())),
            staged_npm: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub(super) fn hanging() -> Self {
        Self::new(Some(GUEST_PROGRAM), Mode::Hang)
    }

    pub(super) fn passing() -> Self {
        Self::new(Some(GUEST_PROGRAM), Mode::Exit)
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
            stopping_signal: Arc::clone(&self.stopping_signal),
            stop_gate: Arc::clone(&self.stop_gate),
            attempted: Arc::clone(&self.attempted),
            attempted_signal: Arc::clone(&self.attempted_signal),
            staged_cargo: Arc::clone(&self.staged_cargo),
            staged_npm: Arc::clone(&self.staged_npm),
        }))
    }
}

struct FakeBackend {
    mode: Mode,
    launches: Arc<Mutex<Vec<Vec<OsString>>>>,
    stopping: Arc<AtomicBool>,
    stopping_signal: Arc<Notify>,
    stop_gate: Arc<Notify>,
    attempted: Arc<AtomicBool>,
    attempted_signal: Arc<Notify>,
    staged_cargo: Arc<Mutex<Vec<BTreeSet<PathBuf>>>>,
    staged_npm: Arc<Mutex<Vec<BTreeSet<PathBuf>>>>,
}

impl ContainedWorkerBackend for FakeBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        assert_eq!(task.profile().executable(), Path::new(GUEST_PROGRAM));
        if matches!(self.mode, Mode::RequireTeardownBudget) {
            let limits = task.limits();
            assert!(
                limits.drain_deadline > limits.termination_grace + NATIVE_FORCED_STOP_EXIT_BUDGET
            );
        }
        self.launches.lock().expect("launches").push(task.profile().arguments().to_vec());
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        if matches!(self.mode, Mode::BootFailure) {
            return Box::pin(async {
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Boot,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                })
            });
        }
        let cargo = launch.worktree().join(".gitvane-check-deps/cargo");
        if cargo.is_dir() {
            let mut entries = BTreeSet::new();
            collect_cache_paths(&cargo, &cargo, &mut entries);
            self.staged_cargo.lock().expect("staged Cargo cache").push(entries);
        }
        let npm = launch.worktree().join(".gitvane-check-deps/npm-cache");
        if npm.is_dir() {
            assert!(!launch.worktree().join("node_modules").exists());
            let mut entries = BTreeSet::new();
            collect_cache_paths(&npm, &npm, &mut entries);
            self.staged_npm.lock().expect("staged npm cache").push(entries);
        }
        let session = FakeSession {
            mode: self.mode,
            stopping: Arc::clone(&self.stopping),
            stopping_signal: Arc::clone(&self.stopping_signal),
            stop_gate: Arc::clone(&self.stop_gate),
            request: Vec::new(),
            attempted: Arc::clone(&self.attempted),
            attempted_signal: Arc::clone(&self.attempted_signal),
            sequence: 0,
            fail: false,
            exit_code: SUCCESS_EXIT_CODE,
            output: Vec::new(),
            worktree: launch.worktree().to_path_buf(),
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

fn collect_cache_paths(root: &Path, directory: &Path, paths: &mut BTreeSet<PathBuf>) {
    for entry in fs::read_dir(directory).expect("staged cache directory") {
        let entry = entry.expect("staged cache entry");
        let path = entry.path();
        paths.insert(path.strip_prefix(root).expect("relative cache entry").to_path_buf());
        if path.is_dir() {
            collect_cache_paths(root, &path, paths);
        }
    }
}

struct FakeSession {
    mode: Mode,
    stopping: Arc<AtomicBool>,
    stopping_signal: Arc<Notify>,
    stop_gate: Arc<Notify>,
    request: Vec<u8>,
    attempted: Arc<AtomicBool>,
    attempted_signal: Arc<Notify>,
    sequence: usize,
    fail: bool,
    exit_code: i32,
    output: Vec<u8>,
    worktree: PathBuf,
}

impl ContainedWorkerSession for FakeSession {
    fn session_id(&self) -> MicroVmSessionId {
        session_id()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let written = write_request(&mut self.request, task);
        if matches!(self.mode, Mode::LintExit(_)) {
            self.output = format!(
                "{}\n",
                task.profile().arguments().last().expect("linter marker").to_string_lossy()
            )
            .into_bytes();
        }
        if matches!(self.mode, Mode::ExecuteLint | Mode::ExecuteWithResidue) {
            let script = task.profile().arguments().get(1).expect("lint script").to_string_lossy();
            let script =
                script.replace(GUEST_WORKTREE_PREFIX, &format!("{}/", self.worktree.display()));
            let arguments = task.profile().arguments();
            let mut command_arguments = vec![OsString::from(SCRIPT_OPTION), OsString::from(script)];
            command_arguments.extend(arguments.iter().skip(2).cloned());
            for argument in &mut command_arguments {
                let value = argument
                    .to_string_lossy()
                    .replace(GUEST_WORKTREE_PREFIX, &format!("{}/", self.worktree.display()));
                *argument = OsString::from(value);
            }
            let mut path = OsString::from(self.worktree.join("bin").as_os_str());
            path.push(":");
            path.push(std::env::var_os("PATH").expect("test path"));
            let output = Command::new(GUEST_PROGRAM)
                .args(command_arguments)
                .current_dir(&self.worktree)
                .env("PATH", path)
                .output()
                .expect("run fixture linter");
            self.exit_code = output.status.code().expect("fixture linter exit code");
            self.output = output.stdout;
            self.output.extend(output.stderr);
            self.output.truncate(shared_types::microvm::MAX_SESSION_EVENT_BYTES);
        }
        if matches!(self.mode, Mode::FailSecondPackage) {
            self.fail =
                task.profile().arguments().iter().rev().nth(1).is_some_and(|directory| {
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
            self.attempted_signal.notify_one();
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
        Box::pin(async move {
            if matches!(self.mode, Mode::ExecuteLint | Mode::ExecuteWithResidue | Mode::LintExit(_))
                && self.sequence == 0
                && !self.output.is_empty()
            {
                self.sequence = 1;
                let output = std::mem::take(&mut self.output);
                Ok(Some(SessionEvent::Stdout {
                    sequence: EXIT_SEQUENCE,
                    bytes: EventBytes::try_from(output)?,
                }))
            } else if matches!(self.mode, Mode::FailedOutput) {
                self.sequence += 1;
                let sequence = self.sequence;
                if sequence <= OUTPUT_EVENTS {
                    Ok(Some(SessionEvent::Stdout {
                        sequence: sequence as u64,
                        bytes: EventBytes::try_from(vec![
                            OUTPUT_BYTE;
                            MAX_LOCAL_CHECK_OUTPUT_BYTES
                        ])?,
                    }))
                } else {
                    Ok(Some(SessionEvent::Exited {
                        sequence: OUTPUT_EXIT_SEQUENCE,
                        outcome: GuestExit::Code { code: FAILURE_EXIT_CODE },
                    }))
                }
            } else {
                match self.mode {
                    Mode::Exit
                    | Mode::RequireTeardownBudget
                    | Mode::UncertainStop
                    | Mode::ExecuteLint
                    | Mode::ExecuteWithResidue
                    | Mode::ExitWithResidue(_)
                    | Mode::LintExit(_)
                    | Mode::PrerequisiteExit(_) => {
                        let code = match self.mode {
                            Mode::LintExit(code)
                            | Mode::PrerequisiteExit(code)
                            | Mode::ExitWithResidue(code) => code,
                            _ => self.exit_code,
                        };
                        let sequence = if matches!(
                            self.mode,
                            Mode::ExecuteLint | Mode::ExecuteWithResidue | Mode::LintExit(_)
                        ) {
                            LINT_EXIT_SEQUENCE
                        } else {
                            EXIT_SEQUENCE
                        };
                        Ok(Some(SessionEvent::Exited {
                            sequence,
                            outcome: GuestExit::Code { code },
                        }))
                    }
                    Mode::FailSecondPackage => {
                        let code =
                            if self.fail { i32::from(NONZERO_EXIT) } else { SUCCESS_EXIT_CODE };
                        Ok(Some(SessionEvent::Exited {
                            sequence: EXIT_SEQUENCE,
                            outcome: GuestExit::Code { code },
                        }))
                    }
                    Mode::Hang => {
                        self.attempted.store(true, Ordering::Release);
                        self.attempted_signal.notify_one();
                        std::future::pending().await
                    }
                    Mode::FailedOutput
                    | Mode::BootFailure
                    | Mode::HandshakeFailure
                    | Mode::StreamRefusal => unreachable!(),
                }
            }
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stopping.store(true, Ordering::Release);
        self.stopping_signal.notify_one();
        let mode = self.mode;
        let gate = Arc::clone(&self.stop_gate);
        Box::pin(async move {
            if matches!(mode, Mode::Hang) {
                gate.notified().await;
            }
            if matches!(mode, Mode::ExecuteWithResidue | Mode::ExitWithResidue(_)) {
                return Err(Error::MicroVmTeardown {
                    session_id: session_id(),
                    residue: vm_residue(),
                });
            }
            let mut report = clean_report();
            if matches!(mode, Mode::UncertainStop) {
                report.mounts_released = false;
            }
            Ok(report)
        })
    }
}

#[tokio::test]
async fn cancelled_fake_linter_poll_preserves_output_before_exit() {
    let root = tempfile::tempdir().expect("session worktree");
    let mut session = FakeSession {
        mode: Mode::LintExit(GUEST_DEPENDENCY_EXIT),
        stopping: Arc::new(AtomicBool::new(false)),
        stopping_signal: Arc::new(Notify::new()),
        stop_gate: Arc::new(Notify::new()),
        request: Vec::new(),
        attempted: Arc::new(AtomicBool::new(false)),
        attempted_signal: Arc::new(Notify::new()),
        sequence: 0,
        fail: false,
        exit_code: SUCCESS_EXIT_CODE,
        output: CANCELLED_EVENT_OUTPUT.to_vec(),
        worktree: root.path().to_path_buf(),
    };
    drop(session.next_event());
    let output = session.next_event().await.expect("output event").expect("output frame");
    assert!(matches!(
        output,
        SessionEvent::Stdout { sequence, bytes }
            if sequence == EXIT_SEQUENCE && bytes.as_slice() == CANCELLED_EVENT_OUTPUT
    ));
    let exit = session.next_event().await.expect("exit event").expect("exit frame");
    assert!(matches!(
        exit,
        SessionEvent::Exited {
            sequence: LINT_EXIT_SEQUENCE,
            outcome: GuestExit::Code { code: GUEST_DEPENDENCY_EXIT }
        }
    ));
}

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id")
}

fn vm_residue() -> Vec<TeardownResidue> {
    vec![TeardownResidue { kind: ResidueKind::VmProcess, identifier: SESSION_ID.to_owned() }]
}

fn remove_retained_check_worktrees(fixture: &Fixture) {
    let repository = Repository::open(fixture.path()).expect("open fixture");
    let worktrees = repository.worktrees().expect("retained worktrees");
    assert!(worktrees.len() >= FLOW_SINGLE_CHECK_FLOOR);
    for name in worktrees.iter() {
        let name = name.expect("read worktree name");
        let worktree = repository.find_worktree(name).expect("worktree");
        assert!(worktree.path().is_dir());
        fs::remove_dir_all(worktree.path()).expect("remove fake retained worktree");
        let mut options = WorktreePruneOptions::new();
        options.valid(true).working_tree(false);
        worktree.prune(Some(&mut options)).expect("prune fake worktree");
    }
}

fn clean_report() -> TeardownReport {
    TeardownReport {
        session_id: session_id(),
        scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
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

struct RefusedReasonGuest {
    reason: String,
}

impl LocalCheckGuest for RefusedReasonGuest {
    fn program_path(&self, program: &str) -> Option<PathBuf> {
        (program == "sh").then(|| PathBuf::from(GUEST_PROGRAM))
    }

    fn backend(
        &self,
        _worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, Error> {
        Err(Error::Validation { reason: self.reason.clone() })
    }
}

async fn failing_flow_gate(
    mut fixture: Fixture,
    definitions: Vec<LocalCheckDefinition>,
    guest: Arc<dyn LocalCheckGuest>,
    check_floor: usize,
) -> (FlowNodeResult, LocalCheckRun) {
    let base = fixture.head_oid.clone();
    fixture.commit_all();
    let repository_path = fixture.path().to_str().expect("repository path").to_owned();
    let created = git_engine::create_local_pull_request(
        &repository_path,
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(PR_ID).expect("pull request id"),
            title: FLOW_GATE_LABEL.to_owned(),
            base,
            head: fixture.head_oid.clone(),
        },
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .expect("create gate pull request");
    assert!(matches!(created, git_engine::CreateLocalPullRequestOutcome::Created(_)));
    let data = tempfile::tempdir().expect("gate store directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("gate store"));
    let common = git_engine::repository_identity(&repository_path).expect("repository identity");
    let identity = LocalRepositoryIdentity::new(common.to_str().expect("common path"));
    for definition in definitions {
        store.put_local_check_definition(identity.clone(), definition).await.expect("definition");
    }
    let definitions = store.list_local_check_definitions(identity).await.expect("definitions");
    assert!(definitions.len() >= check_floor);
    let run =
        run_suite(&repository_path, PR_ID, &fixture.head_oid, definitions, Some(guest.as_ref()))
            .await
            .expect("probe check statuses");
    assert!(run.checks.len() >= check_floor);
    assert!(
        run.checks.iter().filter(|check| check.status != LocalCheckStatus::Passed).count()
            >= FLOW_SINGLE_CHECK_FLOOR
    );
    let services = workspace_runtime::agent_runs::RunServices::new(
        Arc::new(workspace_runtime::repository_scope::RepositoryScope::default()),
        Arc::clone(&store),
        workspace_runtime::jobs::GitScheduler::new(Default::default()).expect("gate scheduler"),
        Arc::new(
            agents::LeaseService::new(FLOW_GATE_WORKERS, Arc::new(agents::SystemLeaseClock))
                .expect("gate leases"),
        ),
        workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY,
        workspace_runtime::agent_run_launch::RunLaunchConfig::default(),
    )
    .expect("gate run services");
    let runner = LiveFlowRunner::new(Arc::new(services), store, Some(guest));
    let mut execution = flow_execution::start(
        PR_ID.to_owned(),
        FLOW_GATE_VERSION,
        workspace_runtime::flows::built_in_definition(),
        shared_types::flow::FlowPackage {
            repository_path,
            title: FLOW_GATE_LABEL.to_owned(),
            brief: FLOW_GATE_LABEL.to_owned(),
            target_branch: FLOW_GATE_TARGET.to_owned(),
            plan: None,
            multiplan_approval: None,
        },
        FLOW_GATE_TIME,
    )
    .expect("gate execution");
    execution.plan.push(FLOW_GATE_LABEL.to_owned());
    let author_id = execution
        .definition
        .nodes
        .iter()
        .find(|node| node.kind == shared_types::flow::FlowNodeType::AgentsRun)
        .expect("author definition")
        .id
        .clone();
    let author =
        execution.nodes.iter_mut().find(|node| node.node_id == author_id).expect("author state");
    author.runs.push(shared_types::flow::FlowNodeRun {
        run_id: shared_types::agent_runtime::AgentRunId::generate()
            .expect("author run ID")
            .to_hex(),
        role: shared_types::flow::FlowNodeRunRole::Author,
        local_pull_request_id: Some(PR_ID.to_owned()),
    });
    author.state = shared_types::flow::FlowNodeState::Completed;
    author.attempts = FLOW_GATE_AUTHOR_ATTEMPT;
    execution.events.push(shared_types::flow::FlowExecutionEvent {
        sequence: FLOW_GATE_AUTHOR_ATTEMPT,
        node_id: author_id.clone(),
        state: shared_types::flow::FlowNodeState::Completed,
        outcome: Some(FLOW_GATE_AUTHOR_OUTCOME.to_owned()),
        refusal: None,
        attempt: FLOW_GATE_AUTHOR_ATTEMPT,
        at_ms: FLOW_GATE_TIME,
    });
    let node = execution
        .definition
        .nodes
        .iter()
        .find(|node| node.kind == shared_types::flow::FlowNodeType::DeliveryIntegrate)
        .expect("gate node")
        .clone();
    let (_cancellation, receiver) = watch::channel(false);
    let result = runner
        .execute(&node, &mut execution, &CheckProgress { cancellation: receiver })
        .await
        .expect("flow gate result");
    assert_eq!(result.outcome, FLOW_GATE_FAILED);
    fixture.assert_active_checkout_untouched();
    if run
        .checks
        .iter()
        .any(|check| matches!(check.status, LocalCheckStatus::TeardownFailed { .. }))
    {
        remove_retained_check_worktrees(&fixture);
    }
    (result, run)
}

async fn assert_flow_gate_preserves_exit_with_teardown_residue(exit_code: i32) {
    let fixture = Fixture::new();
    let definition = fixture.script_definition(
        FLOW_FAILED_CHECK,
        &format!("{FLOW_CHECK_OUTPUT_COMMAND}; exit {exit_code}"),
        NORMAL_TIMEOUT_SECS,
    );
    let (result, run) = failing_flow_gate(
        fixture,
        vec![definition],
        Arc::new(FakeGuest::new(Some(GUEST_PROGRAM), Mode::ExecuteWithResidue)),
        FLOW_SINGLE_CHECK_FLOOR,
    )
    .await;
    assert!(run.checks.len() >= FLOW_SINGLE_CHECK_FLOOR);
    let check = run.checks.first().expect("completed check");
    let LocalCheckStatus::TeardownFailed { residue, .. } = &check.status else {
        panic!("completed check must preserve typed teardown refusal");
    };
    assert!(residue.len() >= FLOW_SINGLE_CHECK_FLOOR);
    assert_eq!(
        check.status,
        LocalCheckStatus::TeardownFailed {
            exit_code,
            session_id: session_id(),
            residue: vm_residue(),
        }
    );
    assert!(check.output_excerpt.contains("check output"));
    let LocalCheckVerdict::Red { failed } = &run.verdict else {
        panic!("teardown residue must keep the gate red");
    };
    assert!(failed.len() >= FLOW_SINGLE_CHECK_FLOOR);
    assert_eq!(run.verdict, LocalCheckVerdict::Red { failed: vec![FLOW_FAILED_CHECK.to_owned()] });
    let gate = result.gate_result.expect("gate diagnostics");
    assert_eq!(
        gate,
        format!(
            "red: {FLOW_FAILED_CHECK}\n{FLOW_FAILED_CHECK}: \
             teardown failed with exit code {exit_code}"
        )
    );
}

#[tokio::test]
async fn flow_gate_preserves_successful_command_with_teardown_residue() {
    assert_flow_gate_preserves_exit_with_teardown_residue(SUCCESS_EXIT_CODE).await;
}

#[tokio::test]
async fn flow_gate_preserves_failed_command_with_teardown_residue() {
    assert_flow_gate_preserves_exit_with_teardown_residue(FAILURE_EXIT_CODE).await;
}

#[tokio::test]
async fn check_teardown_budget_covers_native_grace_and_forced_exit_wait() {
    let fixture = Fixture::new();
    let guest = FakeGuest::new(Some(GUEST_PROGRAM), Mode::RequireTeardownBudget);
    let run = run_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition(FLOW_PASSED_CHECK, "sh", NORMAL_TIMEOUT_SECS)],
        Some(&guest),
    )
    .await
    .expect("check with bounded native teardown budget");
    assert!(run.checks.len() >= FLOW_SINGLE_CHECK_FLOOR);
    assert_eq!(run.checks[0].status, LocalCheckStatus::Passed);
    assert_eq!(run.verdict, LocalCheckVerdict::Green);
    fixture.assert_active_checkout_untouched();
    assert_eq!(fixture.worktree_count(), 0);
}

#[tokio::test]
async fn flow_gate_names_backend_launch_refusal() {
    let fixture = Fixture::new();
    let definition = fixture.definition(FLOW_FAILED_CHECK, "sh", NORMAL_TIMEOUT_SECS);
    let (result, run) = failing_flow_gate(
        fixture,
        vec![definition],
        Arc::new(FakeGuest::new(Some(GUEST_PROGRAM), Mode::BootFailure)),
        FLOW_SINGLE_CHECK_FLOOR,
    )
    .await;
    let LocalCheckStatus::LaunchFailed { reason } = &run.checks[0].status else {
        panic!("backend boot refusal expected");
    };
    assert!(reason.contains(&MicroVmRefusal::InvalidGuestProtocol.to_string()));
    let gate = result.gate_result.expect("gate diagnostics");
    assert_eq!(
        gate,
        format!("red: {FLOW_FAILED_CHECK}\n{FLOW_FAILED_CHECK}: launch failed: {reason}")
    );
}

#[tokio::test]
async fn flow_gate_names_only_failed_check_with_exit_code() {
    let fixture = Fixture::new();
    let definitions = vec![
        fixture.script_definition(
            FLOW_PASSED_CHECK,
            &format!("{FLOW_CHECK_OUTPUT_COMMAND}; exit {SUCCESS_EXIT_CODE}"),
            NORMAL_TIMEOUT_SECS,
        ),
        fixture.script_definition(
            FLOW_FAILED_CHECK,
            &format!("{FLOW_CHECK_OUTPUT_COMMAND}; exit {FAILURE_EXIT_CODE}"),
            NORMAL_TIMEOUT_SECS,
        ),
    ];
    let (result, run) = failing_flow_gate(
        fixture,
        definitions,
        Arc::new(FakeGuest::new(Some(GUEST_PROGRAM), Mode::ExecuteLint)),
        FLOW_MIXED_CHECK_FLOOR,
    )
    .await;
    assert_eq!(run.checks.len(), FLOW_MIXED_CHECK_FLOOR);
    assert_eq!(
        run.checks.iter().filter(|check| check.status == LocalCheckStatus::Passed).count(),
        FLOW_SINGLE_CHECK_FLOOR
    );
    let failed = run.checks.iter().find(|check| check.name == FLOW_FAILED_CHECK).expect("failed");
    assert_eq!(failed.status, LocalCheckStatus::Failed { exit_code: FAILURE_EXIT_CODE });
    let gate = result.gate_result.expect("gate diagnostics");
    assert_eq!(
        gate,
        format!(
            "red: {FLOW_FAILED_CHECK}\n{FLOW_FAILED_CHECK}: \
             failed with exit code {FAILURE_EXIT_CODE}"
        )
    );
    assert!(!gate.contains(FLOW_PASSED_CHECK));
}

#[tokio::test]
async fn flow_gate_bounds_multibyte_launch_reason() {
    let limit = shared_types::MAX_LOCAL_CHECK_FAILURE_REASON_BYTES;
    let mut reason =
        format!("{FLOW_REASON_PREFIX}{}", FLOW_REASON_CHARACTER.to_string().repeat(limit));
    if (Error::Validation { reason: reason.clone() }).to_string().is_char_boundary(limit) {
        reason.insert(0, FLOW_REASON_PADDING);
    }
    let error = Error::Validation { reason: reason.clone() }.to_string();
    assert!(error.len() > limit);
    assert!(!error.is_char_boundary(limit));
    let fixture = Fixture::new();
    let definition = fixture.definition(FLOW_FAILED_CHECK, "sh", NORMAL_TIMEOUT_SECS);
    let (result, run) = failing_flow_gate(
        fixture,
        vec![definition],
        Arc::new(RefusedReasonGuest { reason }),
        FLOW_SINGLE_CHECK_FLOOR,
    )
    .await;
    let LocalCheckStatus::LaunchFailed { reason } = &run.checks[0].status else {
        panic!("launch refusal expected");
    };
    let expected_len = error
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index <= limit)
        .last()
        .expect("bounded reason boundary");
    assert_eq!(reason, &error[..expected_len]);
    assert!(reason.len() <= limit);
    assert!(reason.len() + FLOW_REASON_CHARACTER.len_utf8() > limit);
    let gate = result.gate_result.expect("gate diagnostics");
    assert_eq!(
        gate,
        format!("red: {FLOW_FAILED_CHECK}\n{FLOW_FAILED_CHECK}: launch failed: {reason}")
    );
}

#[tokio::test]
async fn flow_gate_names_unavailable_check_reason() {
    let fixture = Fixture::new();
    let definition = fixture.definition(FLOW_FAILED_CHECK, "sh", NORMAL_TIMEOUT_SECS);
    let (result, run) = failing_flow_gate(
        fixture,
        vec![definition],
        Arc::new(UnavailableStartupGuest { not_found: true }),
        FLOW_SINGLE_CHECK_FLOOR,
    )
    .await;
    let LocalCheckStatus::Unavailable { reason } = &run.checks[0].status else {
        panic!("unavailable check expected");
    };
    let gate = result.gate_result.expect("gate diagnostics");
    assert_eq!(
        gate,
        format!("red: {FLOW_FAILED_CHECK}\n{FLOW_FAILED_CHECK}: unavailable: {reason}")
    );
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

struct CheckProgress {
    cancellation: watch::Receiver<bool>,
}

impl FlowProgress for CheckProgress {
    fn ensure_active(&self) -> shared_errors::Result<()> {
        if *self.cancellation.borrow() {
            Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged })
        } else {
            Ok(())
        }
    }

    fn cancelled<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let mut cancellation = self.cancellation.clone();
            loop {
                if *cancellation.borrow_and_update() {
                    return;
                }
                if cancellation.changed().await.is_err() {
                    return;
                }
            }
        })
    }

    fn persist<'a>(
        &'a self,
        _execution: &'a shared_types::flow::FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn flow_check_cancellation_waits_for_guest_teardown_and_removes_worktree() {
    let fixture = Fixture::new();
    let guest = Arc::new(FakeGuest::new(Some(GUEST_PROGRAM), Mode::Hang));
    let path = fixture.path().to_str().expect("path").to_owned();
    let head = fixture.head_oid.clone();
    let stopping = Arc::clone(&guest.stopping);
    let gate = Arc::clone(&guest.stop_gate);
    let attempted = Arc::clone(&guest.attempted);
    let (cancellation, receiver) = watch::channel(false);
    let run = tokio::spawn(async move {
        let definition = LocalCheckDefinition {
            name: "cancelled-flow-check".to_owned(),
            program: "sh".to_owned(),
            args: Vec::new(),
            timeout_secs: NORMAL_TIMEOUT_SECS,
        };
        let checks = resolve_local_check_programs(vec![definition], Some(guest.as_ref()));
        run_flow_check_suite_contained(
            &path,
            PR_ID,
            &head,
            checks,
            Some(guest.as_ref()),
            &CheckProgress { cancellation: receiver },
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(WAIT_SECS), async {
        while !attempted.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    })
    .await
    .expect("guest started");
    cancellation.send_replace(true);
    tokio::time::timeout(Duration::from_secs(WAIT_SECS), async {
        while !stopping.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    })
    .await
    .expect("guest stop began");
    assert_eq!(fixture.worktree_count(), 1);
    assert!(!run.is_finished());
    gate.notify_one();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(WAIT_SECS), run)
            .await
            .expect("check deadline")
            .expect("check task"),
        Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged })
    ));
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
async fn repository_loss_during_worker_startup_is_unavailable() {
    let fixture = Fixture::new();
    for not_found in [false, true] {
        let guest = UnavailableStartupGuest { not_found };
        let run = run_suite(
            fixture.path().to_str().expect("path"),
            PR_ID,
            &fixture.head_oid,
            vec![fixture.definition("startup", "sh", NORMAL_TIMEOUT_SECS)],
            Some(&guest),
        )
        .await
        .expect("run");
        assert_eq!(run.checks.len(), 1);
        assert_eq!(
            run.checks[0].status,
            LocalCheckStatus::Unavailable { reason: "check worktree is unavailable".to_owned() }
        );
        assert_eq!(fixture.worktree_count(), 0);
    }
}

#[test]
fn repository_loss_during_worker_wait_is_unavailable() {
    let errors = [
        Error::RepositoryPathUnavailable { path: PathBuf::from(GUEST_WORKTREE_PREFIX) },
        Error::RepositoryNotFound { path: PathBuf::from(GUEST_WORKTREE_PREFIX) },
    ];
    assert_eq!(errors.len(), 2);
    for error in errors {
        let status = classify_wait(Err(WorkerProcessWaitError {
            outcome: None,
            error: Box::new(WorkerError::Operation(error)),
        }));
        assert!(matches!(status, LocalCheckStatus::Unavailable { .. }));
    }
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
    let LocalCheckStatus::TeardownFailed { residue, .. } = &run.checks[0].status else {
        panic!("uncertain teardown must retain the completed check outcome");
    };
    assert!(residue.len() >= FLOW_SINGLE_CHECK_FLOOR);
    assert_eq!(
        run.checks[0].status,
        LocalCheckStatus::TeardownFailed {
            exit_code: SUCCESS_EXIT_CODE,
            session_id: session_id(),
            residue: vm_residue(),
        }
    );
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
            error: Box::new(WorkerError::Operation(Error::Repo {
                operation: ADVISORY_OPERATION,
                path: None,
                detail: "release failed".to_owned(),
            })),
        }))
    };
    assert_eq!(release_error(WorkerOutcome::Exited { code: 0 }), LocalCheckStatus::Passed);
    assert_eq!(
        release_error(WorkerOutcome::Exited { code: NONZERO_EXIT }),
        LocalCheckStatus::Failed { exit_code: i32::from(NONZERO_EXIT) }
    );
}

#[test]
fn completed_check_preserves_outcome_through_nested_teardown_failures() {
    let teardown = || {
        WorkerError::Operation(Error::MicroVmTeardown {
            session_id: session_id(),
            residue: vm_residue(),
        })
    };
    let mut classified = 0;
    for (outcome, exit_code) in [
        (WorkerOutcome::Exited { code: SUCCESS_EXIT_CODE as u8 }, SUCCESS_EXIT_CODE),
        (WorkerOutcome::Exited { code: NONZERO_EXIT }, i32::from(NONZERO_EXIT)),
        (
            WorkerOutcome::Signaled {
                signal: WorkerSignal::try_from(TERMINATION_SIGNAL).expect("termination signal"),
            },
            -i32::from(TERMINATION_SIGNAL),
        ),
    ] {
        for error in [
            teardown(),
            WorkerError::StoppingFailed {
                cause: Box::new(teardown()),
                completion: Box::new(WorkerError::JoinFailed),
            },
            WorkerError::StoppingFailed {
                cause: Box::new(WorkerError::Cancelled),
                completion: Box::new(teardown()),
            },
            WorkerError::ReleaseFailed {
                cause: Box::new(teardown()),
                release: Box::new(WorkerError::JoinFailed),
            },
            WorkerError::ReleaseFailed {
                cause: Box::new(WorkerError::JoinFailed),
                release: Box::new(WorkerError::StoppingFailed {
                    cause: Box::new(WorkerError::Cancelled),
                    completion: Box::new(teardown()),
                }),
            },
        ] {
            let status = classify_wait(Err(WorkerProcessWaitError {
                outcome: Some(outcome),
                error: Box::new(error),
            }));
            let LocalCheckStatus::TeardownFailed { residue, .. } = &status else {
                panic!("typed teardown failure expected");
            };
            assert!(residue.len() >= FLOW_SINGLE_CHECK_FLOOR);
            assert_eq!(
                status,
                LocalCheckStatus::TeardownFailed {
                    exit_code,
                    session_id: session_id(),
                    residue: vm_residue(),
                }
            );
            classified += 1;
        }
    }
    assert!(classified >= TEARDOWN_CASE_FLOOR);
}

#[test]
fn teardown_failure_without_command_exit_cannot_claim_check_completion() {
    let mut refused = 0;
    for outcome in [None, Some(WorkerOutcome::LaunchFailed {}), Some(WorkerOutcome::Fenced {})] {
        let status = classify_wait(Err(WorkerProcessWaitError {
            outcome,
            error: Box::new(WorkerError::Operation(Error::MicroVmTeardown {
                session_id: session_id(),
                residue: vm_residue(),
            })),
        }));
        let LocalCheckStatus::LaunchFailed { reason } = status else {
            panic!("unknown command outcome must remain a launch refusal");
        };
        assert!(reason.contains(SESSION_ID));
        assert!(reason.contains("VmProcess"));
        refused += 1;
    }
    assert!(refused >= UNKNOWN_OUTCOME_CASE_FLOOR);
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
                error: Box::new(error),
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
