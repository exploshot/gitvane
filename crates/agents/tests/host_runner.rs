#[path = "private/run_fence.rs"]
mod run_fence;
use run_fence::AllowRunStartFence;

use agents::{
    AgentRunner, GuestLaunchProfile, GuestRunLaunch, HostRunner, LeaseError, LeaseService,
    RepositoryLeaseFence, RunContext, RunHandle, RunnerExitEvidence, RunnerOutputFrame,
    RunnerStopVerdict, SystemLeaseClock, WorkerProcessLimits, WorkerTiming, WorktreeAuthority,
};
use git_engine::AgentWorktreeIdentity;
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt, WorktreeId,
};
use shared_types::microvm::GuestExit;
use std::ffi::OsString;
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const WORKER_CAPACITY: usize = 1;
const OUTPUT_CAPACITY: usize = 4;
const OWNER: &str = "tester";
const TASK: &str = "host-runner-test";
const FORBIDDEN_ENVIRONMENT_NAME: &str = "GITVANE_TEST_FORBIDDEN_SECRET";
const FORBIDDEN_ENVIRONMENT_VALUE: &str = "must-not-leak-9f2c6b";
const ALLOWED_ENVIRONMENT_NAME: &str = "GITVANE_TEST_ALLOWED";
const ALLOWED_ENVIRONMENT_VALUE: &str = "allowed-value-7a1d";

struct TestWorktreeAuthority {
    path: PathBuf,
    common: PathBuf,
}

impl WorktreeAuthority for TestWorktreeAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }

    fn common_repository_path(&self) -> &Path {
        &self.common
    }

    fn validate(&self) -> agents::LeaseResult<()> {
        Ok(())
    }

    fn validate_directory(&self, directory: &File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(LeaseError::AuthorityRefused)
        }
    }
}

fn canonical_tempdir() -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let canonical = scratch.path().canonicalize().expect("canonical scratch path");
    (scratch, canonical)
}

fn write_script(directory: &Path, name: &str, body: &str) -> PathBuf {
    let path = directory.join(name);
    let mut file = File::create(&path).expect("script file");
    file.write_all(body.as_bytes()).expect("script contents");
    let mut permissions = file.metadata().expect("script metadata").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("script executable");
    path
}

fn worktree_identity(path: &Path) -> AgentWorktreeIdentity {
    AgentWorktreeIdentity {
        repository_id: path.to_string_lossy().into_owned(),
        worktree_id: WorktreeId::from_bytes([9; 16]),
        canonical_path: path.to_path_buf(),
        admin_identity: "gitvane-host-runner-test".to_owned(),
    }
}

fn host_context(
    directory: &Path,
    program: &Path,
    arguments: Vec<String>,
    limits: WorkerProcessLimits,
    environment_names: Vec<String>,
    environment: Vec<(OsString, OsString)>,
) -> RunContext {
    let service = Arc::new(
        LeaseService::new(WORKER_CAPACITY, Arc::new(SystemLeaseClock)).expect("lease service"),
    );
    let worktree_handle = service
        .register_worktree(Arc::new(TestWorktreeAuthority {
            path: directory.to_path_buf(),
            common: directory.to_path_buf(),
        }))
        .expect("worktree handle");
    RunContext {
        run_id: AgentRunId::generate().expect("run id"),
        attempt: RunAttempt::new(0),
        worktree: worktree_identity(directory),
        required_isolation: IsolationClass::Host,
        lease_fence: RepositoryLeaseFence::new(1).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: directory.to_string_lossy().into_owned(),
        worktree_handle,
        account_lease: None,
        egress_account_id: None,
        owner: OWNER.to_owned(),
        task: TASK.to_owned(),
        input: AgentRunInput::new(
            BoundedText::new(TASK.to_owned()).expect("task text"),
            Vec::new(),
        )
        .expect("run input"),
        timing: WorkerTiming {
            ttl: Duration::from_secs(30),
            heartbeat_interval: Duration::from_secs(1),
        },
        launch: GuestRunLaunch {
            profile: GuestLaunchProfile {
                program: program.to_string_lossy().into_owned(),
                arguments,
                environment_names,
            },
            environment,
            limits,
        },
        lane_launch: None,
        guest_mcp: None,
        environment: None,
        restored_environment_key: None,
    }
}

async fn drain_stdout(handle: &RunHandle) -> String {
    let mut output = handle.take_output().await.expect("output stream");
    let mut captured = Vec::new();
    loop {
        match output.recv().await.expect("output frame") {
            Some(RunnerOutputFrame::Stdout(bytes)) => captured.extend_from_slice(bytes.as_slice()),
            Some(RunnerOutputFrame::Terminal(_)) | None => break,
            Some(_) => {}
        }
    }
    String::from_utf8_lossy(&captured).into_owned()
}

fn default_limits() -> WorkerProcessLimits {
    WorkerProcessLimits {
        max_runtime: Duration::from_secs(5),
        termination_grace: Duration::from_millis(200),
        drain_deadline: Duration::from_millis(500),
        output_updates: OUTPUT_CAPACITY,
    }
}

#[tokio::test]
async fn host_run_environment_allow_list_excludes_ambient_secrets_from_the_child() {
    // SAFETY: test-local env var, not read by any other concurrent test.
    unsafe {
        std::env::set_var(FORBIDDEN_ENVIRONMENT_NAME, FORBIDDEN_ENVIRONMENT_VALUE);
    }
    let (_scratch, directory) = canonical_tempdir();
    let script = write_script(&directory, "dump_env.sh", "#!/bin/sh\nenv\n");
    let context = host_context(
        &directory,
        &script,
        Vec::new(),
        default_limits(),
        vec![ALLOWED_ENVIRONMENT_NAME.to_owned()],
        vec![(OsString::from(ALLOWED_ENVIRONMENT_NAME), OsString::from(ALLOWED_ENVIRONMENT_VALUE))],
    );
    let runner = HostRunner::new();
    let handle = runner.start(context).await.expect("host run starts");
    let captured = drain_stdout(&handle).await;
    unsafe {
        std::env::remove_var(FORBIDDEN_ENVIRONMENT_NAME);
    }
    assert!(!captured.contains(FORBIDDEN_ENVIRONMENT_NAME));
    assert!(!captured.contains(FORBIDDEN_ENVIRONMENT_VALUE));
    assert!(captured.contains(&format!("{ALLOWED_ENVIRONMENT_NAME}={ALLOWED_ENVIRONMENT_VALUE}")));
    assert!(captured.lines().any(|line| line.starts_with("HOME=")));
    let report = runner.stop(&handle).await.expect("stop confirmed");
    assert!(report.confirmed());
}

#[tokio::test]
async fn host_run_stop_kills_the_whole_process_group_including_a_grandchild() {
    let (_scratch, directory) = canonical_tempdir();
    let pidfile = directory.join("grandchild.pid");
    let script = write_script(
        &directory,
        "leader.sh",
        "#!/bin/sh\n(trap '' TERM; sleep 30) &\necho $! > \"$1\"\necho leader-started\n",
    );
    let context = host_context(
        &directory,
        &script,
        vec![pidfile.to_string_lossy().into_owned()],
        default_limits(),
        Vec::new(),
        Vec::new(),
    );
    let runner = HostRunner::new();
    let handle = runner.start(context).await.expect("host run starts");
    tokio::time::timeout(Duration::from_secs(3), handle.terminal_waiter())
        .await
        .expect("leader and group settle within the bound")
        .expect("terminal state confirmed");
    let grandchild_pid =
        std::fs::read_to_string(&pidfile).expect("grandchild pid recorded").trim().to_owned();
    assert!(!grandchild_pid.is_empty());
    let probe = std::process::Command::new("kill")
        .arg("-0")
        .arg(&grandchild_pid)
        .status()
        .expect("kill -0 probe runs");
    assert!(!probe.success(), "grandchild {grandchild_pid} is still alive after group stop");
    let report = runner.stop(&handle).await.expect("stop confirmed");
    assert!(report.confirmed());
    assert!(matches!(
        report.verdict(),
        RunnerStopVerdict::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code { code: 0 }))
    ));
}

#[tokio::test]
async fn host_run_auto_stops_at_the_time_limit() {
    let (_scratch, directory) = canonical_tempdir();
    let script = write_script(&directory, "sleepy.sh", "#!/bin/sh\nsleep 30\n");
    let limits = WorkerProcessLimits {
        max_runtime: Duration::from_millis(300),
        termination_grace: Duration::from_millis(200),
        drain_deadline: Duration::from_millis(200),
        output_updates: OUTPUT_CAPACITY,
    };
    let context = host_context(&directory, &script, Vec::new(), limits, Vec::new(), Vec::new());
    let runner = HostRunner::new();
    let handle = runner.start(context).await.expect("host run starts");
    let started = std::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(3), handle.terminal_waiter())
        .await
        .expect("auto-stop reaches terminal before the test bound")
        .expect("terminal state confirmed");
    assert!(started.elapsed() < Duration::from_secs(3));
    let report = runner.stop(&handle).await.expect("stop confirmed");
    assert!(report.confirmed());
}
