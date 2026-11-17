use agents::RepositoryLeaseFence;
use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{AgentRole, GitVaneTool, ToolApproval, ToolApprovalScope};
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use std::path::PathBuf;
use std::sync::Arc;
use workspace_runtime::agent_tooling::{AgentToolingService, ToolingContext, ToolingSource};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const RUN_SEED: u8 = 71;
const FOREIGN_RUN_SEED: u8 = 72;
const FENCE: u64 = 5;
const MAIN_REPOSITORY: &str = "main";
const FOREIGN_REPOSITORY: &str = "foreign";
const UNGRANTED_REPOSITORY: &str = "ungranted";
const INVALID_DIGEST: &str = "invalid-digest";
const SERVER_ID: &str = "example-server";
const SECRET_MARKER: &str = "example-private-token";

#[test]
fn production_agent_mcp_host_uses_shared_tooling_and_run_lifetime() {
    let entry = include_str!("../src/main.rs");
    let host = include_str!("../src/agent_tooling_commands.rs");
    let shared = include_str!("../../crates/gitvane-core/src/agent_tooling.rs");
    let run_host = include_str!("../../crates/agent-mcp/src/run_host.rs");
    let runs = include_str!("../../crates/workspace-runtime/src/agent_runs.rs");
    assert!(
        entry.contains("let mcp_host = Arc::new(ngg::agent_tooling_commands::initialize_mcp_host(")
    );
    assert!(entry.contains("manage_once(app, run_services, AGENT_RUN_SERVICES_ALREADY_MANAGED)?"));
    assert!(entry.contains("app.manage(tooling_service)"));
    assert!(host.contains("SharedMcpHost::new("));
    assert!(host.contains("service.tooling()"));
    assert!(shared.contains("pub use agent_mcp::run_host::SharedMcpHost"));
    assert!(run_host.contains("server.serve_with_relay_exit(channel, grant, relay_exited).await"));
    assert!(runs.contains("mcp_handle.open_host_mcp_channel(fence)"));
    let compact_runs: String = runs.split_whitespace().collect();
    assert!(compact_runs.contains(
        "host.serve(channel,mcp_grant,effective,Arc::clone(&mcp_host_exit.relay_closed)"
    ));
    assert!(runs.contains("mcp_handle.terminal_waiter()"));
}

#[test]
fn desktop_mcp_host_binds_the_run_bus_and_cli_host_keeps_optional_bus() {
    let run_host = include_str!("../../crates/agent-mcp/src/run_host.rs");
    let desktop = include_str!("../src/agent_tooling_commands.rs");
    let conflict = include_str!("../../crates/cli/src/commands/agent_conflict.rs");
    let review = include_str!("../../crates/gitvane-core/src/agent_run_setup.rs");
    assert!(run_host.contains("bus.bind_run(grant.run_id(), grant.fence()).await?"));
    assert!(run_host.contains("GrantedToolExecutor::with_bus("));
    assert!(run_host.contains("None => GrantedToolExecutor::new(broker)"));
    assert!(desktop.contains("Some(bus)"));
    assert!(conflict.contains("Some(bus.clone())"));
    assert!(review.contains("bus: None"));
}

#[cfg(feature = "mcp-bridge")]
const BRIDGE_DENIED_COMMAND_COUNT: usize = 7;

#[derive(Clone)]
struct FakeSource {
    repository_identity: String,
    worktree_path: PathBuf,
}

impl ToolingSource for FakeSource {
    async fn approval_context(
        &self,
        run_id: AgentRunId,
        _repository_path: &std::path::Path,
    ) -> Result<ToolingContext> {
        self.context(run_id).await
    }

    async fn context(&self, run_id: AgentRunId) -> Result<ToolingContext> {
        if run_id != AgentRunId::from_bytes([RUN_SEED; 16]) {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant });
        }
        Ok(ToolingContext {
            run_id,
            fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
            role: AgentRole::Author,
            repository_identity: self.repository_identity.clone(),
            worktree_path: self.worktree_path.clone(),
            effective: EffectiveConfiguration {
                schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
                applied_scopes: Vec::new(),
                rules: Vec::new(),
                skills: Vec::new(),
                mcp_policy: McpPolicy { default_decision: McpDecision::Deny, entries: Vec::new() },
                mcp_servers: Vec::new(),
            },
        })
    }

    async fn approval_scope(&self) -> Result<ToolApprovalScope> {
        Ok(ToolApprovalScope::Global)
    }

    async fn put_approval(&self, _: &str, _: &ToolApproval) -> Result<()> {
        Ok(())
    }

    async fn matching_approvals(
        &self,
        _: AgentRunId,
        _: &str,
        _: &str,
    ) -> Result<Vec<GitVaneTool>> {
        Ok(Vec::new())
    }
}

struct Fixture {
    _scratch: tempfile::TempDir,
    main: String,
    foreign: String,
    ungranted: String,
    service: AgentToolingService<FakeSource>,
}

fn fixture() -> Fixture {
    let scratch = tempfile::tempdir().expect("temporary root");
    let main = scratch.path().join(MAIN_REPOSITORY);
    let foreign = scratch.path().join(FOREIGN_REPOSITORY);
    let ungranted = scratch.path().join(UNGRANTED_REPOSITORY);
    for path in [&main, &foreign, &ungranted] {
        git2::Repository::init(path).expect("repository");
    }
    let main = main.canonicalize().expect("canonical main");
    let foreign = foreign.canonicalize().expect("canonical foreign");
    let ungranted = ungranted.canonicalize().expect("canonical ungranted");
    let scope = Arc::new(RepositoryScope::default());
    for path in [&main, &foreign] {
        scope
            .grant_repository_identity(
                repository_identity_from_directory(path).expect("identity"),
                path,
                GrantSource::UserDialog,
            )
            .expect("grant");
    }
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let admission = scope.admit(&main).expect("repository admission");
    let source = FakeSource {
        repository_identity: repository_identity_from_directory(admission.common())
            .expect("main identity")
            .as_str()
            .to_owned(),
        worktree_path: main.clone(),
    };
    Fixture {
        _scratch: scratch,
        main: main.to_str().expect("main path").to_owned(),
        foreign: foreign.to_str().expect("foreign path").to_owned(),
        ungranted: ungranted.to_str().expect("ungranted path").to_owned(),
        service: AgentToolingService::new(scope, store, source),
    }
}

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([RUN_SEED; 16])
}

fn assert_refused<T>(result: Result<T>, reason: AgentToolingRejection) {
    assert!(matches!(result, Err(Error::AgentTooling { reason: actual }) if actual == reason));
}

#[tokio::test]
async fn run_tooling_refuses_foreign_run_repository_and_ungranted_path() {
    let fixture = fixture();
    let preview = fixture.service.preview_run_tool_grant(&fixture.main, run_id()).await;
    assert!(preview.is_ok());
    assert_refused(
        fixture
            .service
            .preview_run_tool_grant(&fixture.main, AgentRunId::from_bytes([FOREIGN_RUN_SEED; 16]))
            .await,
        AgentToolingRejection::StaleGrant,
    );
    assert_refused(
        fixture.service.preview_run_tool_grant(&fixture.foreign, run_id()).await,
        AgentToolingRejection::Denied,
    );
    assert!(matches!(
        fixture.service.list_run_tool_calls(&fixture.ungranted, run_id()).await,
        Err(Error::RepositoryNotInSession { .. }),
    ));
    assert_refused(
        fixture.service.approve_run_tool_grant(&fixture.foreign, run_id(), &[]).await,
        AgentToolingRejection::Denied,
    );
}

#[tokio::test]
async fn activation_refuses_invalid_digest_before_reading_configuration() {
    let fixture = fixture();
    assert_refused(
        fixture
            .service
            .set_mcp_server_activation(
                &fixture.main,
                SERVER_ID.to_owned(),
                INVALID_DIGEST.to_owned(),
                true,
            )
            .await,
        AgentToolingRejection::ServerActivationRejected,
    );
    assert!(matches!(
        fixture
            .service
            .set_mcp_server_activation(
                &fixture.ungranted,
                SERVER_ID.to_owned(),
                INVALID_DIGEST.to_owned(),
                true,
            )
            .await,
        Err(Error::RepositoryNotInSession { .. }),
    ));
}

#[tokio::test]
async fn global_approval_scope_round_trips() {
    let fixture = fixture();
    assert_eq!(
        fixture.service.get_tool_approval_scope().await.expect("initial scope"),
        ToolApprovalScope::Global
    );
    assert_eq!(
        fixture.service.set_tool_approval_scope(ToolApprovalScope::PerRun).await.expect("per run"),
        ToolApprovalScope::PerRun,
    );
    assert_eq!(
        fixture.service.set_tool_approval_scope(ToolApprovalScope::Global).await.expect("global"),
        ToolApprovalScope::Global,
    );
    assert_eq!(
        fixture.service.get_tool_approval_scope().await.expect("saved scope"),
        ToolApprovalScope::Global
    );
}

#[tokio::test]
async fn tooling_configuration_status_reads_persisted_scope_and_denies_ungranted_path() {
    let fixture = fixture();
    fixture.service.set_tool_approval_scope(ToolApprovalScope::PerRun).await.expect("scope set");
    let status = fixture
        .service
        .get_tooling_configuration_status(&fixture.main, None)
        .await
        .expect("status");
    assert!(status.servers.is_empty());
    assert_eq!(status.approval_scope, ToolApprovalScope::PerRun);
    assert!(status.approved_tools.is_none());
    assert!(matches!(
        fixture.service.get_tooling_configuration_status(&fixture.ungranted, None).await,
        Err(Error::RepositoryNotInSession { .. }),
    ));
}

#[test]
fn tooling_errors_and_bindings_expose_only_safe_metadata() {
    let error = IpcError::from(Error::AgentTooling { reason: AgentToolingRejection::Denied });
    assert_eq!(error.code, IpcErrorCode::AgentToolingDenied);
    let serialized = serde_json::to_string(&error).expect("serialized refusal");
    assert!(!serialized.contains(SECRET_MARKER));
    assert!(error.refusal.expect("typed refusal").matches_code("agent_tooling_denied"));
    let bindings =
        ngg::specta_builder().export_str(ngg::specta_typescript_config()).expect("typed bindings");
    let command_names = [
        "previewRunToolGrant",
        "approveRunToolGrant",
        "listRunToolCalls",
        "setMcpServerActivation",
        "getToolingConfigurationStatus",
        "getToolApprovalScope",
        "setToolApprovalScope",
    ];
    let mut bound = 0;
    for name in command_names {
        assert!(bindings.contains(&format!("async {name}(")));
        bound += 1;
    }
    assert_eq!(bound, command_names.len());
    let tool_call_type = bindings
        .lines()
        .find(|line| line.starts_with("export type ToolCallRecord ="))
        .expect("tool call metadata type");
    assert!(!tool_call_type.contains("token"));
    assert!(!tool_call_type.contains("raw"));
}

#[cfg(feature = "mcp-bridge")]
#[tokio::test]
async fn bridge_executed_js_cannot_invoke_agent_tooling_commands() {
    use tauri::Manager;

    let scratch = tempfile::tempdir().expect("temporary store");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let app = tauri::test::mock_app();
    assert!(app.manage(ngg::agent_tooling_commands::initialize(store)));
    let service = app.state::<Arc<ngg::agent_tooling_commands::DesktopToolingService>>();
    let errors = [
        ngg::agent_tooling_commands::preview_run_tool_grant(
            String::new(),
            run_id(),
            service.clone(),
        )
        .await
        .expect_err("preview denied"),
        ngg::agent_tooling_commands::approve_run_tool_grant(
            String::new(),
            run_id(),
            Vec::new(),
            service.clone(),
        )
        .await
        .expect_err("approval denied"),
        ngg::agent_tooling_commands::list_run_tool_calls(String::new(), run_id(), service.clone())
            .await
            .expect_err("audit denied"),
        ngg::agent_tooling_commands::set_mcp_server_activation(
            String::new(),
            SERVER_ID.to_owned(),
            INVALID_DIGEST.to_owned(),
            true,
            service.clone(),
        )
        .await
        .expect_err("activation denied"),
        ngg::agent_tooling_commands::get_tooling_configuration_status(
            String::new(),
            None,
            service.clone(),
        )
        .await
        .expect_err("configuration status denied"),
        ngg::agent_tooling_commands::get_tool_approval_scope(service.clone())
            .await
            .expect_err("scope read denied"),
        ngg::agent_tooling_commands::set_tool_approval_scope(ToolApprovalScope::Global, service)
            .await
            .expect_err("scope write denied"),
    ];
    assert_eq!(errors.len(), BRIDGE_DENIED_COMMAND_COUNT);
    assert!(errors.iter().all(|error| error.code == IpcErrorCode::AgentToolingDenied));
}

#[cfg(not(feature = "mcp-bridge"))]
#[test]
fn normal_webview_agent_tooling_ipc_is_available() {
    assert!(ngg::agent_tooling_commands::require_tooling_ipc().is_ok());
}
