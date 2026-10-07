use agents::microvm::session::McpHostChannel;
use agents::{LeaseService, SystemLeaseClock};
use gitvane_core::agent_run_setup::{initialize_run_services, submit_agent_run};
use shared_errors::{AgentRunError, ConflictAgentRefusal, Error, Result};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
};
use shared_types::agent_tooling::{AgentRole, RunToolGrant};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use store::open_app_sql_store;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const RUN_ID_BYTES: [u8; 16] = [7; 16];
const TASK_REF: &str = "NGG-1536";
const INSTRUCTIONS: &str = "Review the change";

struct TestMcpHost;

impl RunMcpHost for TestMcpHost {
    fn register<'a>(
        &'a self,
        _grant: RunToolGrant,
        _role: AgentRole,
        _repository_identity: String,
        _effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn serve<'a>(
        &'a self,
        _channel: McpHostChannel,
        _grant: RunToolGrant,
        _effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn desktop_setup_keeps_runs_available_without_vm_and_refuses_conflict_submission() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let bus = BusService::new(store.bus().expect("bus store"));
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .expect("leases"),
    );
    let missing_resources = directory.path().join("missing-resources");
    let (services, runner) = initialize_run_services(
        Arc::clone(&store),
        directory.path(),
        Some(&missing_resources),
        Arc::new(RepositoryScope::default()),
        GitScheduler::default(),
        leases,
        Arc::new(TestMcpHost),
        bus,
    )
    .expect("run services");
    assert!(runner.is_none());
    assert!(!services.conflict_available());
    let run_id = AgentRunId::from_bytes(RUN_ID_BYTES);
    let request = AgentRunRequest::new(
        run_id,
        directory.path().to_str().expect("repository path").to_owned(),
        RunKind::Conflict,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(
            BoundedText::new(INSTRUCTIONS.to_owned()).expect("instructions"),
            Vec::new(),
        )
        .expect("run input"),
    )
    .expect("request");
    assert!(matches!(
        submit_agent_run(services.as_ref(), request).await,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::InvalidBundle })
    ));
    assert!(matches!(
        store.get_agent_run(run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } })
    ));
}
