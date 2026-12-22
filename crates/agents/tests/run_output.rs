use agents::{
    AgentRunner, DirectProcessRunner, LeaseResult, LeaseService, RepositoryLeaseFence, RunContext,
    RunLaunch, RunStartFence, RunnerOutputFrame, SystemLeaseClock, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile, WorkerTiming, WorktreeAuthority,
};
use git_engine::AgentWorktreeIdentity;
use shared_errors::Result;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt, RunGroupId,
    RunKind, RunState, WorktreeDisposition, WorktreeId,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::{AgentRunRecord, SqlStore, open_app_sql_store, open_peer_sql_store};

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

const SHELL_COMMAND: &str = "-c";
const IDENTITY_DIRECT_SCRIPT: &str = "/bin/cat >/dev/null; /bin/sleep 2";

const RUN_FENCE: u64 = 1;
const RUN_ATTEMPT: u64 = 1;
const RUN_CAPACITY: usize = 1;

const OUTPUT_CAPACITY: usize = 4;

const DURATION: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(1);
const EXECUTABLE: &str = "/bin/sh";
const OWNER: &str = "agent";
const TASK: &str = "task";
const PROCESS_GROUP: &str = "direct-process-output";
const FIRST_TIME: i64 = 1;
const NEXT_TIME: i64 = 2;
const RECOVERY_WAIT: Duration = Duration::from_secs(10);

async fn replace_process_identity(
    store: &SqlStore,
    run_id: AgentRunId,
    attempt: RunAttempt,
    fence: u64,
    identity_json: String,
) {
    store
        .clear_agent_run_process_identity(run_id, attempt, fence)
        .await
        .expect("clear process identity");
    store
        .record_agent_run_process_identity(run_id, attempt, fence, identity_json)
        .await
        .expect("record replacement identity");
}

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
        LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock)).expect("lease service"),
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

#[tokio::test]
async fn direct_process_identity_proves_a_dead_attempt_after_runner_restart() {
    tokio::time::timeout(RECOVERY_WAIT, async {
        let directory = tempfile::tempdir().expect("worktree");
        let path = directory.path().canonicalize().expect("canonical worktree");
        let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
        let service = Arc::new(
            LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock)).expect("lease service"),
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
                LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock)).expect("probe leases"),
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
        let observed_identity = loop {
            let proof = store
                .get_agent_run_process_identity(run_id, attempt, fence.get())
                .await
                .expect("persisted proof")
                .expect("identity row");
            if proof.observed_exit {
                break proof.identity_json.expect("recorded identity");
            }
            tokio::task::yield_now().await;
        };
        replace_process_identity(&store, run_id, attempt, fence.get(), observed_identity).await;
        drop(output);
        drop(handle);
        drop(runner);
        drop(store);
        let reopened = Arc::new(open_peer_sql_store(directory.path()).expect("reopened store"));
        let fresh_leases = Arc::new(
            LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock)).expect("fresh leases"),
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
