use crate::common::close_gui_owner_async as close_flow_store;
use gitvane_cli::commands::agent::{ModelCommand, model_with_store};
#[cfg(unix)]
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use shared_errors::InvalidRequestSite;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::flow::{FlowExecutionState, FlowPackage};
#[cfg(unix)]
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
#[cfg(unix)]
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RpcRequest, ServerWelcome,
};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::process::Command as ProcessCommand;
#[cfg(unix)]
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::Duration;
#[cfg(unix)]
use tokio::net::UnixListener;
use workspace_runtime::flow_remote::FlowResult;
#[cfg(unix)]
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

#[cfg(unix)]
const REMOTE_FLOW_GRANT: &str = "flow-fixture";
#[cfg(unix)]
const REMOTE_FLOW_GRANT_ID: &str = "flow-fixture-grant";
#[cfg(unix)]
const REMOTE_FLOW_HOST_GRANT_ID: &str = "flow-fixture-host-grant";
#[cfg(unix)]
const REMOTE_FLOW_TOKEN: [u8; 32] = [71; 32];
#[cfg(unix)]
const PRIVATE_RUNTIME_MODE: u32 = 0o700;
#[cfg(unix)]
const REMOTE_FLOW_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(unix)]
struct MismatchedFlowHost {
    operations: Arc<Mutex<Vec<RepositoryOperation>>>,
}

#[cfg(unix)]
impl ReadHandler for MismatchedFlowHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> shared_errors::Result<()> {
        Ok(())
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> shared_errors::Result<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(REMOTE_FLOW_HOST_GRANT_ID.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(REMOTE_FLOW_GRANT_ID.to_owned())?,
                label: ProtocolText::try_from(REMOTE_FLOW_GRANT.to_owned())?,
                repository_path: "/fixture/repository".to_owned(),
            }],
        }))
    }

    fn resolve_grant(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> shared_errors::Result<RemoteGrantId> {
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, _: &RepositoryOperation, _: &RepositoryResult) -> bool {
        true
    }

    async fn execute(
        &self,
        request: RpcRequest<RepositoryOperation>,
        _: Cancellation,
    ) -> shared_errors::Result<RepositoryResult> {
        self.operations.lock().expect("record remote operation").push(request.params.clone());
        Ok(RepositoryResult::Flow(FlowResult::ForRun(None)))
    }
}

#[cfg(unix)]
async fn remote_flow_command(
    directory: &std::path::Path,
    arguments: &[&str],
) -> (std::process::Output, Vec<RepositoryOperation>) {
    const REMOTE_INSTANCE: &str = "flow-mismatch-fixture";

    let operations = Arc::new(Mutex::new(Vec::new()));
    let runtime = tempfile::tempdir().expect("remote runtime");
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.path().join("token"), REMOTE_FLOW_TOKEN).expect("remote token");
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).expect("remote socket");
    let server = RemoteServer::new(
        MismatchedFlowHost { operations: Arc::clone(&operations) },
        AuthSecret::from_bytes(REMOTE_FLOW_TOKEN),
        RemoteIncarnationId::try_from(REMOTE_INSTANCE.to_owned()).expect("remote instance"),
        ProtocolText::try_from(REMOTE_INSTANCE.to_owned()).expect("remote version"),
        TransportLimits::default(),
    )
    .expect("remote server");
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("remote connection");
        server.serve_private_stream(stream).await.expect("serve remote flow");
    });
    let runtime_path = runtime.path().to_owned();
    let directory = directory.to_owned();
    let arguments: Vec<String> = arguments.iter().map(|argument| (*argument).to_owned()).collect();
    let process = tokio::task::spawn_blocking(move || {
        ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .args(["--grant", REMOTE_FLOW_GRANT, "--json"])
            .args(arguments)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory)
            .output()
            .expect("remote flow command")
    });
    let output = tokio::time::timeout(REMOTE_FLOW_TIMEOUT, process)
        .await
        .expect("remote flow process timed out")
        .expect("remote flow process");
    tokio::time::timeout(REMOTE_FLOW_TIMEOUT, serving)
        .await
        .expect("remote server timed out")
        .expect("remote server task");
    let operations = operations.lock().expect("recorded remote operations").clone();
    (output, operations)
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_flow_rejects_mismatched_result_after_transport() {
    const REQUESTED_EXECUTION_ID: &str = "requested-execution";

    let directory = tempfile::tempdir().expect("flow data directory");
    let (output, operations) =
        remote_flow_command(directory.path(), &["flow", "run", "status", REQUESTED_EXECUTION_ID])
            .await;
    assert_eq!(operations.len(), 1);
    assert!(!output.status.success());
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote flow failure");
    assert_eq!(reply["code"], "repo");
    assert_eq!(reply["class"], "internal");
}

#[test]
fn flow_mutations_match_gui_flow_actions() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let mut definition = workspace_runtime::flows::built_in_definition();
    definition.id = "cli-flow".to_owned();
    definition.name = "CLI flow".to_owned();
    let create_yaml = workspace_runtime::flows::export_yaml(&definition).expect("valid YAML");
    let path = directory.path().join("flow.yaml");
    std::fs::write(&path, create_yaml).expect("write flow");
    let yaml_path = path.to_str().expect("YAML path");

    let run = |arguments: &[&str]| -> serde_json::Value {
        let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
            .args(arguments)
            .arg("--json")
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
            .output()
            .expect("run gv flow");
        assert!(
            output.status.success(),
            "{}: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("flow JSON")
    };

    let created = run(&["flow", "create", yaml_path]);
    assert_eq!(created["result"]["summary"]["id"], definition.id);
    let listed = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "list"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("human flow list");
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    let listed = String::from_utf8(listed.stdout).expect("UTF-8 flow list");
    assert!(listed.contains("cli-flow\tCLI flow\tv0\n"), "{listed}");
    let parsed = run(&["flow", "parse", yaml_path]);
    assert_eq!(parsed["result"]["id"], definition.id);
    let rendered = run(&["flow", "render", yaml_path]);
    assert!(rendered["result"].as_str().expect("rendered YAML").contains("cli-flow"));
    let duplicated = run(&["flow", "duplicate", "cli-flow", "cli-copy", "CLI copy"]);
    assert_eq!(duplicated["result"]["summary"]["id"], "cli-copy");
    assert_eq!(duplicated["result"]["summary"]["name"], "CLI copy");
    let archived = run(&["flow", "archive", "cli-copy"]);
    assert_eq!(archived["result"]["archived"], true);
    let restored = run(&["flow", "restore", "cli-copy"]);
    assert_eq!(restored["result"]["archived"], false);

    definition.name = "Edited draft".to_owned();
    definition.edges.pop().expect("built-in connection");
    assert!(workspace_runtime::flows::validate(&definition).is_err());
    std::fs::write(
        &path,
        workspace_runtime::flows::render_draft_yaml(&definition).expect("draft YAML"),
    )
    .expect("write draft");
    let saved_draft = run(&["flow", "save-draft", yaml_path]);
    assert_eq!(saved_draft["result"]["draft"]["name"], "Edited draft");
    let failed_version = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "save-version", "cli-flow", "--json"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("reject invalid version");
    assert!(!failed_version.status.success());

    definition.edges = workspace_runtime::flows::built_in_definition().edges;
    std::fs::write(
        &path,
        workspace_runtime::flows::render_draft_yaml(&definition).expect("valid draft YAML"),
    )
    .expect("write valid draft");
    run(&["flow", "save-draft", yaml_path]);
    let version = run(&["flow", "save-version", "cli-flow"]);
    assert_eq!(version["result"]["number"], 1);
    assert_eq!(version["result"]["definition"]["name"], "Edited draft");

    let moved = run(&["flow", "edit", "cli-flow", "move-node", "plan", "12", "34"]);
    let nodes = moved["result"]["draft"]["nodes"].as_array().expect("draft nodes");
    let plan = nodes.iter().find(|node| node["id"] == "plan").expect("plan node");
    assert_eq!(plan["position"]["x"], 12);
    assert_eq!(plan["position"]["y"], 34);
    let added =
        run(&["flow", "edit", "cli-flow", "add-node", "agents.plan", "Plan again", "1", "2"]);
    let count = added["result"]["draft"]["nodes"].as_array().expect("draft nodes").len();
    assert_eq!(count, nodes.len() + 1);
    let refused = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "edit", "cli-flow", "connect", "review", "missing", "cleanup", "--json"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("reject unknown outcome");
    assert!(!refused.status.success());
    let reply: serde_json::Value =
        serde_json::from_slice(&refused.stdout).expect("unknown outcome failure");
    assert_eq!(reply["code"], "flow_unknown_outcome");
}

fn run_flow_failure(directory: &std::path::Path, arguments: &[&str]) -> serde_json::Value {
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory)
        .output()
        .expect("run invalid gv flow command");
    assert!(!output.status.success());
    serde_json::from_slice(&output.stdout).expect("flow failure JSON")
}

#[test]
fn remote_flow_commands_never_open_a_local_flow_store() {
    let directory = tempfile::tempdir().expect("flow fixture directory");
    let data_file = directory.path().join("unusable-data-file");
    std::fs::write(&data_file, b"not a directory").expect("data file");
    let runtime = directory.path().join("missing-daemon-runtime");
    let runtime = runtime.to_str().expect("runtime path");
    let failed = run_flow_failure(
        &data_file,
        &["flow", "run", "status", "missing-execution", "--remote", runtime, "--grant", "fixture"],
    );
    assert_eq!(failed["code"], "remote_session_unavailable");
    let package = serde_json::json!({
        "repositoryPath": "/client/repository",
        "title": "Implement issue",
        "brief": "Change code",
        "targetBranch": "main",
        "plan": null
    })
    .to_string();
    let failed_start = run_flow_failure(
        &data_file,
        &[
            "flow",
            "run",
            "start",
            workspace_runtime::flows::BUILTIN_FLOW_ID,
            "--version",
            "1",
            "--package",
            &package,
            "--remote",
            runtime,
            "--grant",
            "fixture",
        ],
    );
    assert_eq!(failed_start["code"], "remote_session_unavailable");
    assert!(data_file.is_file());
}

fn run_flow_json(directory: &std::path::Path, arguments: &[&str]) -> serde_json::Value {
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory)
        .output()
        .expect("run gv flow JSON");
    assert!(
        output.status.success(),
        "{}: stdout={} stderr={}",
        arguments.join(" "),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("flow JSON reply")
}

#[test]
fn gv_flow_run_start_status_and_stop_preserve_unavailable_execution() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let package = FlowPackage {
        repository_path: repository.to_str().expect("repository path").to_owned(),
        title: "CLI execution".to_owned(),
        brief: "Implement the package".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Implement task".to_owned()]),
        multiplan_approval: None,
    };
    let package_json = serde_json::to_string(&package).expect("package JSON");
    std::fs::remove_dir_all(&repository).expect("remove repository");
    let started = run_flow_json(
        directory.path(),
        &[
            "flow",
            "run",
            "start",
            workspace_runtime::flows::BUILTIN_FLOW_ID,
            "--version",
            "1",
            "--package",
            &package_json,
        ],
    );
    assert_eq!(started["command"], "flow.run.start");
    assert_eq!(started["result"]["state"], "unavailable");
    let id = started["result"]["id"].as_str().expect("execution id");
    let revision = started["result"]["revision"].as_u64().expect("execution revision").to_string();
    let status = run_flow_json(directory.path(), &["flow", "run", "status", id]);
    assert_eq!(status["command"], "flow.run.status");
    assert_eq!(status["result"]["id"], id);
    assert_eq!(status["result"]["state"], "unavailable");
    let stop_result =
        run_flow_json(directory.path(), &["flow", "run", "stop", id, "--revision", &revision]);
    assert_eq!(stop_result["command"], "flow.run.stop");
    assert_eq!(stop_result["result"]["state"], "unavailable");
    assert_eq!(stop_result["result"]["revision"], started["result"]["revision"]);
}

#[tokio::test]
async fn gv_flow_run_approve_reject_and_resume_use_saved_revisions() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let sql = store::open_app_sql_store(directory.path()).expect("open flow store");
    workspace_runtime::flows::ensure_builtin(&sql).await.expect("built-in flow");
    let package = FlowPackage {
        repository_path: directory
            .path()
            .join("missing-repository")
            .to_str()
            .expect("repository path")
            .to_owned(),
        title: "CLI decision".to_owned(),
        brief: "Review the package".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Implement task".to_owned()]),
        multiplan_approval: None,
    };
    let approve_id =
        shared_types::agent_runtime::AgentRunId::generate().expect("approve id").to_hex();
    let reject_id =
        shared_types::agent_runtime::AgentRunId::generate().expect("reject id").to_hex();
    let resume_id =
        shared_types::agent_runtime::AgentRunId::generate().expect("resume id").to_hex();
    let states = [
        (approve_id.as_str(), FlowExecutionState::WaitingDelivery),
        (reject_id.as_str(), FlowExecutionState::WaitingDelivery),
        (resume_id.as_str(), FlowExecutionState::Running),
    ];
    for &(id, state) in &states {
        let mut execution = workspace_runtime::flow_execution::start(
            id.to_owned(),
            workspace_runtime::flows::BUILTIN_FLOW_VERSION,
            workspace_runtime::flows::built_in_definition(),
            package.clone(),
            1,
        )
        .expect("execution fixture");
        execution.state = state;
        sql.admit_flow_execution(execution, false, |_| Ok(())).await.expect("save execution");
    }
    let saved = sql
        .list_flow_executions(workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned())
        .await
        .expect("saved executions");
    assert!(!saved.is_empty());
    assert_eq!(saved.len(), states.len());
    close_flow_store(&sql, directory.path()).await;
    drop(sql);
    let approved = run_flow_json(
        directory.path(),
        &["flow", "run", "approve", &approve_id, "--revision", "0"],
    );
    assert_eq!(approved["command"], "flow.run.approve");
    assert_eq!(approved["result"]["state"], "unavailable");
    let approved_status = run_flow_json(directory.path(), &["flow", "run", "status", &approve_id]);
    assert_eq!(approved_status["result"]["state"], "unavailable");
    let rejected =
        run_flow_json(directory.path(), &["flow", "run", "reject", &reject_id, "--revision", "0"]);
    assert_eq!(rejected["command"], "flow.run.reject");
    assert_eq!(rejected["result"]["state"], "rejected");
    let stale = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "run", "reject", &reject_id, "--revision", "0", "--json"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("run gv flow with stale revision");
    assert!(!stale.status.success());
    let stale: serde_json::Value =
        serde_json::from_slice(&stale.stdout).expect("stale revision JSON");
    assert_eq!(stale["code"], "flow_execution_changed");
    let interrupted = run_flow_json(directory.path(), &["flow", "run", "status", &resume_id]);
    assert_eq!(interrupted["result"]["state"], "interrupted");
    let interrupted_revision =
        interrupted["result"]["revision"].as_u64().expect("interrupted revision").to_string();
    let resumed = run_flow_json(
        directory.path(),
        &["flow", "run", "resume", &resume_id, "--revision", &interrupted_revision],
    );
    assert_eq!(resumed["command"], "flow.run.resume");
    assert_eq!(resumed["result"]["state"], "unavailable");
    let resumed_status = run_flow_json(directory.path(), &["flow", "run", "status", &resume_id]);
    assert_eq!(resumed_status["result"]["state"], "unavailable");
}

#[test]
fn gv_flow_library_commands_work_without_a_repository() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let yaml_path = directory.path().join("import.yaml");
    let yaml =
        workspace_runtime::flows::export_yaml(&workspace_runtime::flows::built_in_definition())
            .expect("built-in YAML")
            .replace(workspace_runtime::flows::BUILTIN_FLOW_ID, "imported-flow");
    std::fs::write(&yaml_path, yaml).expect("write import YAML");
    let yaml_path = yaml_path.to_str().expect("YAML path");

    for arguments in [
        vec!["flow", "validate", yaml_path],
        vec!["flow", "import", yaml_path],
        vec!["flow", "list"],
        vec!["flow", "show", "imported-flow"],
        vec!["flow", "simulate", "imported-flow"],
        vec!["flow", "export", "imported-flow"],
    ] {
        let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
            .args(&arguments)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
            .output()
            .expect("run gv flow");
        assert!(
            output.status.success(),
            "{}: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!output.stdout.is_empty(), "{}", arguments.join(" "));
    }

    let duplicate_choice = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "flow",
            "simulate",
            "imported-flow",
            "--choice",
            "implement=failed",
            "--choice",
            "implement=completed",
            "--json",
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("run gv flow with duplicate choice");
    assert!(!duplicate_choice.status.success());
    let response: serde_json::Value =
        serde_json::from_slice(&duplicate_choice.stdout).expect("flow failure JSON");
    assert_eq!(response["code"], "flow_simulation_choice");
}

#[tokio::test]
async fn gv_flow_run_start_admits_its_first_agent_run() {
    let fixture = crate::common::repository();
    fixture
        .repo
        .reference("refs/heads/main", fixture.head, true, "target branch")
        .expect("target branch");
    let data = fixture.temp.path().join("app-data");
    let sql = std::sync::Arc::new(store::open_app_sql_store(&data).expect("open flow store"));
    workspace_runtime::agent_runs::set_repository_choice(
        &sql,
        &fixture.repo.commondir().canonicalize().expect("common directory"),
        shared_types::RepositoryAgentChoice::OnThisComputer,
    )
    .expect("agents on this computer");
    workspace_runtime::agent_runs::confirm_fork_commit(
        &sql,
        &fixture.repo.commondir().canonicalize().expect("common directory"),
        &fixture.head.to_string(),
    )
    .expect("confirmed commit");
    let snapshot = model_with_store(ModelCommand::Snapshot, sql.clone(), &data, None)
        .await
        .expect("account snapshot");
    let disabled = AccountProfile {
        id: AccountId::try_from("00000000-0000-0000-0000-000000000097".to_owned())
            .expect("account id"),
        tool: AccountToolKind::Codex,
        label: "disabled".to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: false,
        concurrency_cap: 1,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
        key_account_use: shared_types::account_registry::KeyAccountUse::Unasked,
        run_limit: None,
    };
    model_with_store(
        ModelCommand::Add {
            profile: serde_json::to_string(&disabled).expect("account JSON"),
            revision: snapshot.result["revision"].as_str().expect("revision").to_owned(),
        },
        sql.clone(),
        &data,
        None,
    )
    .await
    .expect("add account");
    close_flow_store(&sql, &data).await;
    drop(sql);
    let package = FlowPackage {
        repository_path: fixture.path.to_str().expect("repository path").to_owned(),
        title: "CLI first step".to_owned(),
        brief: "Plan the package".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        multiplan_approval: None,
    };
    let started = run_flow_json(
        &data,
        &[
            "flow",
            "run",
            "start",
            workspace_runtime::flows::BUILTIN_FLOW_ID,
            "--version",
            "1",
            "--package",
            &serde_json::to_string(&package).expect("package JSON"),
        ],
    );
    let reason = started["result"]["events"]
        .as_array()
        .expect("flow events")
        .iter()
        .find(|event| event["state"] == "failed")
        .and_then(|event| event["outcome"].as_str())
        .expect("failed step reason");
    assert!(reason.contains(&InvalidRequestSite::PoolNoEligibleAccount.to_string()), "{reason}");
}
