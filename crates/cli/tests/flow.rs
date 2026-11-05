use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::{
    Command,
    flow::{FlowCommand, FlowRunCommand},
};
#[cfg(unix)]
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
#[cfg(unix)]
use shared_types::flow::FlowExecution;
use shared_types::flow::{FlowExecutionEvent, FlowExecutionState, FlowNodeState, FlowPackage};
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
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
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
const REMOTE_FLOW_EXECUTION_ID: &str = "fixture-execution";

#[cfg(unix)]
struct MismatchedFlowHost {
    operations: Arc<Mutex<Vec<RepositoryOperation>>>,
    settle_start: bool,
    execution: Mutex<Option<FlowExecution>>,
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
        if self.settle_start {
            match request.params {
                RepositoryOperation::Flow(FlowOperation::Start {
                    version,
                    package,
                    definition: Some(definition),
                    ..
                }) => {
                    let execution = workspace_runtime::flow_execution::start(
                        REMOTE_FLOW_EXECUTION_ID.to_owned(),
                        version,
                        *definition,
                        package,
                        1,
                    )?;
                    *self.execution.lock().expect("flow execution") = Some(execution.clone());
                    return Ok(RepositoryResult::Flow(FlowResult::Execution(execution)));
                }
                RepositoryOperation::Flow(FlowOperation::Get { id }) => {
                    let mut stored = self.execution.lock().expect("flow execution");
                    let execution = stored.as_mut().expect("started flow execution");
                    assert_eq!(id, execution.id);
                    execution.state = FlowExecutionState::Completed;
                    execution.revision += 1;
                    return Ok(RepositoryResult::Flow(FlowResult::Execution(execution.clone())));
                }
                _ => {}
            }
        }
        Ok(RepositoryResult::Flow(FlowResult::ForRun(None)))
    }
}

#[cfg(unix)]
async fn remote_flow_command(
    directory: &std::path::Path,
    arguments: &[&str],
) -> (std::process::Output, Vec<RepositoryOperation>) {
    remote_flow_command_with_settlement(directory, arguments, false).await
}

#[cfg(unix)]
async fn remote_flow_command_with_settlement(
    directory: &std::path::Path,
    arguments: &[&str],
    settle_start: bool,
) -> (std::process::Output, Vec<RepositoryOperation>) {
    const REMOTE_INSTANCE: &str = "flow-mismatch-fixture";

    let operations = Arc::new(Mutex::new(Vec::new()));
    let runtime = tempfile::tempdir().expect("remote runtime");
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.path().join("token"), REMOTE_FLOW_TOKEN).expect("remote token");
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).expect("remote socket");
    let server = RemoteServer::new(
        MismatchedFlowHost {
            operations: Arc::clone(&operations),
            settle_start,
            execution: Mutex::new(None),
        },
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
async fn remote_flow_start_keeps_session_until_execution_settles() {
    const FLOW_VERSION: &str = "1";

    let directory = tempfile::tempdir().expect("flow data directory");
    let package = serde_json::to_string(&FlowPackage {
        repository_path: "/fixture/repository".to_owned(),
        title: "Remote flow".to_owned(),
        brief: "Keep the admitted flow connected".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        programme_approval: None,
    })
    .expect("flow package");
    let (output, operations) = remote_flow_command_with_settlement(
        directory.path(),
        &[
            "flow",
            "run",
            "start",
            workspace_runtime::flows::BUILTIN_FLOW_ID,
            "--version",
            FLOW_VERSION,
            "--package",
            &package,
        ],
        true,
    )
    .await;
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("settled flow reply");
    assert_eq!(reply["result"]["state"], "completed");
    assert_eq!(operations.len(), 2);
    assert!(matches!(&operations[0], RepositoryOperation::Flow(FlowOperation::Start { .. })));
    assert!(matches!(
        &operations[1],
        RepositoryOperation::Flow(FlowOperation::Get { id }) if id == REMOTE_FLOW_EXECUTION_ID
    ));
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

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_flow_start_requires_local_custom_definition() {
    const MISSING_FLOW_ID: &str = "missing-custom-flow";
    const FLOW_VERSION: &str = "1";
    const SECOND_FLOW_VERSION: &str = "2";
    const SECOND_FLOW_NUMBER: u32 = 2;

    let directory = tempfile::tempdir().expect("flow data directory");
    let package = serde_json::to_string(&FlowPackage {
        repository_path: "/fixture/repository".to_owned(),
        title: "Remote flow".to_owned(),
        brief: "Require the selected local definition".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        programme_approval: None,
    })
    .expect("flow package");
    let (missing, missing_operations) = remote_flow_command(
        directory.path(),
        &[
            "flow",
            "run",
            "start",
            MISSING_FLOW_ID,
            "--version",
            FLOW_VERSION,
            "--package",
            &package,
        ],
    )
    .await;
    assert_eq!(missing.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_NOT_FOUND)));
    let reply: serde_json::Value =
        serde_json::from_slice(&missing.stdout).expect("missing flow failure");
    assert_eq!(reply["code"], "flow_not_found");
    assert_eq!(reply["class"], "not_found");

    let (_, builtin_operations) = remote_flow_command(
        directory.path(),
        &[
            "flow",
            "run",
            "start",
            workspace_runtime::flows::BUILTIN_FLOW_ID,
            "--version",
            FLOW_VERSION,
            "--package",
            &package,
        ],
    )
    .await;
    assert_eq!(builtin_operations.len(), 1);
    assert!(matches!(
        &builtin_operations[0],
        RepositoryOperation::Flow(FlowOperation::Start { flow_id, definition: Some(definition), .. })
            if flow_id == workspace_runtime::flows::BUILTIN_FLOW_ID
                && **definition == workspace_runtime::flows::built_in_definition()
    ));
    let local = store::open_app_sql_store(directory.path()).expect("open local flow store");
    let mut second = workspace_runtime::flows::built_in_definition();
    second.name = "Locally saved built-in version two".to_owned();
    local.save_flow_draft(second.clone()).await.expect("save second draft");
    let saved = local
        .save_flow_version(second.id, workspace_runtime::flows::validate)
        .await
        .expect("save second version");
    assert_eq!(saved.number, SECOND_FLOW_NUMBER);
    local.close().await.expect("close local flow store");
    let (_, second_operations) = remote_flow_command(
        directory.path(),
        &[
            "flow",
            "run",
            "start",
            workspace_runtime::flows::BUILTIN_FLOW_ID,
            "--version",
            SECOND_FLOW_VERSION,
            "--package",
            &package,
        ],
    )
    .await;
    assert_eq!(second_operations.len(), 1);
    assert!(matches!(
        &second_operations[0],
        RepositoryOperation::Flow(FlowOperation::Start {
            version: SECOND_FLOW_NUMBER,
            definition: Some(definition),
            ..
        }) if **definition == saved.definition
    ));
    assert!(missing_operations.is_empty());
}

#[test]
fn flow_remote_result_must_match_requested_operation() {
    const EXECUTION_ID: &str = "flow-execution";
    const OTHER_EXECUTION_ID: &str = "other-execution";
    const OTHER_FLOW_ID: &str = "other-flow";
    const OTHER_REPOSITORY_PATH: &str = "/other/repository";
    const LINKED_RUN_ID: &str = "linked-run";
    const OTHER_RUN_ID: &str = "other-run";
    const FLOW_VERSION: u32 = 1;
    const INITIAL_REVISION: u64 = 0;

    let directory = tempfile::tempdir().expect("flow package directory");
    let definition = workspace_runtime::flows::built_in_definition();
    let flow_id = definition.id.clone();
    let package = FlowPackage {
        repository_path: directory.path().to_str().expect("package path").to_owned(),
        title: "Remote result".to_owned(),
        brief: "Check response correspondence".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        programme_approval: None,
    };
    let mut execution = workspace_runtime::flow_execution::start(
        EXECUTION_ID.to_owned(),
        FLOW_VERSION,
        definition,
        package.clone(),
        1,
    )
    .expect("flow execution");
    assert!(!execution.nodes.is_empty());
    execution.nodes[0].agent_run_ids.push(LINKED_RUN_ID.to_owned());

    let get = FlowOperation::Get { id: EXECUTION_ID.to_owned() };
    let start = FlowOperation::Start {
        flow_id: flow_id.clone(),
        version: FLOW_VERSION,
        package: package.clone(),
        definition: None,
    };
    let list = FlowOperation::List { flow_id: flow_id.clone(), offset: 0 };
    let for_run = FlowOperation::ForRun { run_id: LINKED_RUN_ID.to_owned() };
    let result = FlowResult::Execution(execution.clone());
    let repository_path = execution.package.repository_path.clone();

    assert!(result.matches(&get, &repository_path));
    assert!(!result.matches(&start, &repository_path));
    let start = FlowOperation::Start {
        flow_id: flow_id.clone(),
        version: FLOW_VERSION,
        package: package.clone(),
        definition: Some(Box::new(execution.definition.clone())),
    };
    assert!(result.matches(&start, &repository_path));
    assert!(!result.matches(&start, OTHER_REPOSITORY_PATH));
    let mut wrong_definition = execution.definition.clone();
    wrong_definition.name = OTHER_FLOW_ID.to_owned();
    assert!(!result.matches(
        &FlowOperation::Start {
            flow_id: flow_id.clone(),
            version: FLOW_VERSION,
            package: package.clone(),
            definition: Some(Box::new(wrong_definition)),
        },
        &repository_path,
    ));
    assert!(
        !result
            .matches(&FlowOperation::Get { id: OTHER_EXECUTION_ID.to_owned() }, &repository_path)
    );
    assert!(!result.matches(
        &FlowOperation::Start {
            flow_id,
            version: FLOW_VERSION + 1,
            package: package.clone(),
            definition: Some(Box::new(execution.definition.clone())),
        },
        &repository_path
    ));
    assert!(!result.matches(
        &FlowOperation::Start {
            flow_id: OTHER_FLOW_ID.to_owned(),
            version: FLOW_VERSION,
            package,
            definition: Some(Box::new(execution.definition.clone())),
        },
        &repository_path
    ));
    assert!(!result.matches(
        &FlowOperation::Stop {
            id: OTHER_EXECUTION_ID.to_owned(),
            expected_revision: INITIAL_REVISION,
        },
        &repository_path
    ));
    assert!(!result.matches(&list, &repository_path));
    assert!(!FlowResult::List { executions: vec![execution.clone()], next_offset: None }.matches(
        &FlowOperation::List { flow_id: OTHER_FLOW_ID.to_owned(), offset: 0 },
        &repository_path
    ));
    assert!(
        FlowResult::List { executions: vec![execution.clone()], next_offset: None }
            .matches(&list, &repository_path)
    );
    assert!(
        !FlowResult::List { executions: vec![execution.clone()], next_offset: None }
            .matches(&list, OTHER_REPOSITORY_PATH)
    );
    assert!(
        FlowResult::List {
            executions: vec![execution.clone()],
            next_offset: Some(store::FLOW_EXECUTION_PAGE_SIZE as u64),
        }
        .matches(&list, &repository_path)
    );
    assert!(
        !FlowResult::List { executions: vec![execution.clone()], next_offset: Some(0) }
            .matches(&list, &repository_path)
    );
    assert!(
        !FlowResult::List {
            executions: vec![execution.clone()],
            next_offset: Some(store::FLOW_EXECUTION_PAGE_SIZE as u64 + 1),
        }
        .matches(&list, &repository_path)
    );
    assert!(
        !FlowResult::ForRun(Some(execution.clone()))
            .matches(&FlowOperation::ForRun { run_id: OTHER_RUN_ID.to_owned() }, &repository_path)
    );
    assert!(FlowResult::ForRun(Some(execution.clone())).matches(&for_run, &repository_path));
    assert!(!FlowResult::ForRun(Some(execution)).matches(&for_run, OTHER_REPOSITORY_PATH));
    assert!(FlowResult::ForRun(None).matches(&for_run, &repository_path));
}

#[cfg(unix)]
const GUI_OWNER_LOCK_SUFFIX: &str = "-gui.lock";

#[cfg(unix)]
fn gui_owner_lock_is_free(directory: &std::path::Path) -> bool {
    let lock_path =
        store::sidecar_path(&store::sql_database_path(directory), GUI_OWNER_LOCK_SUFFIX);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .expect("GUI owner lock file");
    match rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock)
                .expect("release GUI owner probe");
            true
        }
        Err(rustix::io::Errno::WOULDBLOCK) => false,
        Err(error) => panic!("GUI owner probe failed: {error}"),
    }
}

async fn close_flow_store(sql: &store::SqlStore, directory: &std::path::Path) {
    #[cfg(unix)]
    assert!(!gui_owner_lock_is_free(directory));
    sql.close().await.expect("close flow store");
    #[cfg(unix)]
    assert!(gui_owner_lock_is_free(directory));
    #[cfg(not(unix))]
    let _ = directory;
}

#[test]
fn flow_subcommands_parse_without_a_repository() {
    let cases: [&[&str]; 14] = [
        &["gv", "flow", "list"],
        &["gv", "flow", "show", "flow-example"],
        &["gv", "flow", "create", "flow.yaml"],
        &["gv", "flow", "duplicate", "flow-example", "flow-copy", "Flow copy"],
        &["gv", "flow", "archive", "flow-example"],
        &["gv", "flow", "restore", "flow-example"],
        &["gv", "flow", "save-draft", "flow.yaml"],
        &["gv", "flow", "save-version", "flow-example"],
        &["gv", "flow", "parse", "flow.yaml"],
        &["gv", "flow", "render", "flow.yaml"],
        &["gv", "flow", "validate", "flow.yaml"],
        &["gv", "flow", "simulate", "flow-example"],
        &["gv", "flow", "import", "flow.yaml"],
        &["gv", "flow", "export", "flow-example"],
    ];
    let mut parsed = 0;
    for case in cases {
        let cli = Cli::try_parse_from(case.iter().copied()).expect("flow command");
        assert!(matches!(cli.command, Command::Flow { .. }));
        parsed += 1;
    }
    assert!(parsed > 0);
    assert_eq!(parsed, cases.len());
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
}

#[test]
fn flow_simulation_choices_and_version_parse() {
    let simulation = Cli::try_parse_from([
        "gv",
        "flow",
        "simulate",
        "flow-example",
        "--choice",
        "worker=failed",
    ])
    .expect("simulate command");
    assert!(matches!(simulation.command, Command::Flow {
        command: FlowCommand::Simulate { choices, .. }
    } if choices == ["worker=failed"]));
    let export = Cli::try_parse_from(["gv", "flow", "export", "flow-example", "--version", "2"])
        .expect("export command");
    assert!(matches!(
        export.command,
        Command::Flow { command: FlowCommand::Export { version: Some(2), .. } }
    ));
}

#[tokio::test]
async fn flow_validation_runs_without_opening_a_repository() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("flow.yaml");
    let yaml =
        workspace_runtime::flows::export_yaml(&workspace_runtime::flows::built_in_definition())
            .expect("built-in YAML");
    std::fs::write(&path, yaml).expect("write YAML");
    let result =
        gitvane_cli::commands::flow::run(FlowCommand::Validate { path }, &Default::default()).await;
    assert!(result.is_ok());
}

#[test]
fn flow_run_subcommands_parse_without_a_repository() {
    let cases: [&[&str]; 8] = [
        &["gv", "flow", "run", "list", "flow-example"],
        &["gv", "flow", "run", "for-run", "0123456789abcdef0123456789abcdef"],
        &["gv", "flow", "run", "start", "flow-example", "--version", "1", "--package", "{}"],
        &["gv", "flow", "run", "status", "execution-1"],
        &["gv", "flow", "run", "approve", "execution-1", "--revision", "2"],
        &["gv", "flow", "run", "reject", "execution-1", "--revision", "2"],
        &["gv", "flow", "run", "resume", "execution-1", "--revision", "2"],
        &["gv", "flow", "run", "stop", "execution-1", "--revision", "2"],
    ];
    let mut parsed = 0;
    for case in cases {
        let cli = Cli::try_parse_from(case.iter().copied()).expect("flow run command");
        assert!(matches!(cli.command, Command::Flow { command: FlowCommand::Run { .. } }));
        parsed += 1;
    }
    assert!(parsed > 0);
    assert_eq!(parsed, cases.len());
    let cli = Cli::try_parse_from([
        "gv",
        "flow",
        "run",
        "stop",
        "execution-1",
        "--revision",
        "2",
        "--json",
    ])
    .expect("flow stop JSON command");
    assert!(cli.global.json);
    assert!(matches!(
        cli.command,
        Command::Flow {
            command: FlowCommand::Run { command: FlowRunCommand::Stop { revision: 2, .. } }
        }
    ));
}

async fn seed_flow_execution(directory: &std::path::Path) -> (String, String) {
    let sql = store::open_app_sql_store(directory).expect("open flow store");
    workspace_runtime::flows::ensure_builtin(&sql).await.expect("built-in flow");
    let execution_id =
        shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let run_id = shared_types::agent_runtime::AgentRunId::generate().expect("run id").to_hex();
    let package = FlowPackage {
        repository_path: directory.to_string_lossy().into_owned(),
        title: "CLI list".to_owned(),
        brief: "List the execution".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Inspect execution".to_owned()]),
        programme_approval: None,
    };
    let mut execution = workspace_runtime::flow_execution::start(
        execution_id.clone(),
        1,
        workspace_runtime::flows::built_in_definition(),
        package,
        1,
    )
    .expect("execution fixture");
    sql.create_flow_execution(execution.clone()).await.expect("save execution");
    execution.nodes[0].agent_run_ids.push(run_id.clone());
    execution.revision = 1;
    sql.update_flow_execution(execution, 0).await.expect("associate run");
    close_flow_store(&sql, directory).await;
    drop(sql);
    (execution_id, run_id)
}

#[tokio::test]
async fn gv_flow_run_list_returns_executions_and_rejects_missing_id() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let (execution_id, _) = seed_flow_execution(directory.path()).await;
    let listed = run_flow_json(
        directory.path(),
        &["flow", "run", "list", workspace_runtime::flows::BUILTIN_FLOW_ID],
    );
    assert_eq!(listed["command"], "flow.run.list");
    assert_eq!(listed["result"].as_array().expect("flow executions").len(), 1);
    assert_eq!(listed["result"][0]["id"], execution_id);
    assert_eq!(listed["result"][0]["state"], "interrupted");
    let failed = run_flow_failure(directory.path(), &["flow", "run", "list"]);
    assert_eq!(failed["status"], "failure");
    assert_eq!(failed["code"], "validation");
}

#[tokio::test]
async fn gv_flow_run_for_run_returns_execution_or_null_and_rejects_invalid_id() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let (execution_id, run_id) = seed_flow_execution(directory.path()).await;
    let found = run_flow_json(directory.path(), &["flow", "run", "for-run", &run_id]);
    assert_eq!(found["command"], "flow.run.for-run");
    assert_eq!(found["result"]["id"], execution_id);
    assert_eq!(found["result"]["state"], "interrupted");
    let absent =
        shared_types::agent_runtime::AgentRunId::generate().expect("absent run id").to_hex();
    let missing = run_flow_json(directory.path(), &["flow", "run", "for-run", &absent]);
    assert_eq!(missing["command"], "flow.run.for-run");
    assert!(missing["result"].is_null());
    let failed = run_flow_failure(directory.path(), &["flow", "run", "for-run", "invalid-run-id"]);
    assert_eq!(failed["status"], "failure");
    assert_eq!(failed["code"], "agent_run_invalid_request");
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
        programme_approval: None,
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
async fn gv_flow_direct_execution_verbs_match_run_commands() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let package = FlowPackage {
        repository_path: repository.to_str().expect("repository path").to_owned(),
        title: "Direct execution".to_owned(),
        brief: "Check direct flow verbs".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Implement task".to_owned()]),
        programme_approval: None,
    };
    let package_json = serde_json::to_string(&package).expect("package JSON");
    std::fs::remove_dir_all(&repository).expect("remove repository");
    let started = run_flow_json(
        directory.path(),
        &[
            "flow",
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
    let started_id = started["result"]["id"].as_str().expect("execution id");
    let status = run_flow_json(directory.path(), &["flow", "status", started_id]);
    assert_eq!(status["command"], "flow.run.status");
    assert_eq!(status["result"]["id"], started_id);
    let revision = started["result"]["revision"].as_u64().expect("revision").to_string();
    let stopped =
        run_flow_json(directory.path(), &["flow", "stop", started_id, "--revision", &revision]);
    assert_eq!(stopped["command"], "flow.run.stop");
    assert_eq!(stopped["result"]["state"], "unavailable");

    let sql = store::open_app_sql_store(directory.path()).expect("open flow store");
    let approve_id =
        shared_types::agent_runtime::AgentRunId::generate().expect("approve id").to_hex();
    let reject_id =
        shared_types::agent_runtime::AgentRunId::generate().expect("reject id").to_hex();
    for id in [&approve_id, &reject_id] {
        let mut execution = workspace_runtime::flow_execution::start(
            id.to_string(),
            1,
            workspace_runtime::flows::built_in_definition(),
            package.clone(),
            1,
        )
        .expect("waiting execution");
        execution.state = FlowExecutionState::WaitingDelivery;
        sql.create_flow_execution(execution).await.expect("save waiting execution");
    }
    close_flow_store(&sql, directory.path()).await;
    drop(sql);
    let approved =
        run_flow_json(directory.path(), &["flow", "approve", &approve_id, "--revision", "0"]);
    assert_eq!(approved["command"], "flow.run.approve");
    assert_eq!(approved["result"]["state"], "unavailable");
    let rejected =
        run_flow_json(directory.path(), &["flow", "reject", &reject_id, "--revision", "0"]);
    assert_eq!(rejected["command"], "flow.run.reject");
    assert_eq!(rejected["result"]["state"], "rejected");
}

#[tokio::test]
async fn flow_run_status_human_output_names_failed_node_and_reason() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let sql = store::open_app_sql_store(directory.path()).expect("open flow store");
    workspace_runtime::flows::ensure_builtin(&sql).await.expect("built-in flow");
    let id = shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let package = FlowPackage {
        repository_path: directory.path().join("repository").to_str().expect("path").to_owned(),
        title: "Status probe".to_owned(),
        brief: "Check failure output".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        programme_approval: None,
    };
    let mut execution = workspace_runtime::flow_execution::start(
        id.clone(),
        1,
        workspace_runtime::flows::built_in_definition(),
        package,
        1,
    )
    .expect("execution");
    execution.state = FlowExecutionState::Unavailable;
    execution.current_node_id = "plan".to_owned();
    execution.events.push(FlowExecutionEvent {
        sequence: 1,
        node_id: "plan".to_owned(),
        state: FlowNodeState::Failed,
        outcome: Some("agent isolation unavailable".to_owned()),
        refusal: None,
        attempt: 1,
        at_ms: 2,
    });
    let plan = execution.nodes.iter_mut().find(|node| node.node_id == "plan").expect("plan node");
    plan.state = FlowNodeState::Failed;
    plan.attempts = 1;
    sql.create_flow_execution(execution).await.expect("save execution");
    close_flow_store(&sql, directory.path()).await;
    drop(sql);
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "run", "status", &id])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("flow status");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).expect("UTF-8 status");
    assert!(text.contains("\tplan\tagent isolation unavailable\n"), "{text}");
    assert!(!text.contains("\\t"), "{text}");

    let sql = store::open_app_sql_store(directory.path()).expect("reopen flow store");
    let completed_id = shared_types::agent_runtime::AgentRunId::generate()
        .expect("completed execution id")
        .to_hex();
    let mut completed = sql.get_flow_execution(id.clone()).await.expect("failed execution");
    completed.id = completed_id.clone();
    completed.state = FlowExecutionState::Completed;
    completed.current_node_id = "cleanup".to_owned();
    let cleanup =
        completed.nodes.iter_mut().find(|node| node.node_id == "cleanup").expect("cleanup node");
    cleanup.state = FlowNodeState::Completed;
    cleanup.attempts = 1;
    sql.create_flow_execution(completed).await.expect("save completed execution");
    let no_reason_id = shared_types::agent_runtime::AgentRunId::generate()
        .expect("execution without reason id")
        .to_hex();
    let mut no_reason = sql.get_flow_execution(id).await.expect("failed execution");
    no_reason.id = no_reason_id.clone();
    no_reason.events.last_mut().expect("failed event").outcome = None;
    let no_reason_revision = no_reason.revision;
    sql.create_flow_execution(no_reason).await.expect("save execution without reason");
    close_flow_store(&sql, directory.path()).await;
    drop(sql);
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "run", "status", &completed_id])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("completed flow status");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).expect("UTF-8 completed status");
    assert!(text.contains("\tCompleted\t"), "{text}");
    assert!(!text.contains("agent isolation unavailable"), "{text}");

    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "run", "status", &no_reason_id])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("flow status without reason");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).expect("UTF-8 status without reason");
    assert_eq!(text, format!("{no_reason_id}\tUnavailable\tr{no_reason_revision}\n"));
}

#[tokio::test]
async fn gv_flow_run_stop_cannot_complete_cleanup_for_a_missing_repository() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let sql = store::open_app_sql_store(directory.path()).expect("open flow store");
    workspace_runtime::flows::ensure_builtin(&sql).await.expect("built-in flow");
    let id = shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let package = FlowPackage {
        repository_path: directory
            .path()
            .join("missing-repository")
            .to_str()
            .expect("repository path")
            .to_owned(),
        title: "CLI execution".to_owned(),
        brief: "Implement the package".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Implement task".to_owned()]),
        programme_approval: None,
    };
    let execution = workspace_runtime::flow_execution::start(
        id.clone(),
        1,
        workspace_runtime::flows::built_in_definition(),
        package,
        1,
    )
    .expect("running execution");
    assert_eq!(execution.state, FlowExecutionState::Running);
    sql.create_flow_execution(execution).await.expect("save execution");
    close_flow_store(&sql, directory.path()).await;
    drop(sql);

    let stopped = run_flow_json(directory.path(), &["flow", "run", "stop", &id, "--revision", "0"]);
    assert_eq!(stopped["command"], "flow.run.stop");
    assert_eq!(stopped["result"]["state"], "unavailable");
    let saved = run_flow_json(directory.path(), &["flow", "run", "status", &id]);
    assert_eq!(saved["result"]["state"], "unavailable");
    let revision = saved["result"]["revision"].as_u64().expect("execution revision");
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "run", "status", &id])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("missing repository status");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).expect("UTF-8 missing repository status");
    assert_eq!(text, format!("{id}\tUnavailable\tr{revision}\n"));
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
        programme_approval: None,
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
            1,
            workspace_runtime::flows::built_in_definition(),
            package.clone(),
            1,
        )
        .expect("execution fixture");
        execution.state = state;
        sql.create_flow_execution(execution).await.expect("save execution");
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
async fn flow_show_renders_a_saved_unwired_gui_draft() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let sql = store::open_app_sql_store(directory.path()).expect("open flow store");
    workspace_runtime::flows::ensure_builtin(&sql).await.expect("built-in flow");
    let mut draft = workspace_runtime::flows::built_in_definition();
    let edge_count = draft.edges.len();
    assert!(edge_count > 0);
    let expected_edges = edge_count - 1;
    draft.edges.pop().expect("built-in connection");
    assert!(workspace_runtime::flows::validate(&draft).is_err());
    sql.save_flow_draft(draft.clone()).await.expect("save GUI draft");
    close_flow_store(&sql, directory.path()).await;
    drop(sql);

    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "show", &draft.id])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("show saved draft");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let yaml = String::from_utf8(output.stdout).expect("flow YAML");
    assert!(yaml.contains(&draft.id));
    assert_eq!(yaml.matches("outcome:").count(), expected_edges);
}
