use agents::{LeaseService, SystemLeaseClock};
use shared_types::flow::{FlowExecutionState, FlowNodeType, FlowPackage};
use std::path::Path;
use std::sync::Arc;

use ngg::error::IpcErrorCode;
use ngg::ipc::dispatch::{repository_scope, require_repository_available};
use tauri::Manager;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{GrantSource, repository_identity_from_directory};

const FLOW_TEST_WORKERS: usize = 1;

fn execution_package(repository_path: String) -> FlowPackage {
    FlowPackage {
        repository_path,
        title: "GUI execution".to_owned(),
        brief: "Implement the package".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Implement task".to_owned()]),
        multiplan_approval: None,
    }
}

#[tokio::test]
async fn flow_validation_command_rejects_missing_worker() {
    let mut definition = workspace_runtime::flows::built_in_definition();
    let worker = definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("worker");
    worker.kind = FlowNodeType::AgentsPlan;
    worker.settings = Default::default();
    let result = ngg::flow_commands::validate_flow(definition).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn flow_yaml_commands_round_trip_the_built_in_definition() {
    let definition = workspace_runtime::flows::built_in_definition();
    let yaml = ngg::flow_commands::render_flow_yaml(definition.clone()).await.expect("render");
    let parsed = ngg::flow_commands::parse_flow_yaml(yaml).await.expect("parse");
    assert_eq!(parsed, definition);
}

#[test]
fn flow_commands_are_registered_in_the_ipc_builder() {
    let exported =
        ngg::specta_builder().export_str(ngg::specta_typescript_config()).expect("bindings");
    let commands: Vec<_> = exported.lines().filter(|line| line.starts_with("async ")).collect();
    assert!(commands.len() >= 14);
    let flow_commands: Vec<_> = commands
        .into_iter()
        .filter(|line| {
            [
                "listFlows",
                "getFlow",
                "createFlow",
                "duplicateFlow",
                "archiveFlow",
                "restoreFlow",
                "saveFlowDraft",
                "saveFlowVersion",
                "importFlowYaml",
                "exportFlowYaml",
                "validateFlow",
                "parseFlowYaml",
                "renderFlowYaml",
                "simulateFlow",
            ]
            .iter()
            .any(|name| line.starts_with(&format!("async {name}(")))
        })
        .collect();
    assert_eq!(flow_commands.len(), 14);
}

#[test]
fn flow_repository_preflight_classifies_missing_and_non_repository_paths() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let missing = directory.path().join("missing");
    let existing = directory.path().join("plain");
    std::fs::create_dir(&existing).expect("plain directory");
    for path in [&missing, &existing] {
        let path = path.to_str().expect("UTF-8 path");
        let error = require_repository_available(path).expect_err("unavailable repository");
        assert!(matches!(&error, shared_errors::Error::RepositoryPathUnavailable { .. }));
        assert_eq!(IpcErrorCode::RepositoryPathUnavailable, ngg::error::IpcError::from(error).code);
    }
}

#[tokio::test]
async fn ungranted_flow_repository_is_refused_by_the_command_chokepoint() {
    let directory = tempfile::tempdir().expect("temporary directory");
    git2::Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("UTF-8 path");
    require_repository_available(path).expect("available repository");
    let error = ngg::ipc::dispatch::run_repository_operation(
        path.to_owned(),
        ngg::ipc::dispatch::GitOperationKind::Read,
        || Ok(()),
    )
    .await
    .expect_err("ungranted repository");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    assert!(matches!(
        repository_scope().admit(Path::new(path)),
        Err(shared_errors::Error::RepositoryNotInSession { .. })
    ));
}

#[tokio::test]
async fn gui_flow_start_persists_vanished_repository_and_refuses_ungranted_repository() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let repository = repository.canonicalize().expect("canonical repository");
    let scope = repository_scope();
    let identity = repository_identity_from_directory(&repository).expect("repository identity");
    scope
        .grant_repository_identity(identity, &repository, GrantSource::UserDialog)
        .expect("repository grant");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let leases = Arc::new(
        LeaseService::new(FLOW_TEST_WORKERS, Arc::new(SystemLeaseClock)).expect("lease service"),
    );
    let services = Arc::new(
        RunServices::new(
            ngg::ipc::dispatch::repository_scope_handle(),
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .expect("run services"),
    );
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&store)));
    assert!(app.manage(services));
    let vanished_path = repository.to_str().expect("repository path").to_owned();
    std::fs::remove_dir_all(&repository).expect("remove repository");
    let unavailable = ngg::flow_commands::start_flow_execution_with_runtime(
        workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
        1,
        execution_package(vanished_path),
        app.state::<Arc<store::SqlStore>>(),
        app.state::<Arc<RunServices>>(),
        app.handle().clone(),
    )
    .await
    .expect("unavailable execution");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    let executions = store
        .list_flow_executions(workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned())
        .await
        .expect("stored executions");
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0], unavailable);

    let ungranted = directory.path().join("ungranted");
    git2::Repository::init(&ungranted).expect("ungranted repository");
    let error = ngg::flow_commands::start_flow_execution_with_runtime(
        workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
        1,
        execution_package(ungranted.to_str().expect("ungranted path").to_owned()),
        app.state::<Arc<store::SqlStore>>(),
        app.state::<Arc<RunServices>>(),
        app.handle().clone(),
    )
    .await
    .expect_err("ungranted repository");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    let executions = store
        .list_flow_executions(workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned())
        .await
        .expect("stored executions");
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0], unavailable);

    let mut foreign = unavailable.clone();
    foreign.package.repository_path = ungranted.to_str().expect("ungranted path").to_owned();
    assert!(matches!(
        ngg::flow_commands::require_execution_granted(&foreign),
        Err(shared_errors::Error::RepositoryNotInSession { .. })
    ));
    let visible =
        ngg::flow_commands::retain_granted_executions(vec![foreign.clone(), unavailable.clone()])
            .expect("granted executions");
    assert_eq!(visible, vec![unavailable.clone()]);
    assert!(
        ngg::flow_commands::retain_granted_executions(vec![foreign])
            .expect("no granted executions")
            .is_empty()
    );

    let stack_error = ngg::multiplan_commands::multiplan_create_from_stack(
        "Stack plan".to_owned(),
        ungranted.to_str().expect("ungranted path").to_owned(),
        "stack".to_owned(),
        app.state::<Arc<store::SqlStore>>(),
    )
    .await
    .expect_err("ungranted stack repository");
    assert_eq!(stack_error.code, IpcErrorCode::RepositoryNotInSession);
}
