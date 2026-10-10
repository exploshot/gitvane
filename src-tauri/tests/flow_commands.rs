use shared_types::flow::FlowNodeType;
use std::path::Path;

use ngg::error::IpcErrorCode;
use ngg::ipc::dispatch::{repository_scope, require_repository_available};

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
