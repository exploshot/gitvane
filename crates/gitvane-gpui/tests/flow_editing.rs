use gitvane_gpui::model::{FlowAction, FlowField, FlowLibraryModel};
use shared_types::flow::{FlowNodeType, FlowRecord, FlowSummary, FlowVersion};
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
