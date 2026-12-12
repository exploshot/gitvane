use agent_mcp::run_host::SharedMcpHost;
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error};
use shared_types::AgentRunId;
use shared_types::agent_tooling::{AgentRole, RunToolGrant};
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use std::sync::{Arc, Mutex};
use team_docs::KeyVault;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_runs::RunMcpHost;
use workspace_runtime::agent_tooling::{
    RunTooling, StoreToolConfiguration, WorkspaceToolingSource,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const RUN_SEED: u8 = 17;
const FENCE: u64 = 3;
const REPOSITORY_IDENTITY: &str = "test-repository";
const GRANT_EXPIRY_MS: i64 = i64::MAX;

#[derive(Default)]
struct MemoryKeyVault(Mutex<Option<Vec<u8>>>);

impl KeyVault for MemoryKeyVault {
    fn read(&self) -> shared_errors::Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn write(&self, secret: &[u8]) -> shared_errors::Result<()> {
        *self.0.lock().unwrap() = Some(secret.to_vec());
        Ok(())
    }
}

fn memory_vault() -> Arc<dyn KeyVault + Send + Sync> {
    Arc::new(MemoryKeyVault::default())
}

#[tokio::test]
async fn registration_uses_the_shared_host_with_and_without_bus() {
    let scratch = tempfile::tempdir().expect("temporary store directory");
    let store = Arc::new(store::open_cli_bus_sql_store(scratch.path()).expect("SQL store"));
    let scope = Arc::new(RepositoryScope::default());
    let configuration = Arc::new(StoreToolConfiguration::new(Arc::clone(&store)));
    let source = WorkspaceToolingSource::new(Arc::clone(&scope), Arc::clone(&store), configuration);
    let tooling = Arc::new(RunTooling::new(source));
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let without_bus = SharedMcpHost::new(
        Arc::clone(&tooling),
        Arc::clone(&scope),
        scheduler.clone(),
        Arc::clone(&store),
        memory_vault(),
        None,
    );
    let with_bus = SharedMcpHost::new(
        tooling,
        scope,
        scheduler,
        Arc::clone(&store),
        memory_vault(),
        Some(BusService::new(store.bus().expect("bus store"))),
    );
    let effective = EffectiveConfiguration {
        schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        applied_scopes: Vec::new(),
        rules: Vec::new(),
        skills: Vec::new(),
        mcp_policy: McpPolicy { default_decision: McpDecision::Deny, entries: Vec::new() },
        mcp_servers: Vec::new(),
    };
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&effective).expect("config")));
    let grant = RunToolGrant::new(
        AgentRunId::from_bytes([RUN_SEED; 16]),
        FENCE,
        digest.clone(),
        Vec::new(),
        GRANT_EXPIRY_MS,
    )
    .expect("grant");
    without_bus
        .register(
            grant.clone(),
            AgentRole::Author,
            REPOSITORY_IDENTITY.to_owned(),
            effective.clone(),
        )
        .await
        .expect("registration without bus");
    with_bus
        .register(grant, AgentRole::Author, REPOSITORY_IDENTITY.to_owned(), effective.clone())
        .await
        .expect("registration with bus");
    let stale_grant = RunToolGrant::new(
        AgentRunId::from_bytes([RUN_SEED; 16]),
        FENCE,
        "0".repeat(digest.len()),
        Vec::new(),
        GRANT_EXPIRY_MS,
    )
    .expect("stale grant");
    let without_bus_error = without_bus
        .register(
            stale_grant.clone(),
            AgentRole::Author,
            REPOSITORY_IDENTITY.to_owned(),
            effective.clone(),
        )
        .await;
    let with_bus_error = with_bus
        .register(stale_grant, AgentRole::Author, REPOSITORY_IDENTITY.to_owned(), effective)
        .await;
    assert!(matches!(
        without_bus_error,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
    assert!(matches!(
        with_bus_error,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
}
