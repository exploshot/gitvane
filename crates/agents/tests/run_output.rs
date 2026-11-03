#[path = "../src/session_event_sequence.rs"]
mod session_event_sequence;

use agents::microvm::protocol::{
    FrameLimits, GuestChannel, GuestFrame, HOST_NONCE_BYTES, StdioChannel,
};
use agents::microvm::task_protocol::{GuestTaskProtocol, MAX_OUTPUT_BYTES};
use agents::{
    AgentRunFuture, AgentRunner, DirectProcessRunner, LeaseResult, LeaseService,
    MAX_WORKER_OUTPUT_UPDATES, MIN_WORKER_OUTPUT_UPDATES, MicroVmBackendHandle,
    RepositoryLeaseFence, RunContext, RunHandle, RunLaunch, RunStartFence, RunnerControlFrame,
    RunnerExitEvidence, RunnerLiveness, RunnerOutputFrame, RunnerStopReport, SystemLeaseClock,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
    WorktreeAuthority, process_identity_json_for_test,
};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use git_engine::AgentWorktreeIdentity;
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, WorkerError,
    WorkerProcessWaitError,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt, RunGroupId,
    RunKind, RunState, WorktreeDisposition, WorktreeId,
};
use shared_types::microvm::{
    EgressDenyReason, EgressHost, EventBytes, GuestExit, MAX_SESSION_EVENT_BYTES, SessionEvent,
    TeardownReport,
};
use shared_types::remote_workers::{MAX_WORKER_OUTPUT_CHUNK_BYTES, WorkerOutcome};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{AgentRunRecord, SqlStore, open_app_sql_store, open_peer_sql_store, sql_database_path};
use tokio::sync::{mpsc, watch};

struct AllowRunStartFence;

impl RunStartFence for AllowRunStartFence {
    fn publish(
        &self,
        operation: &mut dyn FnMut() -> shared_errors::Result<()>,
    ) -> shared_errors::Result<()> {
        operation()
    }
}

const FIRST_INPUT: &str = "review one";
const SECOND_INPUT: &str = "review two";
const STDOUT: &[u8] = b"output survives";
const STDERR: &[u8] = b"diagnostic";
const INVALID_DIRECT_OUTPUT: &[u8] = &[0xff, 0xfe];
const INVALID_DIRECT_SCRIPT: &str = "printf '\\377\\376'; cat >/dev/null";
const SHELL_COMMAND: &str = "-c";
const IDENTITY_DIRECT_SCRIPT: &str = "/bin/cat >/dev/null; /bin/sleep 2";
const FIRST_SEQUENCE: u64 = 1;
const SECOND_SEQUENCE: u64 = 2;
const THIRD_SEQUENCE: u64 = 3;
const RUN_FENCE: u64 = 1;
const RUN_ATTEMPT: u64 = 1;
const RUN_CAPACITY: usize = 1;
const EVENT_CAPACITY: usize = 4;
const OUTPUT_CAPACITY: usize = 4;
const EXIT_CODE: i32 = 0;
const OVERSIZE_INCREMENT: usize = 1;
const MALFORMED_RUN_BYTE: u8 = 4;
const FRAME_LIMIT_RUN_BYTE: u8 = 9;
const DURATION: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(1);
const EXECUTABLE: &str = "/bin/sh";
const OWNER: &str = "agent";
const TASK: &str = "task";
const PROCESS_GROUP: &str = "direct-process-output";
const FIRST_TIME: i64 = 1;
const NEXT_TIME: i64 = 2;
const CLEAR_OBSERVED_EXIT: &str = "UPDATE agent_run_process_identity SET observed_exit = 0 WHERE run_id = ? AND attempt = ? AND fence = ?";
const RECOVERY_WAIT: Duration = Duration::from_secs(10);
const REUSED_PID_SCRIPT: &str = "/bin/cat >/dev/null; /bin/sleep 30";
const UNRELATED_SLEEP_SECONDS: &str = "30";
const STALE_PROCESS_START_TIME: u64 = 1;
const LEADER_EXIT_CODE: u8 = 0;
const REPLACE_PROCESS_IDENTITY: &str = "UPDATE agent_run_process_identity SET identity_json = ? WHERE run_id = ? AND attempt = ? AND fence = ?";

async fn prepare_direct_run(store: &SqlStore, context: &RunContext) {
    let run_id = context.run_id;
    let queued = AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(PROCESS_GROUP.to_owned()).expect("group"),
            repository_id: context.worktree.repository_id.clone(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::DirectProcess,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: FIRST_TIME,
            updated_at_ms: FIRST_TIME,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: TASK.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    };
    store.insert_agent_run(queued.clone()).await.expect("queued process run");
    let (prepared, step) = agents::apply_run_transition(
        &queued,
        &agents::RunTransition::Prepare {
            lease_id: context.worktree.admin_identity.clone(),
            fence: context.lease_fence,
            owner_instance_id: context.owner.clone(),
        },
        NEXT_TIME,
    )
    .expect("prepare process run");
    store
        .transition_agent_run(run_id, queued.run.revision, prepared, step)
        .await
        .expect("persist prepared run");
}

struct Authority(PathBuf);

impl WorktreeAuthority for Authority {
    fn canonical_path(&self) -> &Path {
        &self.0
    }

    fn common_repository_path(&self) -> &Path {
        &self.0
    }

    fn validate(&self) -> LeaseResult<()> {
        Ok(())
    }

    fn validate_directory(&self, directory: &std::fs::File) -> LeaseResult<()> {
        if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(agents::LeaseError::AuthorityRefused)
        }
    }
}

fn input(text: &str) -> AgentRunInput {
    AgentRunInput::new(BoundedText::new(text.to_owned()).expect("bounded input"), Vec::new())
        .expect("run input")
}

fn set_host_profile(context: &mut RunContext, profile: WorkerProcessProfile) {
    let RunLaunch::HostProcess(launch) = &mut context.launch else {
        panic!("direct runs carry a host launch");
    };
    launch.profile = Arc::new(profile);
}

fn context(path: &Path, text: &str, id: u8) -> RunContext {
    let path = path.canonicalize().expect("canonical worktree");
    let service = Arc::new(
        LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .expect("lease service"),
    );
    let worktree_handle =
        service.register_worktree(Arc::new(Authority(path.clone()))).expect("worktree handle");
    RunContext {
        account_lease: None,
        egress_account_id: None,
        run_id: AgentRunId::from_bytes([id; 16]),
        attempt: RunAttempt::new(RUN_ATTEMPT),
        worktree: AgentWorktreeIdentity {
            repository_id: path.to_str().expect("repository path").to_owned(),
            worktree_id: WorktreeId::from_bytes([id; 16]),
            canonical_path: path.clone(),
            admin_identity: TASK.to_owned(),
        },
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(RUN_FENCE).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: path.to_str().expect("repository path").to_owned(),
        worktree_handle,
        owner: OWNER.to_owned(),
        task: TASK.to_owned(),
        input: input(text),
        timing: WorkerTiming { ttl: DURATION, heartbeat_interval: HEARTBEAT },
        launch: RunLaunch::HostProcess(WorkerProcessLaunch {
            profile: Arc::new(
                WorkerProcessProfile::new(PathBuf::from(EXECUTABLE), Vec::new(), Vec::new())
                    .expect("profile"),
            ),
            input: None,
            limits: WorkerProcessLimits {
                max_runtime: DURATION,
                termination_grace: HEARTBEAT,
                drain_deadline: HEARTBEAT,
                output_updates: OUTPUT_CAPACITY,
            },
        }),
        lane_launch: None,
        guest_mcp: None,
        environment: None,
        restored_environment_key: None,
    }
}

struct FakeBackend {
    run_id: AgentRunId,
    status: watch::Sender<RunnerLiveness>,
    events: Mutex<Option<mpsc::Receiver<SessionEvent>>>,
}

impl MicroVmBackendHandle for FakeBackend {
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        Box::pin(async { Ok(true) })
    }

    fn session_id(&self) -> MicroVmSessionId {
        MicroVmSessionId::try_from(self.run_id.to_hex()).expect("session id")
    }

    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.subscribe()
    }

    fn take_events(&self) -> Result<mpsc::Receiver<SessionEvent>> {
        self.events.lock().expect("events lock").take().ok_or(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    }

    fn cancel(&self) {
        self.status.send_replace(RunnerLiveness::Fenced);
    }

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        self.status.send_replace(RunnerLiveness::Fenced);
        let session_id = self.session_id();
        Box::pin(async move {
            Ok(TeardownReport {
                session_id,
                scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: true,
                residue: Vec::new(),
            })
        })
    }
}

fn fake_handle(id: u8) -> (RunHandle, mpsc::Sender<SessionEvent>) {
    let (handle, sender, _status) = fake_handle_with_status(id);
    (handle, sender)
}

fn fake_handle_with_status(
    id: u8,
) -> (RunHandle, mpsc::Sender<SessionEvent>, watch::Sender<RunnerLiveness>) {
    let run_id = AgentRunId::from_bytes([id; 16]);
    let (status, _) = watch::channel(RunnerLiveness::Alive);
    let (sender, receiver) = mpsc::channel(EVENT_CAPACITY);
    let backend =
        FakeBackend { run_id, status: status.clone(), events: Mutex::new(Some(receiver)) };
    let handle = RunHandle::micro_vm(run_id, RunAttempt::new(RUN_ATTEMPT), Box::new(backend))
        .expect("run handle");
    (handle, sender, status)
}

struct RecordingRunner(Arc<Mutex<Vec<AgentRunInput>>>);

impl AgentRunner for RecordingRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let received = Arc::clone(&self.0);
        Box::pin(async move {
            received.lock().expect("recording lock").push(context.input);
            let (handle, _sender) = fake_handle(context.run_id.bytes()[0]);
            Ok(handle)
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        handle.stop_micro_vm()
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

#[tokio::test]
async fn fake_runner_receives_two_distinct_bounded_inputs() {
    let first = tempfile::tempdir().expect("first worktree");
    let second = tempfile::tempdir().expect("second worktree");
    let received = Arc::new(Mutex::new(Vec::new()));
    let runner = RecordingRunner(Arc::clone(&received));
    let _first = runner.start(context(first.path(), FIRST_INPUT, 1)).await.expect("first run");
    let _second = runner.start(context(second.path(), SECOND_INPUT, 2)).await.expect("second run");
    let inputs = received.lock().expect("recording lock");
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].instructions().as_str(), FIRST_INPUT);
    assert_eq!(inputs[1].instructions().as_str(), SECOND_INPUT);
}

#[tokio::test]
async fn output_survives_until_taken_and_read() {
    let (handle, sender) = fake_handle(3);
    sender
        .send(SessionEvent::Stdout {
            sequence: FIRST_SEQUENCE,
            bytes: EventBytes::try_from(STDOUT.to_vec()).expect("stdout"),
        })
        .await
        .expect("send output");
    let mut stream = handle.take_output().await.expect("take output");
    assert!(handle.take_output().await.is_err());
    assert_eq!(
        stream.recv().await.expect("read output"),
        Some(RunnerOutputFrame::Stdout(EventBytes::try_from(STDOUT.to_vec()).expect("stdout")))
    );
}

#[tokio::test]
async fn malformed_and_oversized_frames_fail() {
    let event =
        |sequence| SessionEvent::Exited { sequence, outcome: GuestExit::Code { code: EXIT_CODE } };
    assert!(!session_event_sequence::is_valid_next_session_event(
        None,
        &event(session_event_sequence::UNASSIGNED_SESSION_EVENT_SEQUENCE)
    ));
    assert!(session_event_sequence::is_valid_next_session_event(None, &event(FIRST_SEQUENCE)));
    assert!(!session_event_sequence::is_valid_next_session_event(
        Some(FIRST_SEQUENCE),
        &event(FIRST_SEQUENCE)
    ));
    assert!(!session_event_sequence::is_valid_next_session_event(
        Some(SECOND_SEQUENCE),
        &event(FIRST_SEQUENCE)
    ));
    assert!(session_event_sequence::is_valid_next_session_event(
        Some(FIRST_SEQUENCE),
        &event(SECOND_SEQUENCE)
    ));
    let (handle, sender) = fake_handle(MALFORMED_RUN_BYTE);
    sender
        .send(SessionEvent::Stderr {
            sequence: FIRST_SEQUENCE,
            bytes: EventBytes::try_from(STDERR.to_vec()).expect("stderr"),
        })
        .await
        .expect("send stderr");
    sender
        .send(SessionEvent::Stdout {
            sequence: FIRST_SEQUENCE,
            bytes: EventBytes::try_from(STDOUT.to_vec()).expect("stdout"),
        })
        .await
        .expect("send malformed sequence");
    let mut stream = handle.take_output().await.expect("take output");
    assert!(matches!(stream.recv().await, Ok(Some(RunnerOutputFrame::Stderr(_)))));
    assert!(matches!(
        stream.recv().await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol
        })
    ));
    assert!(EventBytes::try_from(vec![0; MAX_SESSION_EVENT_BYTES + OVERSIZE_INCREMENT]).is_err());
    assert!(
        GuestFrame::new(
            GuestChannel::Stdio(StdioChannel::Stdout),
            MicroVmSessionId::try_from(AgentRunId::from_bytes([MALFORMED_RUN_BYTE; 16]).to_hex())
                .expect("session id"),
            [0; HOST_NONCE_BYTES],
            FIRST_SEQUENCE,
            vec![0; MAX_SESSION_EVENT_BYTES + OVERSIZE_INCREMENT],
            FrameLimits::default(),
        )
        .is_err()
    );
}

#[tokio::test]
async fn cancellation_closes_stream_with_terminal_evidence() {
    let (handle, _sender) = fake_handle(5);
    let mut stream = handle.take_output().await.expect("take output");
    drop(handle);
    assert_eq!(
        stream.recv().await.expect("terminal"),
        Some(RunnerOutputFrame::Terminal(RunnerLiveness::Fenced))
    );
    assert_eq!(stream.recv().await.expect("closed"), None);
}

#[tokio::test]
async fn direct_run_preserves_invalid_utf8_output_bytes() {
    let directory = tempfile::tempdir().expect("worktree");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let path = directory.path().canonicalize().expect("canonical worktree");
    let service = Arc::new(
        LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .expect("lease service"),
    );
    let mut context = context(&path, FIRST_INPUT, 8);
    context.worktree_handle =
        service.register_worktree(Arc::new(Authority(path))).expect("worktree handle");
    context.required_isolation = IsolationClass::DirectProcess;
    set_host_profile(
        &mut context,
        WorkerProcessProfile::new(
            PathBuf::from(EXECUTABLE),
            vec![SHELL_COMMAND.into(), INVALID_DIRECT_SCRIPT.into()],
            Vec::new(),
        )
        .expect("profile"),
    );
    prepare_direct_run(&store, &context).await;
    let runner = DirectProcessRunner::new(service, store);
    let handle = runner.start(context).await.expect("direct run");
    let mut stream = handle.take_output().await.expect("take output");
    let mut bytes = Vec::new();
    loop {
        match stream.recv().await.expect("output") {
            Some(RunnerOutputFrame::Stdout(chunk)) => bytes.extend_from_slice(chunk.as_slice()),
            Some(RunnerOutputFrame::Terminal(_)) => break,
            other => panic!("unexpected frame: {other:?}"),
        }
    }
    assert_eq!(bytes.as_slice(), INVALID_DIRECT_OUTPUT);
    assert_eq!(stream.recv().await.expect("closed"), None);
}

#[tokio::test]
async fn direct_process_identity_proves_a_dead_attempt_after_runner_restart() {
    tokio::time::timeout(RECOVERY_WAIT, async {
        let directory = tempfile::tempdir().expect("worktree");
        let path = directory.path().canonicalize().expect("canonical worktree");
        let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
        let service = Arc::new(
            LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("lease service"),
        );
        let mut context = context(&path, FIRST_INPUT, 8);
        context.worktree_handle =
            service.register_worktree(Arc::new(Authority(path))).expect("worktree handle");
        context.required_isolation = IsolationClass::DirectProcess;
        set_host_profile(
            &mut context,
            WorkerProcessProfile::new(
                PathBuf::from(EXECUTABLE),
                vec![SHELL_COMMAND.into(), IDENTITY_DIRECT_SCRIPT.into()],
                Vec::new(),
            )
            .expect("profile"),
        );
        prepare_direct_run(&store, &context).await;
        let run_id = context.run_id;
        let attempt = context.attempt;
        let fence = context.lease_fence;
        let runner = DirectProcessRunner::new(service, Arc::clone(&store));
        let handle = runner.start(context).await.expect("direct run");
        let live_probe = DirectProcessRunner::new(
            Arc::new(
                LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                    .expect("probe leases"),
            ),
            Arc::clone(&store),
        );
        assert!(
            live_probe
                .recover_lost(run_id, attempt, fence)
                .await
                .expect("live process probe")
                .is_none()
        );
        drop(live_probe);
        let mut output = handle.take_output().await.expect("output");
        loop {
            if matches!(
                output.recv().await.expect("output frame"),
                Some(RunnerOutputFrame::Terminal(_))
            ) {
                break;
            }
        }
        loop {
            let proof = store
                .get_agent_run_process_identity(run_id, attempt, fence.get())
                .await
                .expect("persisted proof")
                .expect("identity row");
            if proof.observed_exit {
                assert!(proof.identity_json.is_some());
                break;
            }
            tokio::task::yield_now().await;
        }
        let mut connection = store::open_migrated(&sql_database_path(directory.path()))
            .expect("test database connection");
        let changed = diesel::sql_query(CLEAR_OBSERVED_EXIT)
            .bind::<Text, _>(run_id.to_hex())
            .bind::<BigInt, _>(RUN_ATTEMPT as i64)
            .bind::<BigInt, _>(RUN_FENCE as i64)
            .execute(&mut connection)
            .expect("simulate exit observation lost in crash");
        assert_eq!(changed, 1);
        drop(connection);
        drop(output);
        drop(handle);
        drop(runner);
        drop(store);
        let reopened = Arc::new(open_peer_sql_store(directory.path()).expect("reopened store"));
        let fresh_leases = Arc::new(
            LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("fresh leases"),
        );
        let fresh = DirectProcessRunner::new(fresh_leases, reopened);
        let recovered = fresh
            .recover_lost(run_id, attempt, fence)
            .await
            .expect("recovery proof")
            .expect("dead process identity proves exit");
        assert!(recovered.matches_attempt(run_id, attempt, fence));
        assert!(
            fresh
                .recover_lost(run_id, RunAttempt::new(attempt.value() + 1), fence)
                .await
                .expect("different attempt lookup")
                .is_none()
        );
    })
    .await
    .expect("recovery deadline");
}

#[tokio::test]
async fn direct_runner_reused_pid_with_different_start_time_proves_old_attempt_stopped() {
    tokio::time::timeout(RECOVERY_WAIT, async {
        let directory = tempfile::tempdir().expect("worktree");
        let path = directory.path().canonicalize().expect("canonical worktree");
        let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
        let service = Arc::new(
            LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("lease service"),
        );
        let mut context = context(&path, FIRST_INPUT, 8);
        context.worktree_handle =
            service.register_worktree(Arc::new(Authority(path))).expect("worktree handle");
        context.required_isolation = IsolationClass::DirectProcess;
        set_host_profile(
            &mut context,
            WorkerProcessProfile::new(
                PathBuf::from(EXECUTABLE),
                vec![SHELL_COMMAND.into(), REUSED_PID_SCRIPT.into()],
                Vec::new(),
            )
            .expect("profile"),
        );
        prepare_direct_run(&store, &context).await;
        let run_id = context.run_id;
        let attempt = context.attempt;
        let fence = context.lease_fence;
        let runner = DirectProcessRunner::new(service, Arc::clone(&store));
        let handle = runner.start(context).await.expect("direct run");
        let recorded = store
            .get_agent_run_process_identity(run_id, attempt, fence.get())
            .await
            .expect("persisted identity")
            .expect("identity row");
        assert!(!recorded.observed_exit);
        assert!(recorded.identity_json.is_some());
        let mut unrelated = Command::new("/bin/sleep")
            .arg(UNRELATED_SLEEP_SECONDS)
            .spawn()
            .expect("unrelated live process");
        let mut identity: serde_json::Value = serde_json::from_str(
            &process_identity_json_for_test(unrelated.id()).expect("live identity"),
        )
        .expect("live process identity");
        let mut connection = store::open_migrated(&sql_database_path(directory.path()))
            .expect("test database connection");
        let changed = diesel::sql_query(REPLACE_PROCESS_IDENTITY)
            .bind::<Text, _>(identity.to_string())
            .bind::<Text, _>(run_id.to_hex())
            .bind::<BigInt, _>(RUN_ATTEMPT as i64)
            .bind::<BigInt, _>(RUN_FENCE as i64)
            .execute(&mut connection)
            .expect("simulate live PID with matching start time");
        assert_eq!(changed, 1);
        let fresh = DirectProcessRunner::new(
            Arc::new(
                LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                    .expect("probe leases"),
            ),
            Arc::clone(&store),
        );
        assert!(
            fresh
                .recover_lost(run_id, attempt, fence)
                .await
                .expect("matching start time probe")
                .is_none()
        );
        identity["start_time"] = serde_json::Value::from(STALE_PROCESS_START_TIME);
        let changed = diesel::sql_query(REPLACE_PROCESS_IDENTITY)
            .bind::<Text, _>(identity.to_string())
            .bind::<Text, _>(run_id.to_hex())
            .bind::<BigInt, _>(RUN_ATTEMPT as i64)
            .bind::<BigInt, _>(RUN_FENCE as i64)
            .execute(&mut connection)
            .expect("simulate reused PID with different start time");
        assert_eq!(changed, 1);
        drop(connection);
        let proof = fresh
            .recover_lost(run_id, attempt, fence)
            .await
            .expect("reused PID probe")
            .expect("old attempt stopped despite live reused PID");
        assert!(proof.matches_attempt(run_id, attempt, fence));
        assert!(unrelated.try_wait().expect("unrelated status").is_none());
        unrelated.kill().expect("stop unrelated process");
        unrelated.wait().expect("reap unrelated process");
        runner.stop(&handle).await.expect("stop direct run");
    })
    .await
    .expect("recovery deadline");
}

#[tokio::test]
async fn wait_error_with_leader_outcome_retains_live_process_identity() {
    tokio::time::timeout(RECOVERY_WAIT, async {
        let directory = tempfile::tempdir().expect("worktree");
        let path = directory.path().canonicalize().expect("canonical worktree");
        let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
        let service = Arc::new(
            LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("lease service"),
        );
        let mut context = context(&path, FIRST_INPUT, 8);
        context.worktree_handle =
            service.register_worktree(Arc::new(Authority(path))).expect("worktree handle");
        context.required_isolation = IsolationClass::DirectProcess;
        set_host_profile(
            &mut context,
            WorkerProcessProfile::new(
                PathBuf::from(EXECUTABLE),
                vec![SHELL_COMMAND.into(), REUSED_PID_SCRIPT.into()],
                Vec::new(),
            )
            .expect("profile"),
        );
        prepare_direct_run(&store, &context).await;
        let run_id = context.run_id;
        let attempt = context.attempt;
        let fence = context.lease_fence;
        let runner = DirectProcessRunner::new(service, Arc::clone(&store));
        let handle = runner.start(context).await.expect("direct run");
        let result = runner
            .observe_wait_for_test(
                run_id,
                attempt,
                fence,
                Err(WorkerProcessWaitError {
                    outcome: Some(WorkerOutcome::Exited { code: LEADER_EXIT_CODE }),
                    error: WorkerError::Cancelled,
                }),
            )
            .await;
        assert_eq!(result, RunnerLiveness::Unknown);
        let recorded = store
            .get_agent_run_process_identity(run_id, attempt, fence.get())
            .await
            .expect("process identity lookup")
            .expect("persisted identity");
        assert!(!recorded.observed_exit);
        assert!(recorded.identity_json.is_some());
        assert!(
            runner.recover_lost(run_id, attempt, fence).await.expect("live group probe").is_none()
        );
        let stopped = runner.stop(&handle).await.expect("stop direct run");
        assert!(stopped.confirmed());
    })
    .await
    .expect("recovery deadline");
}

#[tokio::test]
async fn startup_failure_records_successful_wait_before_returning() {
    tokio::time::timeout(RECOVERY_WAIT, async {
        let directory = tempfile::tempdir().expect("worktree");
        let path = directory.path().canonicalize().expect("canonical worktree");
        let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
        let service = Arc::new(
            LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("lease service"),
        );
        let mut context = context(&path, FIRST_INPUT, 8);
        context.worktree_handle =
            service.register_worktree(Arc::new(Authority(path))).expect("worktree handle");
        context.required_isolation = IsolationClass::DirectProcess;
        set_host_profile(
            &mut context,
            WorkerProcessProfile::new(
                PathBuf::from(EXECUTABLE),
                vec![SHELL_COMMAND.into(), INVALID_DIRECT_SCRIPT.into()],
                Vec::new(),
            )
            .expect("profile"),
        );
        prepare_direct_run(&store, &context).await;
        let run_id = context.run_id;
        let attempt = context.attempt;
        let fence = context.lease_fence;
        let runner =
            DirectProcessRunner::new(service, Arc::clone(&store)).fail_start_after_exit_for_test();
        assert!(matches!(runner.start(context).await, Err(Error::AgentRun { .. })));
        let proof = store
            .get_agent_run_process_identity(run_id, attempt, fence.get())
            .await
            .expect("persisted proof")
            .expect("identity row");
        assert!(proof.observed_exit);
        drop(runner);
        drop(store);
        let reopened = Arc::new(open_peer_sql_store(directory.path()).expect("reopened store"));
        let fresh_leases = Arc::new(
            LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("fresh leases"),
        );
        let fresh = DirectProcessRunner::new(fresh_leases, reopened);
        assert!(fresh.recover_lost(run_id, attempt, fence).await.expect("recovery").is_some());
    })
    .await
    .expect("startup failure deadline");
}

#[tokio::test]
async fn control_frames_and_terminal_exit_remain_observable() {
    let (handle, sender) = fake_handle(6);
    sender
        .send(SessionEvent::OutputTruncated { sequence: FIRST_SEQUENCE, dropped_bytes: 1 })
        .await
        .expect("send control");
    sender
        .send(SessionEvent::Stdout {
            sequence: SECOND_SEQUENCE,
            bytes: EventBytes::try_from(STDOUT.to_vec()).expect("stdout"),
        })
        .await
        .expect("send stdout");
    sender
        .send(SessionEvent::Exited {
            sequence: THIRD_SEQUENCE,
            outcome: GuestExit::Code { code: EXIT_CODE },
        })
        .await
        .expect("send exit");
    let mut stream = handle.take_output().await.expect("take output");
    assert_eq!(
        stream.recv().await.expect("control"),
        Some(RunnerOutputFrame::Control(RunnerControlFrame::OutputTruncated { dropped_bytes: 1 }))
    );
    assert!(matches!(stream.recv().await, Ok(Some(RunnerOutputFrame::Stdout(_)))));
    assert_eq!(
        stream.recv().await.expect("exit"),
        Some(RunnerOutputFrame::Terminal(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
            GuestExit::Code { code: EXIT_CODE }
        ))))
    );
    assert_eq!(stream.recv().await.expect("closed"), None);
}

#[tokio::test]
async fn empty_frame_limit_evidence_reaches_run_output() {
    let (handle, sender) = fake_handle(FRAME_LIMIT_RUN_BYTE);
    sender
        .send(SessionEvent::OutputFrameLimitExceeded { sequence: FIRST_SEQUENCE })
        .await
        .expect("send frame limit");
    sender
        .send(SessionEvent::Exited { sequence: SECOND_SEQUENCE, outcome: GuestExit::Lost })
        .await
        .expect("send exit");
    let mut stream = handle.take_output().await.expect("take output");
    assert_eq!(
        stream.recv().await.expect("frame limit"),
        Some(RunnerOutputFrame::Control(RunnerControlFrame::OutputFrameLimitExceeded))
    );
    assert!(matches!(
        stream.recv().await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol
        })
    ));
}

#[tokio::test]
async fn socket_stall_exit_reaches_run_output_as_typed_refusal() {
    let (handle, sender) = fake_handle(FRAME_LIMIT_RUN_BYTE);
    sender
        .send(SessionEvent::Exited {
            sequence: FIRST_SEQUENCE,
            outcome: GuestExit::Refused { reason: MicroVmRefusal::EgressSocketStalled },
        })
        .await
        .expect("send refusal");
    let mut stream = handle.take_output().await.expect("take output");
    assert!(matches!(
        stream.recv().await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressSocketStalled,
        })
    ));
}

#[tokio::test]
async fn socket_stall_status_reaches_run_output_as_typed_refusal() {
    let (handle, _sender, status) = fake_handle_with_status(FRAME_LIMIT_RUN_BYTE);
    status.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Refused {
        reason: MicroVmRefusal::EgressSocketStalled,
    })));
    let mut stream = handle.take_output().await.expect("take output");
    assert!(matches!(
        stream.recv().await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressSocketStalled,
        })
    ));
}

#[tokio::test]
async fn subscription_refresh_exit_reaches_run_output_as_typed_failure() {
    let (handle, _sender, status) = fake_handle_with_status(FRAME_LIMIT_RUN_BYTE);
    status.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
        GuestExit::SubscriptionRefreshFailed,
    )));
    let mut stream = handle.take_output().await.expect("take output");
    assert!(matches!(
        stream.recv().await,
        Err(Error::AgentRun { reason: shared_errors::AgentRunError::SubscriptionRefreshFailed })
    ));
    let (handle, sender) = fake_handle(FRAME_LIMIT_RUN_BYTE);
    sender
        .send(SessionEvent::Exited {
            sequence: FIRST_SEQUENCE,
            outcome: GuestExit::SubscriptionRefreshFailed,
        })
        .await
        .expect("send exit");
    let mut stream = handle.take_output().await.expect("take output");
    assert!(matches!(
        stream.recv().await,
        Err(Error::AgentRun { reason: shared_errors::AgentRunError::SubscriptionRefreshFailed })
    ));
}

#[tokio::test]
async fn terminal_status_survives_a_full_output_queue() {
    let (handle, sender, status) = fake_handle_with_status(7);
    for sequence in FIRST_SEQUENCE..FIRST_SEQUENCE + EVENT_CAPACITY as u64 {
        sender
            .send(SessionEvent::Stdout {
                sequence,
                bytes: EventBytes::try_from(STDOUT.to_vec()).expect("stdout"),
            })
            .await
            .expect("send output");
    }
    status.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
        code: EXIT_CODE,
    })));
    let mut stream = handle.take_output().await.expect("take output");
    let mut received = 0;
    while received < EVENT_CAPACITY {
        assert!(matches!(stream.recv().await, Ok(Some(RunnerOutputFrame::Stdout(_)))));
        received += 1;
    }
    assert_eq!(received, EVENT_CAPACITY);
    assert_eq!(
        stream.recv().await.expect("terminal"),
        Some(RunnerOutputFrame::Terminal(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
            GuestExit::Code { code: EXIT_CODE }
        ))))
    );
    assert_eq!(stream.recv().await.expect("closed"), None);
}

#[tokio::test]
async fn denial_queued_after_empty_poll_precedes_terminal_status() {
    let (handle, sender, status) = fake_handle_with_status(FRAME_LIMIT_RUN_BYTE);
    let host = EgressHost::try_from("api.example.test".to_owned()).expect("host");
    let mut stream = handle.take_output().await.expect("take output");
    stream.after_empty_poll_for_test(move || {
        sender
            .try_send(SessionEvent::EgressDenied {
                sequence: FIRST_SEQUENCE,
                host,
                reason: EgressDenyReason::HostNotAllowed,
            })
            .expect("denial in empty-poll gap");
        sender
            .try_send(SessionEvent::Exited {
                sequence: SECOND_SEQUENCE,
                outcome: GuestExit::Code { code: EXIT_CODE },
            })
            .expect("exit in empty-poll gap");
        status.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
            code: EXIT_CODE,
        })));
    });
    assert_eq!(
        stream.recv().await.expect("denial"),
        Some(RunnerOutputFrame::Control(RunnerControlFrame::EgressDenied {
            host: EgressHost::try_from("api.example.test".to_owned()).expect("host"),
            reason: EgressDenyReason::HostNotAllowed,
        }))
    );
    assert_eq!(
        stream.recv().await.expect("terminal"),
        Some(RunnerOutputFrame::Terminal(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
            GuestExit::Code { code: EXIT_CODE }
        ))))
    );
}

const COALESCED_RUN_BYTE: u8 = 21;
const TRUNCATED_RUN_BYTE: u8 = 22;
const GUEST_OUTPUT_STREAMS: usize = 2;
const GUEST_STDOUT_KIND: u8 = 1;
const GUEST_STDERR_KIND: u8 = 2;
const GUEST_TRUNCATED_KIND: u8 = 4;
const GUEST_EXIT_FRAME: [u8; 6] = [3, 0, 0, 0, 0, 0];
const SMALL_GUEST_FRAME_BYTES: usize = 1;
const GUEST_OVERFLOW_BYTES: u64 = 1;

#[derive(Default)]
struct ObservedOutput {
    frames: usize,
    bytes: usize,
    controls: Vec<RunnerControlFrame>,
}

fn guest_output_frame(kind: u8, length: usize) -> Vec<u8> {
    let mut frame = vec![kind];
    frame.resize(length + 1, b'x');
    frame
}

fn coalesced_guest_frames() -> Vec<Vec<u8>> {
    let chunks = MAX_OUTPUT_BYTES / MAX_WORKER_OUTPUT_CHUNK_BYTES;
    let frame_limit = MAX_WORKER_OUTPUT_UPDATES - (MIN_WORKER_OUTPUT_UPDATES - 1);
    let small = frame_limit - (chunks - 1) - GUEST_OUTPUT_STREAMS;
    let tail =
        MAX_WORKER_OUTPUT_CHUNK_BYTES - small * SMALL_GUEST_FRAME_BYTES - SMALL_GUEST_FRAME_BYTES;
    let mut frames = Vec::new();
    frames
        .extend((0..small).map(|_| guest_output_frame(GUEST_STDOUT_KIND, SMALL_GUEST_FRAME_BYTES)));
    frames.extend(
        (1..chunks).map(|_| guest_output_frame(GUEST_STDOUT_KIND, MAX_WORKER_OUTPUT_CHUNK_BYTES)),
    );
    frames.push(guest_output_frame(GUEST_STDOUT_KIND, tail));
    frames.push(guest_output_frame(GUEST_STDERR_KIND, SMALL_GUEST_FRAME_BYTES));
    frames
}

fn decoded_guest_events(frames: &[Vec<u8>]) -> Vec<SessionEvent> {
    let mut protocol =
        GuestTaskProtocol::with_output_updates(MAX_WORKER_OUTPUT_UPDATES).expect("output updates");
    frames.iter().map(|frame| protocol.decode_event(frame).expect("guest frame").0).collect()
}

async fn observe_guest_run(id: u8, events: Vec<SessionEvent>) -> ObservedOutput {
    let (handle, sender) = fake_handle(id);
    let feeder = tokio::spawn(async move {
        for event in events {
            sender.send(event).await.expect("send guest event");
        }
    });
    let mut stream = handle.take_output().await.expect("take output");
    let mut observed = ObservedOutput::default();
    loop {
        match stream.recv().await.expect("guest output") {
            Some(RunnerOutputFrame::Stdout(bytes) | RunnerOutputFrame::Stderr(bytes)) => {
                observed.frames += 1;
                observed.bytes += bytes.as_slice().len();
            }
            Some(RunnerOutputFrame::Control(control)) => observed.controls.push(control),
            Some(RunnerOutputFrame::Terminal(liveness)) => {
                assert_eq!(
                    liveness,
                    RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
                        code: EXIT_CODE
                    }))
                );
                break;
            }
            None => panic!("guest output closed before its terminal frame"),
        }
    }
    feeder.await.expect("guest feeder");
    observed
}

#[tokio::test]
async fn coalesced_guest_output_under_the_byte_cap_reaches_exit_without_truncation() {
    let mut frames = coalesced_guest_frames();
    let output_frames = frames.len();
    assert!(output_frames > MAX_WORKER_OUTPUT_UPDATES - MIN_WORKER_OUTPUT_UPDATES);
    frames.push(GUEST_EXIT_FRAME.to_vec());
    let observed = observe_guest_run(COALESCED_RUN_BYTE, decoded_guest_events(&frames)).await;
    assert_eq!(observed.frames, output_frames);
    assert_eq!(observed.bytes, MAX_OUTPUT_BYTES);
    assert!(observed.controls.is_empty());
}

#[tokio::test]
async fn guest_output_over_the_byte_cap_reports_truncation_before_exit() {
    let mut frames = coalesced_guest_frames();
    let output_frames = frames.len();
    let mut truncation = vec![GUEST_TRUNCATED_KIND];
    truncation.extend_from_slice(&GUEST_OVERFLOW_BYTES.to_be_bytes());
    frames.push(truncation);
    frames.push(GUEST_EXIT_FRAME.to_vec());
    let observed = observe_guest_run(TRUNCATED_RUN_BYTE, decoded_guest_events(&frames)).await;
    assert_eq!(observed.frames, output_frames);
    assert_eq!(observed.bytes, MAX_OUTPUT_BYTES);
    assert_eq!(
        observed.controls,
        vec![RunnerControlFrame::OutputTruncated { dropped_bytes: GUEST_OVERFLOW_BYTES }]
    );
}
