use gitvane_gpui::model::{Flowchart, MermaidError, parse_state_diagram};

#[test]
fn state_diagram_parses_transitions_and_rejects_composites() {
    let chart = parse_state_diagram(
        "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Busy : start\n  Busy --> [*]",
    );
    assert!(chart.is_ok());
    let layout = chart.map(|chart| chart.layout());
    assert_eq!(layout.map(|layout| (layout.nodes.len(), layout.edges.len())), Ok((4, 3)));
    assert_eq!(parse_state_diagram("graph TD\nA-->B").err(), Some(MermaidError::WrongKind));
}

fn counts(chart: Result<Flowchart, MermaidError>) -> Option<(usize, usize)> {
    let layout = chart.ok()?.layout();
    Some((layout.nodes.len(), layout.edges.len()))
}

#[test]
fn state_notes_are_not_transitions() {
    let source = "stateDiagram-v2\n A --> B\n note left of A : x --> y\n note right of B\n  C --> D\n end note\n B --> A";
    assert_eq!(counts(parse_state_diagram(source)), Some((2, 2)));
}

#[test]
fn state_composites_flatten_into_the_diagram() {
    let source = "stateDiagram-v2\n [*] --> Busy\n state Busy {\n  A --> B\n }\n Busy --> [*]";
    assert_eq!(counts(parse_state_diagram(source)), Some((5, 3)));
}

#[test]
fn flowchart_supports_text_edges_and_chains() {
    let chart = Flowchart::parse("graph TD\n A -- yes --> B\n A & B --> C\n D((round))");
    assert_eq!(counts(chart), Some((4, 3)));
    let layout = Flowchart::parse("graph TD\n A -- yes --> B").map(|chart| chart.layout());
    let label = layout.ok().and_then(|layout| layout.edges[0].label.clone());
    assert_eq!(label.as_deref(), Some("yes"));
}

#[test]
fn flowchart_ignores_styling_and_flattens_subgraphs() {
    let source = "flowchart LR\n subgraph Group\n  A --> B\n end\n style A fill:#f9f\n classDef c fill:#fff\n class A,B c";
    assert_eq!(counts(Flowchart::parse(source)), Some((2, 1)));
}
