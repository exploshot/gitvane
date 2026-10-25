#![cfg(unix)]

use agents::{
    AgentRunFuture, AgentRunner, LeaseService, RepositoryLeaseFence, RunContext, RunHandle,
    RunnerLiveness, RunnerStopReport, SystemLeaseClock,
};
use shared_errors::{AgentRunError, Error, MicroVmRefusal};
use shared_types::AgentCli;
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt, RunKind,
};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::Manager;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const AGENT_WORKERS: usize = 1;
const RUNNER_PROGRAM: &str = "/bin/true";
const AUTHOR_TITLE: &str = "Sandbox change";

struct IsolatedRunner(IsolationClass);

impl AgentRunner for IsolatedRunner {
    fn isolation(&self) -> IsolationClass {
        self.0
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let isolation = self.0;
        Box::pin(async move {
            assert_eq!(context.required_isolation, isolation);
            Err(Error::AgentRun {
                reason: AgentRunError::RunnerLost { run_id: context.run_id.to_hex() },
            })
        })
    }

    fn inspect(&self, _handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        Box::pin(async { Ok(RunnerLiveness::Unknown) })
    }

    fn stop(&self, _handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        Box::pin(async { Err(Error::AgentRun { reason: AgentRunError::Persistence }) })
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

#[tokio::test]
async fn author_command_resolves_os_sandbox_from_run_services() {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let repository_path = scratch.path().join("repository");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    let base = repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .expect("base commit");
    let repository_path = repository_path.canonicalize().expect("canonical repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository_path).expect("repository identity"),
            &repository_path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("SQL store"));
    let metadata =
        git_engine::repository_metadata(repository_path.to_str().expect("repository path"))
            .expect("repository metadata");
    workspace_runtime::repository_settings::set_os_sandbox_agents(
        store.as_ref(),
        metadata.common(),
        true,
    )
    .expect("enable OS sandbox");
    let mut launch = RunLaunchConfig::default();
    launch
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(RUNNER_PROGRAM),
            Vec::new(),
            Vec::new(),
        )
        .expect("launch profile");
    let leases = Arc::new(
        LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock::default()))
            .expect("lease service"),
    );
    let services = Arc::new(
        RunServices::new(
            scope,
            Arc::clone(&store),
            GitScheduler::new(Default::default()).expect("scheduler"),
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )
        .expect("run services")
        .with_runner_for_test(Arc::new(IsolatedRunner(IsolationClass::OsSandbox))),
    );
    services.reconcile().await.expect("startup reconciliation");
    let app = tauri::test::mock_app();
    assert!(app.manage(services));
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        repository_path.to_str().expect("repository path").to_owned(),
        RunKind::Author,
        format!("author:{base}:{AUTHOR_TITLE}"),
        IsolationClass::MicroVm,
        AgentRunInput::new(
            BoundedText::new("Implement the fixture change".to_owned()).expect("instructions"),
            Vec::new(),
        )
        .expect("run input"),
    )
    .expect("author request");
    let run_id = request.run_id;
    let _submitted =
        ngg::agent_run_commands::start_agent_run(request, app.state::<Arc<RunServices>>()).await;
    let stored = store.get_agent_run(run_id).await.expect("stored author run");
    assert_eq!(stored.run.required_isolation, IsolationClass::OsSandbox);
    let status =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("agent settings status");
    assert_eq!(status.effective_backend, Some(IsolationClass::OsSandbox));
}

#[tokio::test]
async fn agent_settings_status_reports_unavailable_run_isolation() {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("SQL store"));
    let services = Arc::new(
        RunServices::new(
            Arc::new(RepositoryScope::default()),
            store,
            GitScheduler::new(Default::default()).expect("scheduler"),
            Arc::new(
                LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock::default()))
                    .expect("lease service"),
            ),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .expect("run services"),
    );
    let app = tauri::test::mock_app();
    assert!(app.manage(services));
    let status =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("agent settings status");
    assert_eq!(status.effective_backend, None);
    assert!(status.fallback_reason.is_some());
}

async fn agent_settings_status_with(
    launch: RunLaunchConfig,
    isolation: IsolationClass,
    refusal: Option<MicroVmRefusal>,
) -> shared_types::AgentSettingsStatus {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let mut services = RunServices::new(
        Arc::new(RepositoryScope::default()),
        store,
        GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(
            LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock::default()))
                .expect("leases"),
        ),
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("services")
    .with_runner_for_test(Arc::new(IsolatedRunner(isolation)));
    services.set_micro_vm_refusal(refusal);
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(services)));
    ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
        .await
        .expect("agent settings status")
}

#[tokio::test]
async fn agent_settings_reports_each_missing_micro_vm_precondition() {
    let cases = [
        MicroVmRefusal::RunnerUnavailable,
        MicroVmRefusal::GuestLayerUnavailable,
        MicroVmRefusal::MissingKvm,
        MicroVmRefusal::MissingEntitlement,
    ];
    let population = cases.len();
    assert!(population > 0);
    for reason in cases {
        let status = agent_settings_status_with(
            RunLaunchConfig::default(),
            IsolationClass::OsSandbox,
            Some(reason),
        )
        .await;
        assert_eq!(status.effective_backend, Some(IsolationClass::OsSandbox));
        assert_eq!(status.fallback_reason, Some(reason));
    }
    let status =
        agent_settings_status_with(RunLaunchConfig::default(), IsolationClass::MicroVm, None).await;
    assert_eq!(status.effective_backend, None);
    assert_eq!(status.fallback_reason, Some(MicroVmRefusal::MissingLaunchProfile));
}

#[tokio::test]
async fn agent_settings_reports_micro_vm_for_derived_profile() {
    let mut launch = RunLaunchConfig::default();
    launch
        .ensure_local_task_profile_with_executable(
            AgentCli::Codex,
            Some(PathBuf::from(RUNNER_PROGRAM)),
        )
        .expect("derived profile");
    let status = agent_settings_status_with(launch, IsolationClass::MicroVm, None).await;
    assert_eq!(status.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(status.fallback_reason, None);
}
