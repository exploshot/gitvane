use shared_types::flow::FlowNodeType;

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
