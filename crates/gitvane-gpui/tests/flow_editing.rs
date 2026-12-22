use std::path::PathBuf;

use gitvane_gpui::model::{
    FlowAction, FlowField, FlowLibraryModel, FlowListing, FlowTab, RepositoryChoice, RunField,
};
use shared_types::IsolationClass;
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNodeType, FlowPackage, FlowRecord, FlowSummary,
    FlowVersion,
};
use workspace_runtime::agent_runs::IsolationPreflight;
use workspace_runtime::flows;

const GRID: i32 = 16;

fn model() -> FlowLibraryModel {
    let draft = flows::built_in_definition();
    let mut model = FlowLibraryModel::default();
    model.select(draft.id.clone());
    model
        .set_record(FlowRecord {
            summary: FlowSummary {
                id: draft.id.clone(),
                name: draft.name.clone(),
                archived: false,
                latest_version: 1,
            },
            versions: vec![FlowVersion { number: 1, definition: draft.clone() }],
            draft,
            simulations: Vec::new(),
        })
        .expect("record");
    model
}

fn step_count(model: &FlowLibraryModel) -> usize {
    model.working().expect("definition").nodes.len()
}

#[test]
fn undo_and_redo_walk_the_edits_and_clear_the_dirty_state() {
    let mut model = model();
    let saved = step_count(&model);
    model.add_node(FlowNodeType::ControlAttention, (0.0, 0.0)).expect("add");
    model.undo().expect("undo");
    assert_eq!(step_count(&model), saved);
    assert!(!model.dirty());
    model.redo().expect("redo");
    assert_eq!(step_count(&model), saved + 1);
    assert!(model.dirty());
}

#[test]
fn placed_and_pasted_steps_sit_on_the_grid_and_apart() {
    let mut model = model();
    let saved = step_count(&model);
    model.add_node(FlowNodeType::ControlAttention, (301.0, 207.0)).expect("add");
    model.copy_step();
    model.paste_step().expect("first paste");
    model.paste_step().expect("second paste");
    let nodes = &model.working().expect("definition").nodes;
    let added = &nodes[saved..];
    assert_eq!(added.len(), 3);
    assert!(added.iter().all(|node| node.position.x % GRID == 0 && node.position.y % GRID == 0));
    assert!(added.windows(2).all(|pair| pair[0].position != pair[1].position));
}

#[test]
fn yaml_of_another_flow_is_refused() {
    let mut model = model();
    model.toggle_yaml().expect("yaml");
    let id = model.working().expect("definition").id.clone();
    let foreign = model.text(FlowField::Yaml).replacen(&id, "another-flow", 1);
    model.set_text(FlowField::Yaml, foreign);
    assert!(model.apply_yaml().is_err());
    assert!(!model.dirty());
}

#[test]
fn copying_a_version_replaces_the_draft_and_can_be_undone() {
    let mut model = model();
    let saved = step_count(&model);
    model.add_node(FlowNodeType::ControlAttention, (0.0, 0.0)).expect("add");
    model.copy_version(1).expect("copy");
    assert_eq!(step_count(&model), saved);
    model.undo().expect("undo");
    assert_eq!(step_count(&model), saved + 1);
}

#[test]
fn typed_yaml_holds_every_action_that_would_replace_it() {
    let mut model = model();
    model.toggle_yaml().expect("yaml");
    let replacing = [
        FlowAction::Undo,
        FlowAction::ToggleYaml,
        FlowAction::ViewVersionYaml(1),
        FlowAction::Open("another-flow".to_owned()),
    ];
    assert!(!replacing.iter().any(|action| model.holds_yaml(action)));
    model.set_text(FlowField::Yaml, "typed".to_owned());
    assert!(replacing.iter().all(|action| model.holds_yaml(action)));
    assert!(!model.holds_yaml(&FlowAction::ApplyYaml));
    assert_eq!(model.text(FlowField::Yaml), "typed");
}

#[test]
fn a_flow_created_in_flight_keeps_the_yaml_typed_before_it_lands() {
    let mut model = model();
    model.toggle_yaml().expect("yaml");
    model.set_text(FlowField::Yaml, "typed".to_owned());
    let opened = Some("another-flow".to_owned());
    let selected = model.apply(FlowListing { opened, summaries: Vec::new() });
    assert_ne!(selected.as_deref(), Some("another-flow"));
    assert_eq!(model.text(FlowField::Yaml), "typed");
}

#[test]
fn a_run_cannot_start_until_isolation_is_ready() {
    let mut model = model();
    let path = PathBuf::from("/repository");
    let choice = RepositoryChoice { path: path.clone(), label: "repository".to_owned() };
    model.set_repositories(vec![choice], None);
    model.open_run().expect("open");
    model.set_text(FlowField::Run(RunField::Title), "title".to_owned());
    model.set_text(FlowField::Run(RunField::TargetBranch), "main".to_owned());
    assert!(!model.can_start());
    assert!(model.preflight_request().is_some());
    let backend = Some(IsolationClass::OsSandbox);
    let refused = IsolationPreflight { backend, refusal: None, sandbox_opt_in: false };
    model.apply_preflight(&path, refused);
    assert!(!model.can_start());
    model.apply_preflight(&path, IsolationPreflight { sandbox_opt_in: true, ..refused });
    assert!(model.can_start());
}

#[test]
fn the_run_canvas_shows_the_pinned_definition_read_only() {
    let mut model = model();
    let pinned = flows::built_in_definition();
    let node = pinned.nodes.first().expect("node").id.clone();
    model.add_node(FlowNodeType::ControlAttention, (0.0, 0.0)).expect("edit");
    model.show_started(FlowExecution {
        id: "run".to_owned(),
        flow_id: pinned.id.clone(),
        version: 1,
        definition: pinned.clone(),
        package: FlowPackage {
            repository_path: "/repository".to_owned(),
            title: "title".to_owned(),
            brief: String::new(),
            target_branch: "main".to_owned(),
            plan: None,
            multiplan_approval: None,
        },
        multiplan_build_local_pr_id: None,
        plan: Vec::new(),
        state: FlowExecutionState::Running,
        current_node_id: node.clone(),
        revision: 1,
        nodes: Vec::new(),
        events: Vec::new(),
        created_at_ms: 0,
        updated_at_ms: 0,
    });
    model.select_step(node.clone());
    let canvas = model.canvas().expect("canvas");
    assert!(canvas.read_only);
    assert_eq!(canvas.definition, &pinned);
    assert_eq!(model.canvas_step(), Some(node.as_str()));
    assert_eq!(model.step_slot(), Some(0));
}

#[test]
fn a_simulation_follows_the_chosen_outcome_and_steps_through_the_path() {
    let mut model = model();
    model.select_tab(FlowTab::Simulate);
    model.run_simulation().expect("default path");
    let definition = model.working().expect("definition").clone();
    let default_path = model.simulation().result(&definition).expect("result").events.clone();
    let branch = model.simulation().choices(&definition).into_iter().find_map(|choice| {
        let other = choice.outcomes.iter().find(|outcome| **outcome != choice.chosen)?;
        Some((choice.node.id.clone(), *other))
    });
    let (node, outcome) = branch.expect("branching node");
    model.choose_outcome(node.clone(), outcome);
    assert!(model.simulation().result(&definition).is_none());
    model.run_simulation().expect("chosen path");
    let canvas = model.canvas().expect("canvas");
    assert!(canvas.read_only);
    let events = &canvas.simulation.expect("simulation").events;
    assert_ne!(*events, default_path);
    let second = events.get(1).expect("second step").node_id.clone();
    model.show_simulation_step(1);
    assert_eq!(model.canvas_step(), Some(second.as_str()));
}
