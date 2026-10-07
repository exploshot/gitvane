#![cfg(unix)]

use agents::{LeaseService, SystemLeaseClock};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
    RunState,
};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use store::open_app_sql_store;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_run_remote::{AgentRunOperation, AgentRunResult, execute};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const RUN_ID_SEED: u8 = 92;
const WORKER_COUNT: usize = 1;
const RUN_CAPACITY: usize = 1;
const DEADLINE: Duration = Duration::from_secs(30);
const TASK_REF: &str = "daemon-fixture";
const SHELL_PROGRAM: &str = "/bin/sh";
const SHELL_SCRIPT: &str = "read -r task || :; trap 'exit 0' TERM; while :; do /bin/sleep 1; done";
const FENCED_CODE: &str = "agent_run_lease_fenced";

fn run(result: AgentRunResult) -> AgentRun {
    let AgentRunResult::Run(run) = result else {
        panic!("expected agent run result");
    };
    run
}

#[tokio::test]
async fn remote_run_start_pause_resume_cancel_rejects_stale_fences() {
    tokio::time::timeout(DEADLINE, async {
        let scratch = tempfile::tempdir().expect("scratch directory");
        let path = scratch.path().join("repository");
        let repository = git2::Repository::init(&path).expect("repository");
        let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
        let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
        let tree = repository.find_tree(tree_id).expect("tree");
        repository
            .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
            .expect("commit");
        let path = path.canonicalize().expect("canonical repository");
        let scope = Arc::new(RepositoryScope::default());
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&path).expect("repository identity"),
                &path,
                GrantSource::HostConfiguration,
            )
            .expect("repository grant");
        let admission = scope.admit(&path).expect("repository admission");
        let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
        let leases = Arc::new(
            LeaseService::new(WORKER_COUNT, Arc::new(SystemLeaseClock::default()))
                .expect("lease service"),
        );
        let mut launch = RunLaunchConfig::default();
        launch.register_local_task_ref(TASK_REF.to_owned()).expect("task reference");
        launch
            .insert(
                LOCAL_TASK_PROFILE.to_owned(),
                PathBuf::from(SHELL_PROGRAM),
                vec![OsString::from("-c"), OsString::from(SHELL_SCRIPT)],
                Vec::new(),
            )
            .expect("shell fixture");
        let services = RunServices::new(
            scope,
            Arc::clone(&store),
            GitScheduler::default(),
            leases,
            RUN_CAPACITY,
            launch,
        )
        .expect("run services");
        services.reconcile().await.expect("reconcile");
        let run_id = AgentRunId::from_bytes([RUN_ID_SEED; 16]);
        let request = AgentRunRequest::new(
            run_id,
            path.to_str().expect("repository path").to_owned(),
            RunKind::LocalTask,
            TASK_REF.to_owned(),
            IsolationClass::DirectProcess,
            AgentRunInput::new(
                BoundedText::new("Wait for cancellation".to_owned()).expect("instructions"),
                Vec::new(),
            )
            .expect("input"),
        )
        .expect("request");
        let started = run(execute(&services, &admission, AgentRunOperation::Start(request))
            .await
            .expect("start"));
        assert_eq!(started.state, RunState::Running);
        let first_fence = store
            .get_agent_run(run_id)
            .await
            .expect("started record")
            .lease_fence
            .expect("first fence");

        let paused = run(execute(
            &services,
            &admission,
            AgentRunOperation::Pause {
                run_id,
                revision: started.revision,
                expected_fence: Some(first_fence),
            },
        )
        .await
        .expect("pause"));
        assert_eq!(paused.state, RunState::Paused);
        let resumed = run(execute(
            &services,
            &admission,
            AgentRunOperation::Resume {
                run_id,
                revision: paused.revision,
                expected_fence: Some(first_fence),
            },
        )
        .await
        .expect("resume"));
        assert_eq!(resumed.state, RunState::Running);
        let second_fence = store
            .get_agent_run(run_id)
            .await
            .expect("resumed record")
            .lease_fence
            .expect("second fence");
        assert_ne!(second_fence, first_fence);

        let stale_pause = execute(
            &services,
            &admission,
            AgentRunOperation::Pause {
                run_id,
                revision: resumed.revision,
                expected_fence: Some(first_fence),
            },
        )
        .await
        .expect_err("stale pause fence");
        assert_eq!(stale_pause.code(), FENCED_CODE);
        let stale_cancel = execute(
            &services,
            &admission,
            AgentRunOperation::Cancel {
                run_id,
                revision: resumed.revision,
                expected_fence: Some(first_fence),
            },
        )
        .await
        .expect_err("stale cancel fence");
        assert_eq!(stale_cancel.code(), FENCED_CODE);
        let shown = run(execute(&services, &admission, AgentRunOperation::Show { run_id })
            .await
            .expect("show"));
        assert_eq!(shown.state, RunState::Running);
        assert_eq!(shown.revision, resumed.revision);

        let paused_again = run(execute(
            &services,
            &admission,
            AgentRunOperation::Pause {
                run_id,
                revision: resumed.revision,
                expected_fence: Some(second_fence),
            },
        )
        .await
        .expect("second pause"));
        assert_eq!(paused_again.state, RunState::Paused);
        let stale_resume = execute(
            &services,
            &admission,
            AgentRunOperation::Resume {
                run_id,
                revision: paused_again.revision,
                expected_fence: Some(first_fence),
            },
        )
        .await
        .expect_err("stale resume fence");
        assert_eq!(stale_resume.code(), FENCED_CODE);
        let resumed_again = run(execute(
            &services,
            &admission,
            AgentRunOperation::Resume {
                run_id,
                revision: paused_again.revision,
                expected_fence: Some(second_fence),
            },
        )
        .await
        .expect("second resume"));
        assert_eq!(resumed_again.state, RunState::Running);
        let third_fence = store
            .get_agent_run(run_id)
            .await
            .expect("second resumed record")
            .lease_fence
            .expect("third fence");
        assert_ne!(third_fence, second_fence);

        let cancelled = run(execute(
            &services,
            &admission,
            AgentRunOperation::Cancel {
                run_id,
                revision: resumed_again.revision,
                expected_fence: Some(third_fence),
            },
        )
        .await
        .expect("cancel"));
        assert_eq!(cancelled.state, RunState::Cancelled);
    })
    .await
    .expect("run lifecycle deadline");
}
