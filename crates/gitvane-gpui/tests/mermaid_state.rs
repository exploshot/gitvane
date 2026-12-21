use gitvane_gpui::copy;
use gitvane_gpui::model::{
    DiagramLayout, Flowchart, MermaidError, SequenceDiagram, class_layout, gantt_layout,
    parse_state_diagram, pie_layout,
};
use gitvane_gpui::theme;

#[test]
fn state_diagram_parses_transitions_and_rejects_composites() {
    let chart = parse_state_diagram(
        "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Busy : start\n  Busy --> [*]",
    );
    assert!(chart.is_ok());
    let layout = chart.map(|chart| chart.layout());
    assert_eq!(
        layout.map(|layout| (
            layout.nodes.len(),
            layout.edges.iter().filter(|edge| edge.arrow).count()
        )),
        Ok((4, 3))
    );
    assert_eq!(parse_state_diagram("graph TD\nA-->B").err(), Some(MermaidError::WrongKind));
}

fn counts(chart: Result<Flowchart, MermaidError>) -> Option<(usize, usize)> {
    let layout = chart.ok()?.layout();
    Some((layout.nodes.len(), layout.edges.iter().filter(|edge| edge.arrow).count()))
}

#[test]
fn state_notes_are_not_transitions() {
    let source = "stateDiagram-v2\n A --> B\n note left of A : x --> y\n note right of B\n  C --> D\n end note\n B --> A";
    assert_eq!(counts(parse_state_diagram(source)), Some((2, 2)));
}

#[test]
fn state_description_containing_an_arrow_is_not_a_transition() {
    let source = "stateDiagram-v2\n A --> B\n B : waits --> done\n B --> A : back --> again";
    let layout = parse_state_diagram(source).map(|chart| chart.layout());
    let population =
        layout.as_ref().map(|layout| layout.edges.iter().filter(|edge| edge.arrow).count());
    assert_eq!(population, Ok(2));
    let labels =
        layout.map(|layout| layout.nodes.iter().map(|n| n.label.clone()).collect::<Vec<_>>());
    assert_eq!(labels, Ok(vec!["A".to_owned(), "waits --> done".to_owned()]));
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
fn flowchart_hexagon_node_keeps_its_label() {
    let layout = Flowchart::parse("graph TD\n A{{x}} --> B").map(|chart| chart.layout());
    let labels =
        layout.map(|layout| layout.nodes.iter().map(|n| n.label.clone()).collect::<Vec<_>>());
    assert!(labels.as_ref().is_ok_and(|labels| !labels.is_empty()));
    assert_eq!(labels.map(|labels| labels.first().cloned()), Ok(Some("x".to_owned())));
}

#[test]
fn flowchart_trapezoid_closers_pair_by_first_position() {
    let chart = Flowchart::parse("graph TD\n A[/a\\] --> B[/c/]");
    assert_eq!(counts(chart), Some((2, 1)));
    let layout = Flowchart::parse("graph TD\n A[/a\\] --> B[/c/]").map(|chart| chart.layout());
    let labels =
        layout.map(|layout| layout.nodes.iter().map(|n| n.label.clone()).collect::<Vec<_>>());
    assert_eq!(labels, Ok(vec!["a".to_owned(), "c".to_owned()]));
}

#[test]
fn flowchart_ignores_styling_and_flattens_subgraphs() {
    let source = "flowchart LR\n subgraph Group\n  A --> B\n end\n style A fill:#f9f\n classDef c fill:#fff\n class A,B c";
    assert_eq!(counts(Flowchart::parse(source)), Some((2, 1)));
}

fn sequence(source: &str) -> Result<DiagramLayout, MermaidError> {
    SequenceDiagram::parse(source)?.layout()
}

#[test]
fn sequence_frames_and_activations_draw_bars_and_borders() {
    let source = "sequenceDiagram\n A->>+B: hi\n loop every\n B-->>-A: ok\n end";
    let layout = sequence(source);
    assert_eq!(layout.as_ref().map(|layout| layout.nodes.len()), Ok(5));
    let plain = sequence("sequenceDiagram\n A->>B: hi\n B-->>A: ok");
    let drawn = |layout: Result<DiagramLayout, MermaidError>| layout.map(|l| l.strokes.len()).ok();
    assert!(drawn(layout) > drawn(plain));
    let alt = sequence("sequenceDiagram\n alt a\n A->>B: m\n else b\n B->>A: n\n end");
    assert_eq!(alt.map(|layout| layout.labels.len()), Ok(4));
}

#[test]
fn sequence_autonumber_overflow_is_an_error() {
    let source = format!("sequenceDiagram\n autonumber {} 1\n A->>B: x", usize::MAX);
    assert!(sequence(&source).is_ok());
    let overflow = format!("{source}\n B->>A: y");
    assert_eq!(sequence(&overflow).err(), Some(MermaidError::Unsupported));
}

#[test]
fn sequence_self_message_draws_a_loop_back_arrow() {
    let layout = sequence("sequenceDiagram\n A->>A: x");
    let strokes = layout.as_ref().map(|layout| layout.strokes.clone()).unwrap_or_default();
    let lifeline = strokes.iter().map(|stroke| stroke.0.0.min(stroke.1.0)).fold(f32::MAX, f32::min);
    let loop_back = strokes.iter().filter(|s| s.0.0.max(s.1.0) > lifeline).count();
    assert!(strokes.len() > loop_back);
    assert_eq!(loop_back, 3);
    assert_eq!(layout.as_ref().map(|layout| layout.arrows.len()), Ok(1));
    assert_eq!(layout.map(|layout| layout.labels.len()), Ok(1));
}

#[test]
fn sequence_destroy_allows_one_final_message_only() {
    let farewell = "sequenceDiagram\n participant Alice\n create participant Bob\n Alice->>Bob: hi\n destroy Bob\n Bob->>Alice: bye";
    assert!(sequence(farewell).is_ok());
    let extra = format!("{farewell}\n Alice->>Bob: again");
    assert_eq!(sequence(&extra).err(), Some(MermaidError::Unsupported));
    let twice = format!("{farewell}\n Bob->>Alice: more");
    assert_eq!(sequence(&twice).err(), Some(MermaidError::Unsupported));
    let later = "sequenceDiagram\n participant Alice\n create participant Bob\n Alice->>Bob: hi\n destroy Bob\n Alice->>Alice: x\n Bob->>Alice: bye";
    let later = sequence(later);
    let mark_y = |layout: &DiagramLayout| {
        layout
            .nodes
            .iter()
            .find(|node| node.label == copy::DIAGRAM_DESTROY_MARK)
            .map(|n| n.center.1)
    };
    let farewell_y = |layout: &DiagramLayout| layout.arrows.last().map(|arrow| arrow.1.1);
    let later_layout = later.as_ref().ok();
    assert!(later_layout.is_some());
    assert_eq!(later_layout.and_then(mark_y), later_layout.and_then(farewell_y));
    let self_loop_y = later_layout.and_then(|layout| layout.arrows.get(1).map(|arrow| arrow.1.1));
    assert_ne!(later_layout.and_then(mark_y), self_loop_y);
    let closing = "sequenceDiagram\n participant Alice\n create participant Bob\n Alice->>+Bob: hi\n destroy Bob\n Bob->>-Alice: bye";
    assert!(sequence(closing).is_ok());
    let bar_bottom_matches_mark = |tail: &str| {
        let source = format!(
            "sequenceDiagram\n participant Alice\n create participant Bob\n Alice->>+Bob: hi\n destroy Bob\n Bob->>Alice: bye{tail}"
        );
        let layout = sequence(&source);
        let layout = layout.as_ref().ok();
        let bars = layout
            .map(|layout| {
                layout.nodes.iter().filter(|node| node.label.is_empty()).collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let bar_bottom = bars
            .first()
            .map(|bar| bar.center.1 + bar.size.1 / 2.0 - theme::SEQUENCE_ACTIVATION_PAD_PX);
        bars.len() == 1 && bar_bottom.is_some() && bar_bottom == layout.and_then(mark_y)
    };
    assert!(bar_bottom_matches_mark("\n Alice->>Alice: after"));
    assert!(bar_bottom_matches_mark("\n Alice->>Alice: after\n deactivate Bob"));
}

#[test]
fn sequence_rejects_unbalanced_blocks_and_stray_branches() {
    for source in [
        "sequenceDiagram\n loop x\n A->>B: m",
        "sequenceDiagram\n loop x\n A->>B: m\n else y\n end",
        "sequenceDiagram\n A->>B: m\n deactivate A",
        "sequenceDiagram\n par x\n A->>B: m\n else y\n end",
    ] {
        assert!(sequence(source).is_err(), "{source}");
    }
}

#[test]
fn class_diagram_draws_members_and_relations() {
    let source =
        "classDiagram\n class Animal {\n +int age\n }\n Animal <|-- Duck : is a\n Animal : +eat()";
    let layout = class_layout(source);
    assert_eq!(layout.as_ref().map(|layout| layout.nodes.len()), Ok(3));
    assert_eq!(layout.as_ref().map(|layout| layout.labels.len()), Ok(3));
    assert_eq!(layout.map(|layout| layout.arrows.len()), Ok(1));
    assert_eq!(class_layout("classDiagram\n A ~~ B").err(), Some(MermaidError::Unsupported));
}

#[test]
fn pie_scales_slices_and_rejects_bad_values() {
    let layout = pie_layout("pie showData title Pets\n \"Dogs\" : 3\n \"Cats\" : 1");
    assert_eq!(layout.as_ref().map(|layout| layout.nodes.len()), Ok(2));
    assert_eq!(layout.as_ref().map(|layout| layout.labels.len()), Ok(3));
    let widths =
        layout.map(|layout| layout.nodes.iter().map(|node| node.size.0).collect::<Vec<_>>());
    assert!(widths.is_ok_and(|widths| widths[0] > widths[1] * 2.0));
    assert_eq!(pie_layout("pie\n \"a\" : -1").err(), Some(MermaidError::Malformed));
}

#[test]
fn gantt_places_dependent_tasks_after_their_predecessor() {
    let source = "gantt\n dateFormat YYYY-MM-DD\n section A\n T1 :done, a1, 2024-01-01, 3d\n T2 :after a1, 2d";
    let layout = gantt_layout(source);
    assert_eq!(layout.as_ref().map(|layout| layout.nodes.len()), Ok(2));
    assert_eq!(layout.as_ref().map(|layout| layout.labels.len()), Ok(3));
    let starts = layout
        .map(|layout| layout.nodes.iter().map(|n| n.center.0 - n.size.0 / 2.0).collect::<Vec<_>>());
    assert!(starts.is_ok_and(|starts| starts[1] > starts[0]));
    assert_eq!(gantt_layout("gantt\n dateFormat DD-MM").err(), Some(MermaidError::Unsupported));
}
