use diesel::{RunQueryDsl, sql_query};
use shared_errors::{Error, FlowRejection};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNode, FlowNodeSettings, FlowNodeType, FlowPosition,
    FlowSimulation, FlowSimulationEvent,
};
use store::{
    create_flow, get_flow, record_flow_simulation, save_flow_draft, save_flow_version,
    set_flow_archived,
};

use crate::sql_support::{open_in, scratch};

fn definition() -> FlowDefinition {
    FlowDefinition {
        version: 1,
        id: "flow-example".to_owned(),
        name: "Example".to_owned(),
        limits: FlowLimits { max_parallel_agents: 2, max_steps: 20 },
        nodes: vec![
            FlowNode {
                id: "start".to_owned(),
                kind: FlowNodeType::PackageReceived,
                label: "Start".to_owned(),
                position: FlowPosition { x: 0, y: 0 },
                settings: FlowNodeSettings::default(),
            },
            FlowNode {
                id: "worker".to_owned(),
                kind: FlowNodeType::AgentsRun,
                label: "Worker".to_owned(),
                position: FlowPosition { x: 200, y: 0 },
                settings: FlowNodeSettings {
                    role: Some("Implement".to_owned()),
                    provider: Some("auto".to_owned()),
                    concurrency: Some(1),
                    workspace: Some("isolated".to_owned()),
                    max_attempts: None,
                },
            },
            FlowNode {
                id: "done".to_owned(),
                kind: FlowNodeType::DeliveryCleanup,
                label: "Done".to_owned(),
                position: FlowPosition { x: 400, y: 0 },
                settings: FlowNodeSettings::default(),
            },
        ],
        edges: vec![
            FlowEdge {
                from: "start".to_owned(),
                outcome: "received".to_owned(),
                to: "worker".to_owned(),
            },
            FlowEdge {
                from: "worker".to_owned(),
                outcome: "completed".to_owned(),
                to: "done".to_owned(),
            },
            FlowEdge {
                from: "worker".to_owned(),
                outcome: "failed".to_owned(),
                to: "done".to_owned(),
            },
        ],
    }
}

#[test]
fn saved_versions_remain_immutable_when_the_draft_changes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first = definition();
    create_flow(&mut connection, &first).expect("create");
    let version_one =
        save_flow_version(&mut connection, &first.id, |_| Ok(())).expect("save first version");
    assert_eq!(version_one.number, 1);
    let overwritten = sql_query("UPDATE flow_versions SET definition_json = '{}' WHERE flow_id = 'flow-example' AND number = 1")
        .execute(&mut connection);
    assert!(overwritten.is_err());

    let mut revised = first.clone();
    revised.name = "Revised".to_owned();
    revised.nodes[1].label = "Different worker".to_owned();
    save_flow_draft(&mut connection, &revised).expect("save draft");
    let version_two =
        save_flow_version(&mut connection, &first.id, |_| Ok(())).expect("save second version");
    assert_eq!(version_two.number, 2);

    let record = get_flow(&mut connection, &first.id).expect("read");
    assert_eq!(record.versions.len(), 2);
    assert_eq!(record.versions[0].definition, first);
    assert_eq!(record.versions[1].definition, revised);
    assert_eq!(record.draft, revised);
}

#[test]
fn archive_restore_preserves_versions_and_simulations() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let flow = definition();
    create_flow(&mut connection, &flow).expect("create");
    save_flow_version(&mut connection, &flow.id, |_| Ok(())).expect("save version");
    let simulation = FlowSimulation {
        definition: flow.clone(),
        choices: Default::default(),
        events: vec![FlowSimulationEvent {
            node_id: "start".to_owned(),
            outcome: Some("received".to_owned()),
            attempt: 0,
        }],
    };
    record_flow_simulation(&mut connection, &flow.id, &simulation).expect("record simulation");

    let archived = set_flow_archived(&mut connection, &flow.id, true).expect("archive");
    assert!(archived.archived);
    let restored = set_flow_archived(&mut connection, &flow.id, false).expect("restore");
    assert!(!restored.archived);
    let record = get_flow(&mut connection, &flow.id).expect("read");
    assert_eq!(record.versions.len(), 1);
    assert_eq!(record.simulations.len(), 1);
    assert_eq!(record.simulations[0], simulation);
}

#[test]
fn version_save_validates_the_draft_inside_its_transaction() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let flow = definition();
    create_flow(&mut connection, &flow).expect("create");
    save_flow_version(&mut connection, &flow.id, |_| Ok(())).expect("save initial version");

    let mut invalid = flow.clone();
    invalid.nodes[1].settings.role = None;
    save_flow_draft(&mut connection, &invalid).expect("save invalid draft");

    let result = save_flow_version(&mut connection, &flow.id, |draft| {
        if draft.nodes[1].settings.role.is_none() {
            Err(Error::Flow { reason: FlowRejection::Settings })
        } else {
            Ok(())
        }
    });
    assert!(result.is_err());

    let record = get_flow(&mut connection, &flow.id).expect("read flow");
    assert_eq!(record.versions.len(), 1);
    assert_eq!(record.versions[0].definition, flow);
}
