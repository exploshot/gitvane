use std::collections::HashSet;

use shared_errors::{Error, FlowRejection};
use shared_types::flow::{FlowEdge, FlowNodeType, FlowPosition};
use workspace_runtime::flow_edit::{
    FlowChange, add_node, arrange, auto_layout, compare, connect, disconnect, move_node,
};
use workspace_runtime::flow_library;
use workspace_runtime::flows::{
    FLOW_NODE_WIDTH, FlowNodeProblem, MAX_FLOW_NODES, built_in_definition, node_problems, validate,
};

const CARD_ROOM: i32 = 100;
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

#[test]
fn connect_replaces_wiring_and_rejects_invalid_edges() {
    let mut definition = built_in_definition();
    let edges = definition.edges.len();
    connect(&mut definition, edge("review", "accepted", "cleanup")).expect("rewire");
    assert_eq!(definition.edges.len(), edges);
    assert!(definition.edges.contains(&edge("review", "accepted", "cleanup")));
    for (name, from, outcome, to, expected) in [
        ("unknown outcome", "review", "missing", "cleanup", FlowRejection::UnknownOutcome),
        ("trigger target", "review", "accepted", "package", FlowRejection::Trigger),
        ("self cycle", "review", "accepted", "review", FlowRejection::UnboundedCycle),
        ("unknown source", "ghost", "accepted", "review", FlowRejection::UnknownNode),
    ] {
        match connect(&mut definition, edge(from, outcome, to)) {
            Err(Error::Flow { reason }) => assert_eq!(reason, expected, "{name}"),
            other => panic!("{name}: expected {expected:?}, got {other:?}"),
        }
    }
    disconnect(&mut definition, "review", "accepted").expect("disconnect");
    assert_eq!(definition.edges.len(), edges - 1);
    rejects(disconnect(&mut definition, "review", "accepted"), FlowRejection::UnwiredOutcome);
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

#[test]
fn arranged_drafts_keep_every_step_visible_and_problems_name_the_step() {
    let mut definition = built_in_definition();
    assert!(node_problems(&definition).is_empty());
    for _ in 0..MAX_FLOW_NODES / 2 {
        add_node(&mut definition, FlowNodeType::AgentsRun, "Unwired", ORIGIN).expect("node");
    }
    let mut previous = None;
    while definition.nodes.len() < MAX_FLOW_NODES {
        let added =
            add_node(&mut definition, FlowNodeType::AgentsRun, "Extra", ORIGIN).expect("node");
        if let Some(previous) = previous.replace(added.clone()) {
            connect(&mut definition, edge(&previous, "completed", &added)).expect("chain");
        }
    }
    let last = previous.expect("added steps");
    auto_layout(&mut definition).expect("arranged");
    let positions: HashSet<_> =
        definition.nodes.iter().map(|node| (node.position.x, node.position.y)).collect();
    assert_eq!(positions.len(), MAX_FLOW_NODES);
    for (left, right) in
        positions.iter().flat_map(|left| positions.iter().map(move |right| (left, right)))
    {
        let apart = left == right
            || (left.0 - right.0).abs() >= FLOW_NODE_WIDTH
            || (left.1 - right.1).abs() >= CARD_ROOM;
        assert!(apart, "{left:?} overlaps {right:?}");
    }
    assert_eq!(
        node_problems(&definition).get(last.as_str()),
        Some(&FlowNodeProblem::UnwiredOutcome)
    );
    let arranged = definition.clone();
    auto_layout(&mut definition).expect("arranged again");
    assert_eq!(definition, arranged);
}

#[test]
fn a_draft_is_compared_step_by_step_and_connection_by_connection() {
    let base = built_in_definition();
    assert!(compare(&base, &base).is_empty());
    let mut draft = base.clone();
    add_node(&mut draft, FlowNodeType::AgentsReview, "Second review", ORIGIN).expect("node");
    disconnect(&mut draft, "integrate", "failed").expect("disconnect");
    draft.nodes.retain(|node| node.id != "attention");
    draft.edges.retain(|edge| edge.to != "attention");
    let changes = compare(&base, &draft);
    let cut = |from: &str, outcome: &str, to: &str| FlowChange::Disconnected {
        from: from.to_owned(),
        outcome: outcome.to_owned(),
        to: to.to_owned(),
    };
    assert_eq!(
        changes,
        [
            FlowChange::Added("Second review".to_owned()),
            FlowChange::Removed("Ask a person".to_owned()),
            cut("Try again", "exhausted", "Ask a person"),
            cut("Test and merge", "failed", "Try again"),
        ]
    );
}

#[test]
fn arranging_runs_the_usual_way_downwards_and_puts_detours_beside_it() {
    let definition = built_in_definition();
    let positions = arrange(&definition);
    assert_eq!(positions.len(), definition.nodes.len());
    let of = |id: &str| {
        let slot = definition.nodes.iter().position(|node| node.id == id).expect("step");
        positions[slot].clone()
    };
    let usual =
        ["package", "plan", "implement", "review", "harvest", "integrate", "cleanup"].map(of);
    assert!(usual.windows(2).all(|pair| pair[0].x == pair[1].x && pair[0].y < pair[1].y));
    assert!(of("repair").x > of("implement").x && of("repair").y > of("implement").y);
    assert!(of("attention").y > of("repair").y);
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
