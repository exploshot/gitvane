use std::collections::BTreeMap;

use shared_errors::{Error, FlowRejection};
use shared_types::flow::{FlowEdge, FlowNode, FlowNodeType};
use workspace_runtime::flows::{
    MAX_FLOW_AGENTS, MAX_FLOW_EDGES, MAX_FLOW_NODES, MAX_FLOW_RETRIES, MAX_FLOW_STEPS,
    MAX_FLOW_YAML_BYTES, built_in_definition, ensure_builtin, export_yaml, import_yaml,
    render_draft_yaml, simulate, validate,
};

fn assert_flow_rejection<T: std::fmt::Debug>(result: Result<T, Error>, reason: FlowRejection) {
    match result {
        Err(Error::Flow { reason: actual }) => assert_eq!(actual, reason),
        other => panic!("expected flow rejection {reason:?}, got {other:?}"),
    }
}

fn rejects(definition: &shared_types::flow::FlowDefinition, reason: FlowRejection) {
    assert_flow_rejection(validate(definition), reason);
}

#[test]
fn built_in_flow_matches_the_delivery_graph() {
    let definition = built_in_definition();
    assert_eq!(definition.nodes.len(), 9);
    assert_eq!(definition.edges.len(), 11);
    let value = serde_json::to_value(&definition).expect("serialize built-in flow");
    let nodes = value["nodes"].as_array().expect("nodes array");
    assert_eq!(nodes.len(), 9);
    let packages: Vec<_> = nodes.iter().filter(|node| node["id"] == "package").collect();
    assert_eq!(packages.len(), 1);
    assert!(packages.iter().all(|node| node.get("settings").is_none()));
    validate(&definition).expect("built-in flow is valid");
}

#[tokio::test]
async fn built_in_flow_is_seeded_once_for_gui_and_cli() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let sql = store::open_peer_sql_store(directory.path()).expect("open flow store");
    ensure_builtin(&sql).await.expect("first seed");
    ensure_builtin(&sql).await.expect("second seed");
    let rows = sql.list_flows().await.expect("list flows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, built_in_definition().id);
    assert_eq!(rows[0].latest_version, 1);
}

#[test]
fn validation_rejects_unsupported_schema_version() {
    let mut definition = built_in_definition();
    definition.version += 1;
    rejects(&definition, FlowRejection::Version);
}

#[test]
fn validation_rejects_invalid_identity() {
    let mut definition = built_in_definition();
    definition.id = "../outside".to_owned();
    rejects(&definition, FlowRejection::Identity);
}

#[test]
fn validation_rejects_control_characters_in_flow_names() {
    let mut definition = built_in_definition();
    definition.name = "Delivery\u{001b}[31m".to_owned();
    rejects(&definition, FlowRejection::Identity);
}

#[test]
fn validation_rejects_invalid_limits() {
    let mut definition = built_in_definition();
    definition.limits.max_parallel_agents = 0;
    rejects(&definition, FlowRejection::Limits);
}

#[test]
fn validation_rejects_agent_cap() {
    let mut definition = built_in_definition();
    definition.limits.max_parallel_agents = MAX_FLOW_AGENTS + 1;
    rejects(&definition, FlowRejection::Limits);
}

#[test]
fn validation_rejects_step_cap() {
    let mut definition = built_in_definition();
    definition.limits.max_steps = MAX_FLOW_STEPS + 1;
    rejects(&definition, FlowRejection::Limits);
}

#[test]
fn validation_rejects_node_count_cap() {
    let mut definition = built_in_definition();
    let source = definition.nodes[0].clone();
    definition.nodes = (0..=MAX_FLOW_NODES)
        .map(|index| {
            let mut node = source.clone();
            node.id = format!("node-{index}");
            node
        })
        .collect();
    assert_eq!(definition.nodes.len(), MAX_FLOW_NODES + 1);
    rejects(&definition, FlowRejection::Size);
}

#[test]
fn validation_rejects_edge_count_cap() {
    let mut definition = built_in_definition();
    let source = definition.edges[0].clone();
    definition.edges = vec![source; MAX_FLOW_EDGES + 1];
    assert_eq!(definition.edges.len(), MAX_FLOW_EDGES + 1);
    rejects(&definition, FlowRejection::Size);
}

#[test]
fn validation_rejects_duplicate_node_ids() {
    let mut definition = built_in_definition();
    definition.nodes[1].id = definition.nodes[0].id.clone();
    rejects(&definition, FlowRejection::NodeId);
}

#[test]
fn validation_rejects_invalid_node_position() {
    let mut definition = built_in_definition();
    definition.nodes[0].position.x = -1;
    rejects(&definition, FlowRejection::NodeShape);
}

#[test]
fn validation_rejects_unknown_settings() {
    let mut definition = built_in_definition();
    definition.nodes[0].settings.max_attempts = Some(1);
    rejects(&definition, FlowRejection::Settings);
}

#[test]
fn validation_rejects_nonisolated_workspace() {
    let mut definition = built_in_definition();
    let worker = definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("worker");
    worker.settings.workspace = Some("active".to_owned());
    rejects(&definition, FlowRejection::Settings);
}

#[test]
fn validation_rejects_retry_cap() {
    let mut definition = built_in_definition();
    let retry = definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::ControlRetry)
        .expect("retry node");
    retry.settings.max_attempts = Some(MAX_FLOW_RETRIES + 1);
    rejects(&definition, FlowRejection::Settings);
}

#[test]
fn validation_requires_exactly_one_trigger() {
    let mut definition = built_in_definition();
    definition.nodes[1].kind = FlowNodeType::PackageReceived;
    rejects(&definition, FlowRejection::Trigger);
}

#[test]
fn validation_rejects_an_incoming_trigger_edge() {
    let mut definition = built_in_definition();
    let edge = definition
        .edges
        .iter_mut()
        .find(|edge| edge.from == "repair" && edge.outcome == "exhausted")
        .expect("repair exhausted edge");
    edge.to = "package".to_owned();
    rejects(&definition, FlowRejection::Trigger);
}

#[test]
fn validation_requires_a_worker() {
    let mut definition = built_in_definition();
    let worker = definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("worker node");
    worker.kind = FlowNodeType::AgentsPlan;
    worker.settings = Default::default();
    rejects(&definition, FlowRejection::Worker);
}

#[test]
fn validation_rejects_unknown_edge_node() {
    let mut definition = built_in_definition();
    definition.edges[0].to = "missing".to_owned();
    rejects(&definition, FlowRejection::UnknownNode);
}

#[test]
fn validation_rejects_unknown_outcome() {
    let mut definition = built_in_definition();
    definition.edges[0].outcome = "unknown".to_owned();
    rejects(&definition, FlowRejection::UnknownOutcome);
}

#[test]
fn validation_rejects_duplicate_outcome() {
    let mut definition = built_in_definition();
    definition.edges.push(definition.edges[0].clone());
    rejects(&definition, FlowRejection::DuplicateOutcome);
}

#[test]
fn validation_requires_every_outcome_wired() {
    let mut definition = built_in_definition();
    definition.edges.retain(|edge| !(edge.from == "implement" && edge.outcome == "failed"));
    assert_eq!(definition.edges.len(), 10);
    rejects(&definition, FlowRejection::UnwiredOutcome);
}

#[test]
fn validation_rejects_unreachable_node() {
    let mut definition = built_in_definition();
    definition.nodes.push(FlowNode {
        id: "orphan".to_owned(),
        kind: FlowNodeType::ControlAttention,
        label: "Orphan".to_owned(),
        position: shared_types::flow::FlowPosition { x: 10, y: 10 },
        settings: Default::default(),
    });
    assert_eq!(definition.nodes.len(), 10);
    rejects(&definition, FlowRejection::Unreachable);
}

#[test]
fn validation_rejects_cycle_without_retry() {
    let mut definition = built_in_definition();
    let cleanup = definition.nodes.iter_mut().find(|node| node.id == "cleanup").expect("cleanup");
    cleanup.kind = FlowNodeType::AgentsPlan;
    definition.edges.push(FlowEdge {
        from: "cleanup".to_owned(),
        outcome: "completed".to_owned(),
        to: "harvest".to_owned(),
    });
    assert_eq!(definition.edges.len(), 12);
    rejects(&definition, FlowRejection::UnboundedCycle);
}

#[test]
fn validation_rejects_exhausted_retry_cycle() {
    let mut definition = built_in_definition();
    let exhausted = definition
        .edges
        .iter_mut()
        .find(|edge| edge.from == "repair" && edge.outcome == "exhausted")
        .expect("repair exhausted edge");
    exhausted.to = "repair".to_owned();
    rejects(&definition, FlowRejection::UnboundedCycle);
}

#[test]
fn yaml_round_trip_preserves_definition() {
    let original = built_in_definition();
    let yaml = export_yaml(&original).expect("export");
    let imported = import_yaml(&yaml).expect("import");
    assert_eq!(imported, original);
}

#[test]
fn yaml_rejects_unknown_settings() {
    let yaml = export_yaml(&built_in_definition()).expect("export");
    let altered = yaml.replace("max_attempts: 2", "max_attempts: 2\n    command: injected");
    assert_ne!(altered, yaml);
    assert_flow_rejection(import_yaml(&altered), FlowRejection::Yaml);
}

#[test]
fn yaml_rejects_size_cap() {
    let oversized = " ".repeat(MAX_FLOW_YAML_BYTES + 1);
    assert_flow_rejection(import_yaml(&oversized), FlowRejection::Yaml);
}

#[test]
fn draft_yaml_rejects_excess_nodes_before_rendering() {
    let mut definition = built_in_definition();
    let source = definition.nodes[0].clone();
    definition.nodes = vec![source; MAX_FLOW_NODES + 1];
    assert_eq!(definition.nodes.len(), MAX_FLOW_NODES + 1);
    assert_flow_rejection(render_draft_yaml(&definition), FlowRejection::Size);
}

#[test]
fn simulation_follows_success_path_without_workers() {
    let simulation = simulate(&built_in_definition(), BTreeMap::new()).expect("simulation");
    assert_eq!(simulation.events.len(), 7);
    let nodes: Vec<_> = simulation.events.iter().map(|event| event.node_id.as_str()).collect();
    assert_eq!(
        nodes,
        ["package", "plan", "implement", "review", "harvest", "integrate", "cleanup"]
    );
}

#[test]
fn simulation_retries_then_exhausts_to_attention() {
    let choices = BTreeMap::from([("implement".to_owned(), "failed".to_owned())]);
    let simulation = simulate(&built_in_definition(), choices).expect("simulation");
    assert_eq!(simulation.events.len(), 9);
    let nodes: Vec<_> = simulation.events.iter().map(|event| event.node_id.as_str()).collect();
    assert_eq!(
        nodes,
        [
            "package",
            "plan",
            "implement",
            "repair",
            "implement",
            "repair",
            "implement",
            "repair",
            "attention"
        ]
    );
    let attempts: Vec<_> = simulation
        .events
        .iter()
        .filter(|event| event.node_id == "repair")
        .map(|event| (event.attempt, event.outcome.as_deref()))
        .collect();
    assert_eq!(attempts.len(), 3);
    assert_eq!(attempts, [(1, Some("retry")), (2, Some("retry")), (3, Some("exhausted"))]);
}

#[test]
fn simulation_rejects_unknown_choice() {
    let choices = BTreeMap::from([("implement".to_owned(), "unknown".to_owned())]);
    assert_flow_rejection(
        simulate(&built_in_definition(), choices),
        FlowRejection::SimulationChoice,
    );
}

#[test]
fn simulation_honors_the_step_limit() {
    let mut definition = built_in_definition();
    definition.limits.max_steps = 1;
    assert_flow_rejection(simulate(&definition, BTreeMap::new()), FlowRejection::SimulationLimit);
}
