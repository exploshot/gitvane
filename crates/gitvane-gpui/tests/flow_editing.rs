use std::path::PathBuf;

use gitvane_gpui::model::{
    FlowAction, FlowField, FlowLibraryModel, FlowListing, Rect, RepositoryChoice, RunField,
    place_labels,
};
use shared_types::IsolationClass;
use shared_types::flow::{FlowNodeType, FlowRecord, FlowSummary, FlowVersion};
use workspace_runtime::agent_runs::IsolationPreflight;
use workspace_runtime::flow_spending::FlowSpending;
use workspace_runtime::flows;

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
    let selected =
        model.apply(FlowListing { opened, summaries: Vec::new(), steps: Default::default() });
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
    let spending = FlowSpending::default();
    let refused = IsolationPreflight { backend: None, refusal: None, spending };
    model.apply_preflight(&path, refused);
    assert!(!model.can_start() && model.needs_guest());
    let backend = Some(IsolationClass::MicroVm);
    model.apply_preflight(&path, IsolationPreflight { backend, ..refused });
    assert!(model.can_start() && !model.needs_guest());
}

#[test]
fn an_edge_label_stays_at_its_own_line_or_is_left_out() {
    let card = |x: f32, y: f32, width: f32| Rect::new(x, y, width, 100.0);
    let port = |x: f32, width: f32| Rect::new(x, 292.0, width, 16.0);
    let place = |end: f32, width: f32, ports: [Rect; 2]| {
        let route = [(100.0, 300.0), (end, 300.0)];
        let cards = [card(0.0, 250.0, 100.0), card(end, 250.0, 100.0), card(0.0, 100.0, 224.0)];
        let obstacles: Vec<Rect> = cards.iter().copied().chain(ports).collect();
        place_labels(&[(&route[..], width, true)], &obstacles, &cards, &[], 16.0, true)
    };
    let crowded = place(124.0, 60.0, [port(96.0, 8.0), port(120.0, 8.0)]);
    assert_eq!(crowded, vec![None]);
    let covered = place(200.0, 80.0, [port(96.0, 40.0), port(164.0, 40.0)]);
    assert_eq!(covered, vec![Some((150.0, 300.0))]);
}
