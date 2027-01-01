#[path = "private/run_context.rs"]
mod run_context;

use agents::{
    AgentRunner, ContainedVmLaunch, ContainedWorkerBackend, GuestCommandSpec, GuestStdinMode,
    GuestTask, HostContainedWorkerBackend, HostKeyLease, HostKeyRunCredential, HostRelayListener,
    HostRunner, LaneLaunch, PersistedHostProcessIdentity, PreparedLaneLaunch, RepositoryLeaseFence,
    RunContext, RunnerControlFrame, RunnerExitEvidence, RunnerOutputFrame, RunnerStopVerdict,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile,
};
use engine_git::AgentWorktreeIdentity;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, ModelKeyRefusal};
use shared_types::agent_runtime::{AgentRunId, RunAttempt, WorktreeId};
use shared_types::microvm::{GuestExit, SessionEvent};
use std::ffi::OsString;
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;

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
    let runner = HostRunner::new(
        Arc::new(|| Ok(TEST_OUTPUT_BYTES)),
        Arc::new(|_run_id| Ok(None)),
        Arc::new(|_run_id, _identity| Ok(())),
    );
    let handle = runner.start(context).await.expect("host run");
    let mut output = handle.take_output().await.expect("output");
    let mut frames = Vec::new();
    while let Some(frame) = output.recv().await.expect("ordered output") {
        frames.push(frame);
    }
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
    let runner = HostRunner::new(
        Arc::new(|| Ok(TEST_OUTPUT_BYTES)),
        Arc::new(|_run_id| Ok(None)),
        Arc::new(|_run_id, _identity| Ok(())),
    );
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
    let runner = HostRunner::new(
        Arc::new(|| Ok(TEST_OUTPUT_BYTES)),
        Arc::new(|_run_id| Ok(None)),
        Arc::new(|_run_id, _identity| Ok(())),
    );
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
    assert!(matches!(
        exit,
        Some(SessionEvent::Exited {
            outcome: GuestExit::Failed { stage: MicroVmStage::Stream },
            ..
        })
    ));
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
    assert!(bytes > 1024 * 1024 && (bytes as u64) <= TEST_OUTPUT_BYTES);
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

const RUN_VALUE: &str = "gitvane-host-key-run-value";
const PASSED_VALUE: &str = "passed-server-value";
const KEY_RUN_MARKER: &str = "GITVANE_HOST_KEY_RUN_TEST";
const KEY_RUN_BYTES: usize = 200_000;
const KEY_RUN_PROGRAM: &str = r#"#!/bin/sh
trap '[ -e "$CLAUDE_CONFIG_DIR/revoked" ] && : > "$CLAUDE_CONFIG_DIR/revoked-first"; exit 0' TERM
echo $$ > "$CLAUDE_CONFIG_DIR/pid"
head -c 200000 /dev/zero | tr '\0' x
printf 'task:%s:' "$(($(wc -c)))"
printf '%s:out:%s' "$DOCS_TOKEN" "${ANTHROPIC_API_KEY%key-run-value}"
sleep 0.5
printf 'key-run-value:end\n'
sleep 0.5
printf 'err:%s:%s:end\n' "$ANTHROPIC_API_KEY" "$DOCS_TOKEN" >&2
while :; do sleep 0.05; done
"#;

struct RecordingLease {
    directory: PathBuf,
    closed_after_group: Arc<AtomicBool>,
    refusal: watch::Sender<Option<Error>>,
}

impl HostKeyLease for RecordingLease {
    fn base_url(&self) -> &str {
        "http://127.0.0.1:9"
    }

    fn run_value(&self) -> &str {
        RUN_VALUE
    }

    fn revoke(&self) {
        std::fs::write(self.directory.join("revoked"), "").expect("revocation record");
    }

    fn refusal(&self) -> watch::Receiver<Option<Error>> {
        self.refusal.subscribe()
    }
}

impl Drop for RecordingLease {
    fn drop(&mut self) {
        let pid = std::fs::read_to_string(self.directory.join("pid")).expect("program pid");
        let group = rustix::process::Pid::from_raw(pid.trim().parse().expect("pid")).expect("pid");
        let ended = rustix::process::test_kill_process_group(group) == Err(rustix::io::Errno::SRCH);
        self.closed_after_group.store(ended, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn host_key_run_hides_its_value_and_keeps_the_address_until_the_group_ended() {
    if std::env::var_os(KEY_RUN_MARKER).is_none() {
        let programs = tempfile::tempdir().expect("program directory");
        write_script(programs.path(), "claude", KEY_RUN_PROGRAM);
        let path = std::env::var_os("PATH").expect("search path");
        let paths =
            std::iter::once(programs.path().to_path_buf()).chain(std::env::split_paths(&path));
        let output = git_fixtures::test_process(&git_fixtures::this_test())
            .env("PATH", std::env::join_paths(paths).expect("joined search path"))
            .env(KEY_RUN_MARKER, "1")
            .env_remove("SHELL")
            .output()
            .expect("isolated key run");
        git_fixtures::assert_one_test_ran(&output);
        return;
    }
    let (_root, repo) = git_fixtures::repository();
    git_fixtures::commit_file_at(&repo, "file.txt", "content");
    let worktree = repo.workdir().expect("workdir").canonicalize().expect("canonical worktree");
    let (_config, config) = canonical_tempdir();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o700)).expect("private");
    let closed_after_group = Arc::new(AtomicBool::new(false));
    let refusal = watch::channel(None).0;
    let lease = RecordingLease {
        refusal: refusal.clone(),
        directory: config.clone(),
        closed_after_group: Arc::clone(&closed_after_group),
    };
    let mut context = host_context(&worktree, Path::new("/unused"));
    context.launch.limits.max_runtime = Duration::from_secs(30);
    context.launch.limits.termination_grace = Duration::from_secs(5);
    let session = MicroVmSessionId::try_from(context.run_id.to_hex()).expect("session id");
    let relay = HostRelayListener::open(context.run_id, context.lease_fence, session)
        .expect("relay listener");
    let command = GuestCommandSpec {
        program: "/bin/claude",
        arguments: Vec::new(),
        environment: Vec::new(),
        stdin: vec![b'y'; KEY_RUN_BYTES],
        stdin_mode: GuestStdinMode::ClosedAfterPayload,
        input: context.input.clone(),
        resume_session: None,
    };
    context.host_relay = Some(PreparedLaneLaunch {
        launch: LaneLaunch::ApiKey { command, model_host: "api.anthropic.com".to_owned() },
        relay: Some(relay),
        host_key: Some(
            HostKeyRunCredential::new(Box::new(lease), config.clone()).expect("key credential"),
        ),
        server_environment: vec![("DOCS_TOKEN".into(), PASSED_VALUE.into())],
        account_disks: None,
        keyed_program: None,
    });
    let runner = HostRunner::new(
        Arc::new(|| Ok(TEST_OUTPUT_BYTES)),
        Arc::new(|_run_id| Ok(None)),
        Arc::new(|_run_id, _identity| Ok(())),
    );
    let handle = runner.start(context).await.expect("key run starts");
    let mut output = handle.take_output().await.expect("output stream");
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    while !stderr.ends_with(b":end\n") {
        let frame = tokio::time::timeout(Duration::from_secs(10), output.recv())
            .await
            .expect("output bound")
            .expect("ordered output")
            .expect("running program");
        match frame {
            RunnerOutputFrame::Stdout(bytes) => stdout.extend_from_slice(bytes.as_slice()),
            RunnerOutputFrame::Stderr(bytes) => stderr.extend_from_slice(bytes.as_slice()),
            _ => {}
        }
    }
    let written = "x".repeat(KEY_RUN_BYTES);
    let expected = format!("{written}task:{KEY_RUN_BYTES}:[redacted]:out:[redacted]:end\n");
    assert!(stdout == expected.as_bytes(), "{} bytes of output", stdout.len());
    assert_eq!(String::from_utf8_lossy(&stderr), "err:[redacted]:[redacted]:end\n");
    let reason = ModelKeyRefusal::SpendingLimit;
    refusal.send_replace(Some(Error::ModelKeyRefused { reason }));
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match output.recv().await {
                Ok(Some(RunnerOutputFrame::Stderr(_))) => {}
                ended => break ended,
            }
        }
    })
    .await
    .expect("the spending limit ends the run");
    assert!(
        matches!(&ended, Err(Error::ModelKeyRefused { reason: ended }) if *ended == reason),
        "{ended:?}"
    );
    let report = runner.stop(&handle).await.expect("stop proof");
    assert!(report.confirmed());
    assert_eq!(
        report.verdict(),
        RunnerStopVerdict::Exited(RunnerExitEvidence::MicroVm(GuestExit::ModelKeyRefused {
            reason
        }))
    );
    assert!(config.join("revoked-first").exists(), "a signal arrived before the revocation");
    assert!(closed_after_group.load(Ordering::SeqCst), "the address closed before the group");
}

#[tokio::test]
async fn a_restart_counts_a_run_as_stopped_only_when_its_whole_group_is_gone() {
    let mut leader = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 60 >/dev/null 2>&1 & exit 0"])
        .process_group(0)
        .spawn()
        .expect("leader");
    let leader_pid = leader.id();
    leader.wait().expect("leader reaped");
    let recover = |pid: u32, start_offset: u64| {
        let mut identity: serde_json::Value = serde_json::from_str(
            &agents::current_process_identity_json().expect("process identity"),
        )
        .expect("identity json");
        let start = identity["start_time"].as_u64().expect("start time");
        identity["pid"] = pid.into();
        identity["start_time"] = (start + start_offset).into();
        let identity_json = identity.to_string();
        let runner = HostRunner::new(
            Arc::new(|| Ok(TEST_OUTPUT_BYTES)),
            Arc::new(move |_run_id| {
                Ok(Some(PersistedHostProcessIdentity {
                    attempt: RunAttempt::new(0),
                    fence: 1,
                    identity_json: Some(identity_json.clone()),
                }))
            }),
            Arc::new(|_run_id, _identity| Ok(())),
        );
        async move {
            runner
                .recover_lost(
                    AgentRunId::generate().expect("run id"),
                    RunAttempt::new(0),
                    RepositoryLeaseFence::new(1).expect("fence"),
                )
                .await
                .map(|proof| proof.is_some())
        }
    };
    let group = rustix::process::Pid::from_raw(leader_pid.try_into().expect("pid")).expect("pid");
    assert!(recover(leader_pid, 0).await.is_err(), "an unproven group is only reported");
    rustix::process::test_kill_process_group(group).expect("the check signals nothing");
    rustix::process::kill_process_group(group, rustix::process::Signal::KILL).expect("group ends");
    let mut stopped = false;
    for _ in 0..100 {
        stopped = matches!(recover(leader_pid, 0).await, Ok(true));
        if stopped {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(stopped, "an empty group is a stopped run");
    assert!(
        matches!(recover(std::process::id(), 1).await, Ok(true)),
        "a reused number is not the run"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_restart_ends_the_processes_a_run_left_behind() {
    let run_id = AgentRunId::generate().expect("run id");
    let mut leader = std::process::Command::new("/bin/sh")
        .args(["-c", "/bin/sh -c 'echo; while :; do sleep 1; done' & exit 0"])
        .env("GITVANE_HOST_RUN", run_id.to_hex())
        .stdout(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("leader");
    let mut ready = [0_u8];
    let mut output = leader.stdout.take().expect("leader output");
    std::io::Read::read_exact(&mut output, &mut ready).expect("child ready");
    let mut identity: serde_json::Value =
        serde_json::from_str(&agents::current_process_identity_json().expect("process identity"))
            .expect("identity json");
    identity["pid"] = leader.id().into();
    leader.wait().expect("leader reaped");
    let identity_json = identity.to_string();
    let runner = HostRunner::new(
        Arc::new(|| Ok(TEST_OUTPUT_BYTES)),
        Arc::new(move |_run_id| {
            Ok(Some(PersistedHostProcessIdentity {
                attempt: RunAttempt::new(0),
                fence: 1,
                identity_json: Some(identity_json.clone()),
            }))
        }),
        Arc::new(|_run_id, _identity| Ok(())),
    );

    let proof = runner
        .recover_lost(run_id, RunAttempt::new(0), RepositoryLeaseFence::new(1).expect("fence"))
        .await
        .expect("recovery check");

    assert!(proof.is_some_and(agents::RunnerStopProof::ended_leftovers));
}

#[tokio::test]
async fn a_program_works_only_after_its_identity_is_stored() {
    let (_scratch, directory) = canonical_tempdir();
    let worked = directory.join("worked");
    let script = write_script(&directory, "run.sh", "#!/bin/sh\necho done > worked\n");
    let worked_before_storing = Arc::new(AtomicBool::new(true));
    let observed = Arc::clone(&worked_before_storing);
    let program_file = worked.clone();
    let runner = HostRunner::new(
        Arc::new(|| Ok(TEST_OUTPUT_BYTES)),
        Arc::new(|_run_id| Ok(None)),
        Arc::new(move |_run_id, identity: PersistedHostProcessIdentity| {
            assert!(identity.identity_json.is_some());
            std::thread::sleep(Duration::from_millis(500));
            observed.store(program_file.exists(), Ordering::SeqCst);
            Ok(())
        }),
    );
    let handle = runner.start(host_context(&directory, &script)).await.expect("host run");
    let mut output = handle.take_output().await.expect("output");
    while output.recv().await.expect("ordered output").is_some() {}
    assert!(worked.exists(), "the program worked after the release");
    assert!(!worked_before_storing.load(Ordering::SeqCst), "the program worked too early");
    assert!(runner.stop(&handle).await.expect("stop proof").confirmed());
    let never_stored = runner
        .recover_lost(
            AgentRunId::generate().expect("run id"),
            RunAttempt::new(1),
            RepositoryLeaseFence::new(1).expect("fence"),
        )
        .await
        .expect("recovery check");
    assert!(never_stored.is_some(), "a run without an identity never worked");
}

#[cfg(target_os = "linux")]
const STAT_FIELDS_BETWEEN_STATE_AND_START_TIME: usize = 18;

#[cfg(target_os = "linux")]
fn running_since(pid: &str) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.rsplit_once(')').expect("stat").1.split_whitespace();
    let state = fields.next().expect("process state");
    let started = fields.nth(STAT_FIELDS_BETWEEN_STATE_AND_START_TIME).expect("start time");
    (!matches!(state, "Z" | "X")).then(|| started.to_owned())
}

#[cfg(target_os = "linux")]
#[test]
fn host_run_outlives_its_starting_thread_and_ends_with_the_program() {
    const DIRECTORY: &str = "GITVANE_HOST_RUN_PARENT_TEST";
    if let Some(directory) = std::env::var_os(DIRECTORY).map(PathBuf::from) {
        let script = write_script(
            &directory,
            "run.sh",
            "#!/bin/sh\necho $$ > pid.part\nmv pid.part pid\nexec setpriv --pdeathsig clear sleep 60\n",
        );
        let mut context = host_context(&directory, &script);
        context.launch.limits.max_runtime = Duration::from_secs(60);
        let runtime =
            tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
        let runner = HostRunner::new(
            Arc::new(|| Ok(TEST_OUTPUT_BYTES)),
            Arc::new(|_run_id| Ok(None)),
            Arc::new(|_run_id, _identity| Ok(())),
        );
        let _handle = std::thread::scope(|scope| {
            scope.spawn(|| runtime.block_on(runner.start(context))).join().expect("start thread")
        })
        .expect("host run starts");
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let (_scratch, directory) = canonical_tempdir();
    let mut program = git_fixtures::test_process(&git_fixtures::this_test())
        .env(DIRECTORY, &directory)
        .spawn()
        .expect("program that owns the run");
    let wait = |done: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        done()
    };
    let pid_file = directory.join("pid");
    let started = wait(&|| pid_file.exists());
    std::thread::sleep(Duration::from_millis(500));
    let pid = std::fs::read_to_string(&pid_file);
    let run = pid.as_ref().ok().and_then(|pid| running_since(pid.trim()));
    program.kill().expect("program killed");
    program.wait().expect("program reaped");
    assert!(started && run.is_some(), "the run ended with the thread that started it");
    let pid = pid.expect("run pid");
    assert!(
        wait(&|| running_since(pid.trim()) != run),
        "the run survived the program: {:?}",
        std::fs::read_to_string(format!("/proc/{}/status", pid.trim()))
    );
}
