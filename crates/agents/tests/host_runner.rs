#[path = "private/run_context.rs"]
mod run_context;

use agents::{
    AgentRunner, ContainedVmLaunch, ContainedWorkerBackend, GuestTask, HostContainedWorkerBackend,
    HostRunner, RunContext, RunnerControlFrame, RunnerExitEvidence, RunnerOutputFrame,
    RunnerStopVerdict, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile,
};
use git_engine::AgentWorktreeIdentity;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::agent_runtime::WorktreeId;
use shared_types::microvm::{GuestExit, SessionEvent};
use std::ffi::OsString;
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const OUTPUT_CAPACITY: usize = 4;
const TEST_OUTPUT_BYTES: u64 = 2 * 1024 * 1024;
const REFUSED_ENVIRONMENT_NAME: &str = "SSH_AUTH_SOCK";

fn canonical_tempdir() -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let canonical = scratch.path().canonicalize().expect("canonical scratch path");
    (scratch, canonical)
}

fn write_script(directory: &Path, name: &str, body: &str) -> PathBuf {
    let path = directory.join(name);
    std::fs::write(&path, body).expect("script contents");
    let mut permissions = std::fs::metadata(&path).expect("script metadata").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("script executable");
    path
}

fn host_context(directory: &Path, program: &Path) -> RunContext {
    let worktree = AgentWorktreeIdentity {
        repository_id: directory.to_string_lossy().into_owned(),
        worktree_id: WorktreeId::from_bytes([9; 16]),
        canonical_path: directory.to_path_buf(),
        admin_identity: "gitvane-host-runner-test".to_owned(),
    };
    run_context::context(worktree, directory.to_path_buf(), program)
}

fn stdout_bytes(frames: &[RunnerOutputFrame]) -> impl Iterator<Item = &u8> {
    frames.iter().flat_map(|frame| match frame {
        RunnerOutputFrame::Stdout(bytes) => bytes.as_slice(),
        _ => &[],
    })
}

async fn run_script(body: &str) -> (Vec<RunnerOutputFrame>, agents::RunnerStopReport) {
    let (_scratch, directory) = canonical_tempdir();
    let script = write_script(&directory, "run.sh", body);
    let mut context = host_context(&directory, &script);
    context.launch.limits.max_runtime = Duration::from_secs(30);
    let runner = HostRunner::new(Arc::new(|| Ok(TEST_OUTPUT_BYTES)));
    let handle = runner.start(context).await.expect("host run");
    let mut output = handle.take_output().await.expect("output");
    let mut frames = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(frame) = output.recv().await.expect("ordered output") {
            frames.push(frame);
        }
    })
    .await
    .expect("output ends before the runtime bound");
    (frames, runner.stop(&handle).await.expect("stop proof"))
}

#[tokio::test]
async fn host_run_last_output_line_arrives_on_fast_exit() {
    let (frames, report) = run_script("#!/bin/sh\necho fast-exit-line-done\n").await;
    assert!(frames.iter().any(|frame| matches!(frame, RunnerOutputFrame::Stdout(bytes) if bytes.as_slice() == b"fast-exit-line-done\n")));
    assert!(report.confirmed());
}

#[tokio::test]
async fn host_run_stop_kills_a_grandchild_that_ignores_sigterm() {
    let (_scratch, directory) = canonical_tempdir();
    let pidfile = directory.join("grandchild.pid");
    let script = write_script(
        &directory,
        "leader.sh",
        "#!/bin/sh\n(trap '' TERM; echo ready > \"$1.ready\"; exec sleep 30) &\necho $! > \"$1\"\nwhile [ ! -s \"$1.ready\" ]; do sleep 0.01; done\necho leader-ready\nsleep 30\n",
    );
    let mut context = host_context(&directory, &script);
    context.launch.profile.arguments = vec![pidfile.to_string_lossy().into_owned()];
    let runner = HostRunner::new(Arc::new(|| Ok(TEST_OUTPUT_BYTES)));
    let handle = runner.start(context).await.expect("host run starts");
    let mut output = handle.take_output().await.expect("output stream");
    let ready = tokio::time::timeout(Duration::from_secs(3), output.recv())
        .await
        .expect("ready bound")
        .expect("ready frame");
    assert!(matches!(ready, Some(RunnerOutputFrame::Stdout(_))));
    let grandchild_pid =
        std::fs::read_to_string(&pidfile).expect("grandchild pid recorded").trim().to_owned();
    assert!(!grandchild_pid.is_empty());
    let report = runner.stop(&handle).await.expect("stop confirmed");
    assert!(report.confirmed());
    #[cfg(target_os = "linux")]
    let stopped = match std::fs::read_to_string(format!("/proc/{grandchild_pid}/stat")) {
        Ok(stat) => stat.rsplit_once(')').expect("stat").1.trim_start().starts_with('Z'),
        Err(error) => {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
            true
        }
    };
    #[cfg(target_os = "macos")]
    let stopped = matches!(
        rustix::process::test_kill_process(
            rustix::process::Pid::from_raw(grandchild_pid.parse().expect("pid")).expect("pid")
        ),
        Err(rustix::io::Errno::SRCH)
    );
    assert!(stopped, "grandchild remains live");
}

#[tokio::test]
async fn host_run_refuses_a_disallowed_environment_name() {
    let (_scratch, directory) = canonical_tempdir();
    let script = write_script(&directory, "dump_env.sh", "#!/bin/sh\nenv\n");
    let mut context = host_context(&directory, &script);
    context.launch.profile.environment_names = vec![REFUSED_ENVIRONMENT_NAME.to_owned()];
    context.launch.environment =
        vec![(OsString::from(REFUSED_ENVIRONMENT_NAME), OsString::from("/unavailable/agent.sock"))];
    let runner = HostRunner::new(Arc::new(|| Ok(TEST_OUTPUT_BYTES)));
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
    let profile =
        WorkerProcessProfile::new(script, Vec::new(), Vec::new()).expect("worker profile");
    let limits = WorkerProcessLimits {
        max_runtime: Duration::from_millis(300),
        termination_grace: Duration::from_millis(200),
        drain_deadline: Duration::from_millis(500),
        output_updates: OUTPUT_CAPACITY,
    };
    let task =
        GuestTask::new(WorkerProcessLaunch { profile: Arc::new(profile), input: None, limits })
            .expect("guest task");
    let backend = HostContainedWorkerBackend::default();
    backend.preflight(&task).expect("preflight accepts an absolute executable");
    let id = backend.session_id().expect("session id");
    let directory_handle = Arc::new(File::open(&directory).expect("open worktree directory"));
    let launch = ContainedVmLaunch::new(directory.clone(), directory.clone(), directory_handle, 1);
    let mut session = backend.start(id.clone(), launch).await.expect("check session starts");
    session.acknowledge(&task).await.expect("check process spawns");
    let exit = tokio::time::timeout(Duration::from_secs(5), session.next_event())
        .await
        .expect("exit bound")
        .expect("check event");
    assert!(matches!(exit, Some(SessionEvent::Exited { .. })));
    let report = session.stop().await.expect("check stop");
    assert!(report.guest_stopped);
    assert!(report.sidecars_reaped);
    assert!(report.mounts_released);
    assert!(report.overlay_removed);
    assert!(report.residue.is_empty());
}

#[tokio::test]
async fn host_run_enforces_the_output_byte_limit() {
    let overflow_bytes = TEST_OUTPUT_BYTES + 4096;
    let (frames, report) =
        run_script(&format!("#!/bin/sh\nhead -c {overflow_bytes} /dev/zero\nsleep 30\n")).await;
    let bytes = stdout_bytes(&frames).count();
    assert!(bytes > 1024 * 1024 && (bytes as u64) < TEST_OUTPUT_BYTES);
    assert!(frames.iter().any(|frame| matches!(frame, RunnerOutputFrame::Control(RunnerControlFrame::OutputTruncated { dropped_bytes }) if *dropped_bytes > 0)));
    assert!(report.confirmed());
    assert!(matches!(
        report.verdict(),
        RunnerStopVerdict::Exited(RunnerExitEvidence::MicroVm(GuestExit::Failed {
            stage: MicroVmStage::Stream
        }))
    ));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn host_run_cuts_off_a_setsid_childs_output_without_blocking_stop() {
    let (frames, report) =
        run_script("#!/bin/sh\npython3 -c 'import os,time; os.setsid(); print(os.getpid(), flush=True); open(\"detached.ready\", \"w\").close(); time.sleep(30)' &\nwhile [ ! -e detached.ready ]; do sleep 0.01; done\n").await;
    let pid_bytes: Vec<u8> = stdout_bytes(&frames).copied().collect();
    let pid: i32 = std::str::from_utf8(&pid_bytes).expect("pid text").trim().parse().expect("pid");
    rustix::process::kill_process_group(
        rustix::process::Pid::from_raw(pid).expect("group"),
        rustix::process::Signal::KILL,
    )
    .expect("detached group cleanup");
    assert_eq!(
        report.verdict(),
        RunnerStopVerdict::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code { code: 0 }))
    );
    assert!(report.confirmed());
    assert!(frames.iter().any(|frame| matches!(
        frame,
        RunnerOutputFrame::Control(RunnerControlFrame::OutputCutOff)
    )));
}
