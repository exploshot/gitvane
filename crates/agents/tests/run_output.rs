#[path = "private/process_identity.rs"]
mod process_identity;

use agents::{
    AgentRunner, DirectProcessRunner, LeaseService, RepositoryLeaseFence, SystemLeaseClock,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use store::{AgentRunRecord, SqlStore, open_app_sql_store, open_peer_sql_store};

const RUN_FENCE: u64 = 1;
const RUN_ATTEMPT: u64 = 1;
const RUN_CAPACITY: usize = 1;
const OWNER: &str = "agent";
const TASK: &str = "task";
const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const PROCESS_GROUP: &str = "direct-process-output";
const FIRST_TIME: i64 = 1;
const NEXT_TIME: i64 = 2;
const RECOVERY_WAIT: Duration = Duration::from_secs(10);

async fn prepare_direct_run(
    store: &SqlStore,
    run_id: AgentRunId,
    repository: &Path,
    fence: RepositoryLeaseFence,
) {
    let queued = AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(PROCESS_GROUP.to_owned()).expect("group"),
            repository_id: repository.to_str().expect("repository path").to_owned(),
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
            lease_id: LEASE_ID.to_owned(),
            fence: fence,
            owner_instance_id: OWNER.to_owned(),
        },
        NEXT_TIME,
    )
    .expect("prepare process run");
    store
        .transition_agent_run(run_id, queued.run.revision, prepared, step)
        .await
        .expect("persist prepared run");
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
        let run_id = AgentRunId::from_bytes([8; 16]);
        let attempt = RunAttempt::new(RUN_ATTEMPT);
        let fence = RepositoryLeaseFence::new(RUN_FENCE).expect("fence");
        prepare_direct_run(&store, run_id, &path, fence).await;
        let mut child =
            Command::new("/bin/sleep").arg("60").process_group(0).spawn().expect("child process");
        let identity = process_identity::process_identity_json(child.id());
        store
            .record_agent_run_process_identity(run_id, attempt, fence.get(), identity)
            .await
            .expect("record child identity");
        let runner = DirectProcessRunner::new(service, Arc::clone(&store));
        let live = runner.recover_lost(run_id, attempt, fence).await;
        child.kill().expect("kill real child");
        child.wait().expect("reap real child");
        assert!(live.expect("live process probe").is_none());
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
