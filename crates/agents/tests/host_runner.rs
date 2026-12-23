#[path = "private/run_fence.rs"]
mod run_fence;
use run_fence::AllowRunStartFence;

use agents::microvm::task_protocol::MAX_OUTPUT_BYTES;
use agents::{
    AgentRunner, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerSession,
    GuestLaunchProfile, GuestRunLaunch, GuestTask, HostContainedWorkerBackend, HostRunner,
    LeaseError, LeaseService, RepositoryLeaseFence, RunContext, RunHandle, RunnerExitEvidence,
    RunnerOutputFrame, RunnerStopVerdict, SystemLeaseClock, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile, WorkerTiming, WorktreeAuthority,
};
use git_engine::AgentWorktreeIdentity;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt, WorktreeId,
};
use shared_types::microvm::{GuestExit, SessionEvent};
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
const REFUSED_ENVIRONMENT_NAME: &str = "SSH_AUTH_SOCK";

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
async fn host_run_last_output_line_arrives_on_fast_exit() {
    let (_scratch, directory) = canonical_tempdir();
    let script = write_script(&directory, "fast.sh", "#!/bin/sh\necho fast-exit-line-done\n");
    let context =
        host_context(&directory, &script, Vec::new(), default_limits(), Vec::new(), Vec::new());
    let runner = HostRunner::new();
    let handle = runner.start(context).await.expect("host run starts");
    let captured = drain_stdout(&handle).await;
    assert!(captured.contains("fast-exit-line-done"));
    let report = runner.stop(&handle).await.expect("stop confirmed");
    assert!(report.confirmed());
}

#[tokio::test]
async fn host_run_stop_kills_a_grandchild_that_ignores_sigterm() {
    let (_scratch, directory) = canonical_tempdir();
    let pidfile = directory.join("grandchild.pid");
    let script = write_script(
        &directory,
        "leader.sh",
        "#!/bin/sh\n(trap '' TERM; sleep 30) &\necho $! > \"$1\"\necho leader-ready\nsleep 30\n",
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
    let mut output = handle.take_output().await.expect("output stream");
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match output.recv().await.expect("output frame") {
                Some(RunnerOutputFrame::Stdout(bytes))
                    if String::from_utf8_lossy(bytes.as_slice()).contains("leader-ready") =>
                {
                    break;
                }
                Some(RunnerOutputFrame::Terminal(_)) | None => {
                    panic!("leader exited before announcing readiness");
                }
                Some(_) => {}
            }
        }
    })
    .await
    .expect("leader announces readiness within the test bound");
    let grandchild_pid =
        std::fs::read_to_string(&pidfile).expect("grandchild pid recorded").trim().to_owned();
    assert!(!grandchild_pid.is_empty());
    let report = runner.stop(&handle).await.expect("stop confirmed");
    assert!(report.confirmed());
    let probe = std::process::Command::new("kill")
        .arg("-0")
        .arg(&grandchild_pid)
        .status()
        .expect("kill -0 probe runs");
    assert!(!probe.success(), "grandchild {grandchild_pid} is still alive after stop");
}

#[tokio::test]
async fn host_run_refuses_a_disallowed_environment_name() {
    let (_scratch, directory) = canonical_tempdir();
    let script = write_script(&directory, "dump_env.sh", "#!/bin/sh\nenv\n");
    let context = host_context(
        &directory,
        &script,
        Vec::new(),
        default_limits(),
        vec![REFUSED_ENVIRONMENT_NAME.to_owned()],
        vec![(OsString::from(REFUSED_ENVIRONMENT_NAME), OsString::from("/tmp/fake-agent.sock"))],
    );
    let runner = HostRunner::new();
    match runner.start(context).await {
        Ok(_) => panic!("a credential-shaped name must be refused"),
        Err(error) => assert!(matches!(
            error,
            Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestLaunchEnvironment, .. }
        )),
    }
}

#[tokio::test]
async fn host_check_timeout_ends_confirmed_with_no_zombie() {
    let (_scratch, directory) = canonical_tempdir();
    let script = write_script(&directory, "slow_check.sh", "#!/bin/sh\nsleep 30\n");
    let profile = Arc::new(
        WorkerProcessProfile::new(script, Vec::new(), Vec::new()).expect("worker profile"),
    );
    let limits = WorkerProcessLimits {
        max_runtime: Duration::from_millis(300),
        termination_grace: Duration::from_millis(200),
        drain_deadline: Duration::from_millis(500),
        output_updates: OUTPUT_CAPACITY,
    };
    let task =
        GuestTask::new(WorkerProcessLaunch { profile, input: None, limits }).expect("guest task");
    let backend = HostContainedWorkerBackend::new();
    backend.preflight(&task).expect("preflight accepts an absolute executable");
    let id = backend.session_id().expect("session id");
    let directory_handle = Arc::new(File::open(&directory).expect("open worktree directory"));
    let launch = ContainedVmLaunch::new(directory.clone(), directory.clone(), directory_handle, 1);
    let mut session = backend.start(id.clone(), launch).await.expect("check session starts");
    session.acknowledge(&task).await.expect("check process spawns");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match session.next_event().await.expect("check event") {
                Some(SessionEvent::Exited { .. }) | None => break,
                Some(_) => {}
            }
        }
    })
    .await
    .expect("the timed-out check reaches an exit event within the test bound");
    let report = session.stop().await.expect("check stop");
    assert!(report.guest_stopped);
    assert!(report.sidecars_reaped);
    assert!(report.mounts_released);
    assert!(report.overlay_removed);
    assert!(report.residue.is_empty());
}

#[tokio::test]
async fn host_run_enforces_the_output_byte_limit() {
    let (_scratch, directory) = canonical_tempdir();
    let overflow_bytes = MAX_OUTPUT_BYTES + 4096;
    let script = write_script(
        &directory,
        "flood.sh",
        &format!("#!/bin/sh\nhead -c {overflow_bytes} /dev/zero\nsleep 30\n"),
    );
    let limits = WorkerProcessLimits {
        max_runtime: Duration::from_secs(2),
        termination_grace: Duration::from_millis(200),
        drain_deadline: Duration::from_millis(500),
        output_updates: OUTPUT_CAPACITY,
    };
    let context = host_context(&directory, &script, Vec::new(), limits, Vec::new(), Vec::new());
    let runner = HostRunner::new();
    let handle = runner.start(context).await.expect("host run starts");
    tokio::time::timeout(Duration::from_secs(5), handle.terminal_waiter())
        .await
        .expect("the output cap ends the run within the test bound")
        .expect("terminal state confirmed");
    let report = runner.stop(&handle).await.expect("stop confirmed");
    assert!(report.confirmed());
    assert!(matches!(
        report.verdict(),
        RunnerStopVerdict::Exited(RunnerExitEvidence::MicroVm(GuestExit::Failed {
            stage: MicroVmStage::Stream
        }))
    ));
}
