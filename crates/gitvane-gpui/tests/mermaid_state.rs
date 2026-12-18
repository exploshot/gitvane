use gitvane_gpui::model::{MermaidError, parse_state_diagram};

#[test]
fn state_diagram_parses_transitions_and_rejects_composites() {
    let chart = parse_state_diagram(
        "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Busy : start\n  Busy --> [*]",
    );
    assert!(chart.is_ok());
    let layout = chart.map(|chart| chart.layout());
    assert_eq!(layout.map(|layout| (layout.nodes.len(), layout.edges.len())), Ok((4, 3)));
    let composite = parse_state_diagram("stateDiagram-v2\n  state Busy {\n  A --> B\n  }");
    assert_eq!(composite.err(), Some(MermaidError::Unsupported));
    assert_eq!(parse_state_diagram("graph TD\nA-->B").err(), Some(MermaidError::WrongKind));
}
