use shared_errors::{Error, FlowRejection};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNodeSettings, FlowNodeType, FlowPosition,
};
use workspace_runtime::flow_edit::{
    NEW_NODE_CONCURRENCY, add_node, connect, disconnect, move_node, remove_node, set_label,
    set_limits, set_settings,
};
use workspace_runtime::flow_library;
use workspace_runtime::flows::{
    MAX_FLOW_NODES, MAX_FLOW_POSITION, built_in_definition, default_settings, validate,
};

const ORIGIN: FlowPosition = FlowPosition { x: 0, y: 0 };

fn rejects<T: std::fmt::Debug>(result: Result<T, Error>, reason: FlowRejection) {
    match result {
        Err(Error::Flow { reason: actual }) => assert_eq!(actual, reason),
        other => panic!("expected flow rejection {reason:?}, got {other:?}"),
    }
}

fn edge(from: &str, outcome: &str, to: &str) -> FlowEdge {
    FlowEdge { from: from.to_owned(), outcome: outcome.to_owned(), to: to.to_owned() }
}

fn incident(definition: &FlowDefinition, id: &str) -> usize {
    definition.edges.iter().filter(|edge| edge.from == id || edge.to == id).count()
}

#[test]
fn add_node_assigns_unique_ids_and_default_settings() {
    let mut definition = built_in_definition();
    let before = definition.nodes.len();
    let first =
        add_node(&mut definition, FlowNodeType::AgentsRun, "Run more", ORIGIN).expect("first node");
    let second = add_node(&mut definition, FlowNodeType::AgentsRun, "Run again", ORIGIN)
        .expect("second node");
    assert_eq!(definition.nodes.len(), before + 2);
    assert_ne!(first, second);
    let added = definition.nodes.iter().find(|node| node.id == first).expect("added node");
    assert_eq!(added.settings, default_settings(FlowNodeType::AgentsRun, NEW_NODE_CONCURRENCY));
}

#[test]
fn add_node_rejects_invalid_input_and_limits() {
    let mut definition = built_in_definition();
    rejects(
        add_node(&mut definition, FlowNodeType::PackageReceived, "Again", ORIGIN),
        FlowRejection::Trigger,
    );
    rejects(
        add_node(&mut definition, FlowNodeType::AgentsPlan, " ", ORIGIN),
        FlowRejection::NodeShape,
    );
    let outside = FlowPosition { x: MAX_FLOW_POSITION + 1, y: 0 };
    rejects(
        add_node(&mut definition, FlowNodeType::AgentsPlan, "Plan", outside),
        FlowRejection::NodeShape,
    );
    while definition.nodes.len() < MAX_FLOW_NODES {
        add_node(&mut definition, FlowNodeType::AgentsPlan, "Plan", ORIGIN)
            .expect("node below limit");
    }
    assert_eq!(definition.nodes.len(), MAX_FLOW_NODES);
    rejects(
        add_node(&mut definition, FlowNodeType::AgentsPlan, "Plan", ORIGIN),
        FlowRejection::Size,
    );
}

#[test]
fn remove_node_drops_incident_edges() {
    let mut definition = built_in_definition();
    let wired = incident(&definition, "repair");
    assert!(wired >= 4);
    let edges = definition.edges.len();
    remove_node(&mut definition, "repair").expect("remove node");
    assert_eq!(incident(&definition, "repair"), 0);
    assert_eq!(definition.edges.len(), edges - wired);
    rejects(remove_node(&mut definition, "repair"), FlowRejection::UnknownNode);
}

#[test]
fn connect_replaces_wiring_and_rejects_invalid_edges() {
    let mut definition = built_in_definition();
    let edges = definition.edges.len();
    connect(&mut definition, edge("review", "accepted", "cleanup")).expect("rewire");
    assert_eq!(definition.edges.len(), edges);
    assert!(definition.edges.contains(&edge("review", "accepted", "cleanup")));
    rejects(
        connect(&mut definition, edge("review", "missing", "cleanup")),
        FlowRejection::UnknownOutcome,
    );
    rejects(
        connect(&mut definition, edge("review", "accepted", "package")),
        FlowRejection::Trigger,
    );
    rejects(
        connect(&mut definition, edge("review", "accepted", "review")),
        FlowRejection::UnboundedCycle,
    );
    rejects(
        connect(&mut definition, edge("ghost", "accepted", "review")),
        FlowRejection::UnknownNode,
    );
    disconnect(&mut definition, "review", "accepted").expect("disconnect");
    assert_eq!(definition.edges.len(), edges - 1);
    rejects(disconnect(&mut definition, "review", "accepted"), FlowRejection::UnwiredOutcome);
}

#[test]
fn node_properties_are_validated_before_they_change() {
    let mut definition = built_in_definition();
    move_node(&mut definition, "plan", FlowPosition { x: 10, y: 20 }).expect("move");
    rejects(
        move_node(&mut definition, "plan", FlowPosition { x: -1, y: 0 }),
        FlowRejection::NodeShape,
    );
    set_label(&mut definition, "plan", "Plan work").expect("label");
    rejects(set_label(&mut definition, "plan", "\u{7}"), FlowRejection::NodeShape);
    let invalid =
        FlowNodeSettings { concurrency: Some(0), ..default_settings(FlowNodeType::AgentsRun, 1) };
    rejects(set_settings(&mut definition, "implement", invalid), FlowRejection::Settings);
    let valid =
        FlowNodeSettings { concurrency: Some(2), ..default_settings(FlowNodeType::AgentsRun, 1) };
    set_settings(&mut definition, "implement", valid.clone()).expect("settings");
    rejects(
        set_limits(&mut definition, FlowLimits { max_parallel_agents: 0, max_steps: 10 }),
        FlowRejection::Limits,
    );
    rejects(
        set_limits(&mut definition, FlowLimits { max_parallel_agents: 1, max_steps: 10 }),
        FlowRejection::Limits,
    );
    let plan = definition.nodes.iter().find(|node| node.id == "plan").expect("plan node");
    assert_eq!(plan.position, FlowPosition { x: 10, y: 20 });
    assert_eq!(plan.label, "Plan work");
    let implement = definition.nodes.iter().find(|node| node.id == "implement").expect("implement");
    assert_eq!(implement.settings, valid);
    validate(&definition).expect("edited definition stays valid");
}

#[test]
fn edit_sequence_produces_a_valid_flow() {
    let mut definition = built_in_definition();
    let run =
        add_node(&mut definition, FlowNodeType::AgentsRun, "Second run", ORIGIN).expect("node");
    rejects(validate(&definition), FlowRejection::UnwiredOutcome);
    connect(&mut definition, edge(&run, "completed", "review")).expect("completed");
    connect(&mut definition, edge(&run, "failed", "repair")).expect("failed");
    connect(&mut definition, edge("plan", "completed", &run)).expect("entry");
    validate(&definition).expect("valid edited flow");
}

#[tokio::test]
async fn library_saves_validated_drafts_and_versions() {
    let directory = tempfile::tempdir().expect("flow store directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let mut definition = built_in_definition();
    definition.id = "edited-flow".to_owned();
    store.create_flow(definition.clone()).await.expect("create");
    let mut broken = definition.clone();
    broken.name = String::new();
    rejects(flow_library::save_draft(&store, broken).await, FlowRejection::Identity);
    move_node(&mut definition, "plan", FlowPosition { x: 5, y: 5 }).expect("move");
    let record = flow_library::save_draft(&store, definition.clone()).await.expect("save draft");
    assert_eq!(record.draft, definition);
    let version = flow_library::save_version(&store, definition.id.clone()).await.expect("version");
    assert_eq!(version.definition, definition);
    let loaded = flow_library::get(&store, definition.id).await.expect("get");
    assert_eq!(loaded.versions.len(), 1);
}
