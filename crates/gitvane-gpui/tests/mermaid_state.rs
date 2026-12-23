use gitvane_gpui::model::{
    DiagramLayout, DiagramShape, Flowchart, MermaidError, SequenceDiagram, gantt_layout,
    parse_class_diagram, parse_state_diagram, pie_layout,
};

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
    let layout = parse_class_diagram(source).map(|chart| DiagramLayout::from(chart.layout()));
    let layout = layout.expect("class diagram");
    let labels: Vec<&str> = layout.nodes.iter().map(|node| node.label.as_str()).collect();
    assert_eq!(labels, ["Animal\n+int age\n+eat()", "Duck"]);
    assert_eq!(layout.labels.len(), 1);
    assert_eq!(layout.arrows.len(), 1);
    assert!(layout.arrows[0].0.1 > layout.arrows[0].1.1);
    let rejected = parse_class_diagram("classDiagram\n A ~~ B").err();
    assert_eq!(rejected, Some(MermaidError::Unsupported));
}

#[test]
fn flowchart_accepts_the_syntax_github_diagrams_use() {
    let source = "---\ntitle: Release\n---\n%%{init: {\n 'theme': 'dark'\n}}%%\nflowchart TD\n \
        api-gateway[\"Gateway (v2) [edge]\"]:::hot -.-> check{Ready?}\n \
        check == yes ==> done((Done)) <--> api-gateway\n \
        check -. no .-> done\n \
        classDef hot fill:#ffeeaa,stroke:#333\n style done color:#fff";
    let layout = Flowchart::parse(source).expect("supported flowchart").layout();
    let nodes: Vec<(&str, DiagramShape)> =
        layout.nodes.iter().map(|node| (node.label.as_str(), node.shape)).collect();
    assert_eq!(
        nodes,
        [
            ("Gateway (v2) [edge]", DiagramShape::Box),
            ("Ready?", DiagramShape::Decision),
            ("Done", DiagramShape::Circle),
        ]
    );
    assert_eq!(layout.nodes[0].style.fill, Some(0xffeeaa));
    assert_eq!(layout.nodes[0].style.stroke, Some(0x333333));
    assert_eq!(layout.nodes[2].style.ink(), Some(0xffffff));
    assert_eq!(layout.edges.iter().filter(|edge| edge.arrow).count(), 4);
    assert_eq!(layout.edges.iter().filter(|edge| edge.back).count(), 1);
    assert!(layout.edges.iter().any(|edge| edge.dashed));
}

#[test]
fn sequence_accepts_spaced_names_boxes_and_line_breaks() {
    let source = "sequenceDiagram\n box Aqua Edge\n participant web-app as Web<br/>App\n end\n \
        web-app->>Auth Server: first<br/>second\n note right of Auth Server: checks\n \
        Auth Server--xweb-app: denied";
    let layout = sequence(source).expect("supported sequence");
    assert_eq!(layout.groups.len(), 1);
    assert_eq!(layout.groups[0].label, "Edge");
    assert_eq!(layout.nodes[0].label, "Web\nApp");
    assert_eq!(layout.nodes[2].label, "Auth Server");
    assert_eq!(layout.arrows.len(), 1);
    assert!(layout.labels.iter().any(|(_, text)| text == "first\nsecond"));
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
