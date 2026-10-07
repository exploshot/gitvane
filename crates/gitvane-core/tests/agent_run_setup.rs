use agents::microvm::session::McpHostChannel;
use agents::{AccountPool, LeaseService, ModelAccount, SystemAccountPoolClock, SystemLeaseClock};
use gitvane_core::agent_run_setup::{initialize_run_services, submit_agent_run};
use shared_errors::{AgentRunError, ConflictAgentRefusal, Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
};
use shared_types::agent_tooling::{AgentRole, RunToolGrant};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use store::{AccountRegistryMutation, open_app_sql_store};
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_accounts::configured_pool;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const RUN_ID_BYTES: [u8; 16] = [7; 16];
const TASK_REF: &str = "NGG-1536";
const INSTRUCTIONS: &str = "Review the change";
const FIRST_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000001536";
const SECOND_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000001537";
const MODEL_FAMILY: &str = "codex";
const ACCOUNT_CONCURRENCY: usize = 1;
const ACCOUNT_TIMESTAMP: i64 = 1;

fn profile(id: &str) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).expect("account id"),
        tool: AccountToolKind::Codex,
        label: id.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: ACCOUNT_CONCURRENCY,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    }
}

#[test]
fn desktop_pool_initialization_retries_with_latest_registry_revision() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let (_, initial_revision) =
        store.load_configured_account_registry_revision().expect("empty registry");
    store
        .mutate_configured_account_registry(
            initial_revision,
            AccountRegistryMutation::Add(profile(FIRST_ACCOUNT_ID)),
        )
        .expect("first account");
    let mut attempts = 0;
    let (registry, pool) = configured_pool(&store, |registry, revision| {
        attempts += 1;
        if attempts == 1 {
            store.mutate_configured_account_registry(
                revision.clone(),
                AccountRegistryMutation::Add(profile(SECOND_ACCOUNT_ID)),
            )?;
        }
        let accounts = registry
            .accounts()
            .iter()
            .map(|profile| ModelAccount {
                id: profile.id.clone(),
                credential_id: profile.id.clone(),
                tool: profile.tool,
                enabled: profile.enabled,
                concurrency_cap: profile.concurrency_cap,
                model_families: vec![MODEL_FAMILY.to_owned()],
            })
            .collect();
        AccountPool::new_durable_at_revision(
            registry,
            accounts,
            Arc::new(SystemAccountPoolClock),
            Arc::clone(&store),
            revision,
        )
    })
    .expect("latest pool");
    assert_eq!(attempts, 2);
    assert_eq!(registry.accounts().len(), 2);
    let pool = pool.expect("configured pool");
    let statuses = pool.snapshot().expect("pool snapshot");
    assert_eq!(statuses.len(), registry.accounts().len());
    assert!(statuses.iter().any(|status| status.id.as_str() == SECOND_ACCOUNT_ID));
}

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
        Some(bus),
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
