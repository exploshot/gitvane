use gitvane_gpui::model::{
    DiagramLayout, DiagramShape, Flowchart, MermaidError, PlacedNode, SequenceDiagram, Vertex,
    label_size, parse_state_diagram,
};
use gitvane_gpui::theme;

const NEUTRAL_FLOWCHART: &str = "flowchart LR
  A[Browser] --> B[Gateway] -->|first request| C[Worker manager]
  C -->|check package| D[Check] -->|start process| E[Worker with runtime]
  E -->|ready: version and features| C
  C <-->|long messages in several parts, up to 4 MiB| E
  E -.->|nothing to do for a while| F[Stopped]
  C -->|wake up| E
  F --> E";

const STATE_SOURCE: &str = "stateDiagram-v2
  [*] --> Idle
  Idle --> Waiting : Update available
  Waiting --> Waiting : Gate holds, NOT_UPDATEABLE
  Waiting --> Fetching : Gate open
  Fetching --> Installing : Fetched
  Installing --> ActivationIntent : Staged, await ACTIVATE
  ActivationIntent --> Cleaning : Intent recorded
  Cleaning --> ActivationApplied : Cleaned
  ActivationApplied --> Verifying : Applied
  Verifying --> CommitIntent : Verified
  Verifying --> RollbackIntent : Verification failed
  CommitIntent --> Idle : SUCCEEDED, ROLLED_BACK or FAILED_VERIFY
  RollbackIntent --> Idle : SUCCEEDED, ROLLED_BACK or FAILED_VERIFY
  Fetching --> Waiting : Withdrawn or superseded
  Installing --> Waiting : Withdrawn or superseded
  ActivationIntent --> Waiting : Withdrawn or superseded
  Idle --> [*]";

const SEQUENCE_SOURCE: &str = "sequenceDiagram
  participant A as Alice
  participant B as Bob
  participant C as Carol
  Note left of A: Left of the first participant
  A->>B: A rather long message label between neighbours
  Note over A,C: Spanning note over several participants
  B->>C: Short
  C-->>A: Reply";

const NODE_SHRINK_PX: f32 = 2.0;
const MIN_POPULATION: usize = 2;
const DASH_REACH_PX: f32 = 12.0;

type Rect = (f32, f32, f32, f32);

#[test]
fn flowchart_directions_preserve_bounds_and_edge_routing() {
    for direction in ["LR", "BT", "RL", "TD"] {
        let layout = Flowchart::parse(&format!(
            "graph {direction}\n A -->|out| B\n B -->|back| A\n B -->|loop| B"
        ))
        .expect("supported direction")
        .layout();
        assert_nodes_are_sound(&layout.nodes, layout.size);
        assert_eq!(layout.nodes.len(), 2);
        let (a, b) = (layout.nodes[0].center, layout.nodes[1].center);
        match direction {
            "LR" => assert!(a.0 < b.0),
            "RL" => assert!(a.0 > b.0),
            "BT" => assert!(a.1 > b.1),
            _ => assert!(a.1 < b.1),
        }
        assert_eq!(layout.edges.iter().filter(|edge| edge.arrow).count(), 3);
        for edge in &layout.edges {
            assert!(layout.nodes.iter().all(|node| !crosses(node_rect(node), edge.tail, edge.tip)));
            if let Some((label, center)) = &edge.label {
                let (w, h) = label_size(label);
                assert!(inside(
                    label_rect((center.0 - w / 2.0, center.1 - h / 2.0), label),
                    layout.size
                ));
            }
        }
    }
}

fn frame_holds(frame: &PlacedNode, node: &PlacedNode) -> bool {
    let (outer, inner) = (node_rect(frame), node_rect(node));
    outer.0 <= inner.0
        && outer.1 <= inner.1
        && outer.0 + outer.2 >= inner.0 + inner.2
        && outer.1 + outer.3 >= inner.1 + inner.3
}

#[test]
fn subgraphs_frame_exactly_their_members() {
    let source = include_str!("subgraph_diagram.mmd");
    for direction in ["LR", "RL", "TD", "BT"] {
        let source = source.replacen("LR", direction, 1);
        let layout = Flowchart::parse(&source).expect("the source").layout();
        assert_nodes_are_sound(&layout.nodes, layout.size);
        let titles: Vec<&str> = layout.groups.iter().map(|group| group.label.as_str()).collect();
        assert_eq!(titles, ["envoy-gateway-system", "app namespace"]);
        let members = [1..2, 2..7];
        for (frame, members) in layout.groups.iter().zip(members) {
            assert!(inside(node_rect(frame), layout.size));
            for (index, node) in layout.nodes.iter().enumerate() {
                assert_eq!(frame_holds(frame, node), members.contains(&index), "{}", node.label);
                assert!(members.contains(&index) || !overlaps(node_rect(frame), node_rect(node)));
            }
        }
        assert!(!overlaps(node_rect(&layout.groups[0]), node_rect(&layout.groups[1])));
    }
}

#[test]
fn edges_to_a_subgraph_end_at_its_frame() {
    let source = "graph TD\n A --> work\n subgraph work [Work]\n B --> C\n end\n work --> D";
    let layout = Flowchart::parse(source).expect("subgraph edges").layout();
    assert_eq!(layout.nodes.len(), 4);
    let frame = node_rect(&layout.groups[0]);
    let touching = layout.edges.iter().filter(|edge| {
        let reached = |at: f32, border: f32| (at - border).abs() < NODE_SHRINK_PX;
        reached(edge.tip.1, frame.1) || reached(edge.tail.1, frame.1 + frame.3)
    });
    assert_eq!(touching.count(), 2);
}

#[test]
fn flowchart_node_and_edge_caps_bound_large_graphs() {
    let mut source = String::from("graph LR\n");
    for node in 0..theme::DIAGRAM_MAX_NODES {
        source.push_str(&format!(" N{node}\n"));
    }
    let layout = Flowchart::parse(&source).expect("node cap is inclusive").layout();
    assert_eq!(layout.nodes.len(), theme::DIAGRAM_MAX_NODES);
    assert_nodes_are_sound(&layout.nodes, layout.size);
    source.push_str(" Overflow\n");
    assert_eq!(Flowchart::parse(&source).err(), Some(MermaidError::TooLarge));
    let mut source = String::from("graph BT\n");
    source.push_str(&" A -->|label| B\n".repeat(theme::DIAGRAM_MAX_EDGES));
    let layout = Flowchart::parse(&source).expect("edge cap is inclusive").layout();
    assert_eq!(layout.edges.iter().filter(|edge| edge.arrow).count(), theme::DIAGRAM_MAX_EDGES);
    assert_nodes_are_sound(&layout.nodes, layout.size);
    source.push_str(" B --> C\n");
    assert_eq!(Flowchart::parse(&source).err(), Some(MermaidError::TooLarge));
}

fn node_rect(node: &PlacedNode) -> Rect {
    let (width, height) = node.size;
    (node.center.0 - width / 2.0, node.center.1 - height / 2.0, width, height)
}

fn label_rect(top_left: Vertex, text: &str) -> Rect {
    let (width, height) = label_size(text);
    (top_left.0, top_left.1, width, height)
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

fn inside(rect: Rect, size: (f32, f32)) -> bool {
    rect.0 >= 0.0 && rect.1 >= 0.0 && rect.0 + rect.2 <= size.0 && rect.1 + rect.3 <= size.1
}

fn crosses(rect: Rect, from: Vertex, to: Vertex) -> bool {
    let (left, top) = (rect.0 + NODE_SHRINK_PX, rect.1 + NODE_SHRINK_PX);
    let (right, bottom) = (rect.0 + rect.2 - NODE_SHRINK_PX, rect.1 + rect.3 - NODE_SHRINK_PX);
    let delta = (to.0 - from.0, to.1 - from.1);
    let bounds = [
        (-delta.0, from.0 - left),
        (delta.0, right - from.0),
        (-delta.1, from.1 - top),
        (delta.1, bottom - from.1),
    ];
    let mut enter = 0.0_f32;
    let mut leave = 1.0_f32;
    for (step, distance) in bounds {
        if step == 0.0 {
            if distance < 0.0 {
                return false;
            }
            continue;
        }
        let ratio = distance / step;
        if step < 0.0 {
            enter = enter.max(ratio);
        } else {
            leave = leave.min(ratio);
        }
    }
    enter < leave
}

fn assert_nodes_are_sound(nodes: &[PlacedNode], size: (f32, f32)) {
    let rects: Vec<Rect> = nodes.iter().map(node_rect).collect();
    assert!(rects.len() >= MIN_POPULATION);
    for (index, rect) in rects.iter().enumerate() {
        assert!(inside(*rect, size), "node {} outside canvas", nodes[index].label);
        for other in &rects[index + 1..] {
            assert!(!overlaps(*rect, *other), "node {} overlaps another", nodes[index].label);
        }
    }
}

#[test]
fn diagram_layouts_never_overlap_clip_or_cross_nodes() {
    let chart = parse_state_diagram(STATE_SOURCE);
    assert!(chart.is_ok());
    let layout = chart.map(|chart| chart.layout()).ok();
    let layout = layout.as_ref();
    assert_eq!(layout.map(|layout| layout.nodes.len()), Some(12));
    if let Some(layout) = layout {
        assert_nodes_are_sound(&layout.nodes, layout.size);
        let node_rects: Vec<Rect> = layout.nodes.iter().map(node_rect).collect();
        for node in &layout.nodes {
            let measured = node.label.chars().count() as f32 * theme::DIAGRAM_CHAR_WIDTH_PX;
            assert!(node.size.0 >= measured, "node {} is narrower than its label", node.label);
        }
        let labels: Vec<Rect> = layout
            .edges
            .iter()
            .filter_map(|edge| {
                let (text, center) = edge.label.as_ref()?;
                let (width, height) = label_size(text);
                Some(label_rect((center.0 - width / 2.0, center.1 - height / 2.0), text))
            })
            .collect();
        assert_eq!(labels.len(), layout.edges.iter().filter(|edge| edge.label.is_some()).count());
        assert!(labels.len() >= MIN_POPULATION);
        for (index, label) in labels.iter().enumerate() {
            assert!(inside(*label, layout.size));
            assert!(node_rects.iter().all(|node| !overlaps(*label, *node)));
            assert!(labels[index + 1..].iter().all(|other| !overlaps(*label, *other)));
        }
        assert!(layout.edges.len() >= MIN_POPULATION);
        for edge in &layout.edges {
            for rect in &node_rects {
                assert!(!crosses(*rect, edge.tail, edge.tip), "edge passes through a node");
            }
        }
    }

    let sequence = SequenceDiagram::parse(SEQUENCE_SOURCE).and_then(|diagram| diagram.layout());
    assert!(sequence.is_ok());
    let sequence: Option<DiagramLayout> = sequence.ok();
    if let Some(layout) = sequence {
        assert_nodes_are_sound(&layout.nodes, layout.size);
        assert!(layout.labels.len() >= MIN_POPULATION);
        for (at, text) in &layout.labels {
            assert!(inside(label_rect(*at, text), layout.size), "label {text} clipped");
        }
        assert!(layout.strokes.len() >= MIN_POPULATION);
        for (from, to) in layout.strokes.iter().chain(&layout.arrows) {
            for point in [from, to] {
                assert!(point.0 >= 0.0 && point.1 >= 0.0);
                assert!(point.0 <= layout.size.0 && point.1 <= layout.size.1);
            }
        }
    }
}

#[test]
fn hostile_flowcharts_never_panic_and_stay_bounded() {
    let nested = "graph TD\nA\nsubgraph G1\nG2\nX\nend\nsubgraph G2\nY\nend\nA -.-> G1";
    let layout = DiagramLayout::from(Flowchart::parse(nested).expect("nested proxies").layout());
    let finite = |(x, y): Vertex| x.is_finite() && y.is_finite();
    assert!(!layout.strokes.is_empty() && !layout.arrows.is_empty());
    assert!(layout.strokes.iter().chain(&layout.arrows).all(|(a, b)| finite(*a) && finite(*b)));

    let markers = format!("graph TD\nA -- {}", "--o".repeat(5_000));
    assert_eq!(Flowchart::parse(&markers).err(), Some(MermaidError::Unsupported));
    let circle = Flowchart::parse("graph TD\nA -- text--only --o B").expect("circle edge");
    assert_eq!(
        circle.layout().edges[0].label.as_ref().map(|(label, _)| label.as_str()),
        Some("text--only")
    );

    let chain: String = (0..63).map(|at| format!("N{at} -.-> N{}\n", at + 1)).collect();
    let long: String = (0..65).map(|_| "N0 -.-> N63\n").collect();
    let deep = Flowchart::parse(&format!("graph TD\n{chain}{long}"));
    assert_eq!(deep.err(), Some(MermaidError::TooLarge));
    let dashed = Flowchart::parse(&format!("graph LR\n{chain}{}", "N0 -.-> N40\n".repeat(20)));
    let dashed = DiagramLayout::from(dashed.expect("dashed chain").layout());
    let solid = dashed.strokes.iter().filter(|(a, b)| (a.0 - b.0).abs() > DASH_REACH_PX).count();
    assert!(solid > 0 && dashed.strokes.len() < theme::SEQUENCE_MAX_STROKE_SEGMENTS * 4);
}

#[test]
fn labelled_state_becomes_the_composite_it_names() {
    let source = "stateDiagram-v2\nstate \"Long name\" as S\nstate S {\nA --> B\n}\n[*] --> S";
    let layout = parse_state_diagram(source).expect("composite").layout();
    assert_eq!(layout.nodes.len(), 3);
    assert_eq!(layout.groups[0].label, "Long name");
}

#[test]
fn back_edges_never_share_an_overlapping_collinear_segment() {
    const EPS: f32 = 0.01;
    for source in [
        "A --> B --> C\n C --> A\n C --> B",
        "A --> B --> C\n B --> A\n C --> A",
        "A --> B --> C\n C -->|a return label that needs room| A\n C --> B",
        "A --> B\n A --> C[Wider node in the same rank]\n B --> C\n C --> A",
    ] {
        for direction in ["LR", "TB", "RL", "BT"] {
            let layout = Flowchart::parse(&format!("graph {direction}\n{source}"))
                .expect("back edges")
                .layout();
            let routes: Vec<_> = layout.edges.split_inclusive(|edge| edge.arrow).collect();
            assert_eq!(routes.len(), 4);
            let horizontal = matches!(direction, "LR" | "RL");
            let axes = |(x, y): Vertex| if horizontal { (x, y) } else { (y, x) };
            let mut legs = Vec::new();
            for (index, route) in routes.iter().enumerate() {
                assert!(!route.is_empty());
                for edge in *route {
                    let (a, b) = (axes(edge.tail), axes(edge.tip));
                    if (a.0 - b.0).abs() < EPS && (a.1 - b.1).abs() > EPS {
                        legs.push((index, a.0, a.1.min(b.1), a.1.max(b.1)));
                    }
                    for point in [edge.tail, edge.tip] {
                        let inset = theme::DIAGRAM_MARGIN_PX + theme::CANVAS_EDGE_WIDTH_PX / 2.0;
                        assert!(point.0 >= inset - EPS && point.1 >= inset - EPS);
                        assert!(point.0 <= layout.size.0 - inset + EPS);
                        assert!(point.1 <= layout.size.1 - inset + EPS);
                    }
                    if let Some((label, center)) = &edge.label {
                        let (w, h) = label_size(label);
                        let margin = theme::DIAGRAM_MARGIN_PX - EPS;
                        assert!(inside(
                            (
                                center.0 - w / 2.0 - margin,
                                center.1 - h / 2.0 - margin,
                                w + margin * 2.0,
                                h + margin * 2.0
                            ),
                            layout.size
                        ));
                    }
                }
            }
            assert!(legs.len() >= layout.nodes.len());
            for (index, a) in legs.iter().enumerate() {
                for b in &legs[index + 1..] {
                    if a.0 != b.0 && a.3.min(b.3) - a.2.max(b.2) > EPS {
                        assert!(
                            (a.1 - b.1).abs() >= theme::DIAGRAM_EDGE_LANE_PX - EPS,
                            "{direction}: {a:?} too close to {b:?}"
                        );
                    }
                }
            }
            assert_nodes_are_sound(&layout.nodes, layout.size);
            for node in layout.nodes.iter().chain(&layout.groups) {
                let (x, y, w, h) = node_rect(node);
                let margin = theme::DIAGRAM_MARGIN_PX - EPS;
                assert!(inside(
                    (x - margin, y - margin, w + margin * 2.0, h + margin * 2.0),
                    layout.size
                ));
            }
        }
    }
}

#[test]
fn many_edges_on_one_node_keep_a_minimum_port_distance() {
    const FANOUT: usize = 20;
    let mut source = String::from("graph LR\n");
    for index in 0..FANOUT {
        source.push_str(&format!(" Hub --> N{index}\n"));
    }
    let layout = Flowchart::parse(&source).expect("fan-out source").layout();
    assert_eq!(layout.nodes.len(), FANOUT + 1);
    let hub = layout.nodes.iter().find(|node| node.label == "Hub").expect("hub node");
    let (left, top, width, height) = node_rect(hub);
    let right = left + width;
    let mut ports: Vec<f32> = layout
        .edges
        .iter()
        .flat_map(|edge| [edge.tail, edge.tip])
        .filter(|point| {
            (point.0 - right).abs() < f32::EPSILON && point.1 >= top && point.1 <= top + height
        })
        .map(|point| point.1)
        .collect();
    ports.sort_by(f32::total_cmp);
    ports.dedup_by(|a, b| (*a - *b).abs() < f32::EPSILON);
    assert_eq!(ports.len(), FANOUT);
    for pair in ports.windows(2) {
        assert!(
            pair[1] - pair[0] >= theme::DIAGRAM_MIN_PORT_GAP_PX - NODE_SHRINK_PX,
            "ports at {} and {} are too close",
            pair[0],
            pair[1]
        );
    }
}

#[test]
fn no_two_edges_share_the_same_end_point_on_a_node() {
    let mut diamond_tips = 0;
    for (source, has_returning_edges) in [
        (NEUTRAL_FLOWCHART, true),
        ("flowchart LR\n A{Decision} --> B((Circle))\n A --> C(Rounded)\n B --> C", false),
        ("flowchart LR\n A{Decision} --> B((Circle))\n A --> C(Rounded)\n B --> C\n C --> A", true),
        (
            "flowchart LR\n A{Decision} --> B((Circle))\n A --> C(Rounded)\n A --> D\n B --> C\n B --> D\n B --> A",
            true,
        ),
    ] {
        for direction in ["LR", "TB", "RL", "BT"] {
            let layout = Flowchart::parse(&source.replacen("LR", direction, 1))
                .expect("neutral diagram")
                .layout();
            let routes: Vec<_> = layout.edges.split_inclusive(|edge| edge.arrow).collect();
            assert!(!layout.nodes.is_empty());
            assert!(routes.len() >= layout.nodes.len());
            let mut ports = std::collections::BTreeSet::new();
            for route in routes {
                let start = route.first().expect("route start").tail;
                let end = route.last().expect("route end").tip;
                for at in [start, end] {
                    let node = layout
                        .nodes
                        .iter()
                        .find(|node| {
                            let (dx, dy) =
                                ((at.0 - node.center.0).abs(), (at.1 - node.center.1).abs());
                            let (hw, hh) = (node.size.0 / 2.0, node.size.1 / 2.0);
                            let distance = if node.shape == DiagramShape::Decision {
                                (dx / hw + dy / hh - 1.0).abs()
                            } else {
                                let radius = match node.shape {
                                    DiagramShape::Circle | DiagramShape::Rounded => hw.min(hh),
                                    _ => theme::RADIUS_MD_PX.min(hw).min(hh),
                                };
                                ((dx - hw + radius).max(0.0).hypot((dy - hh + radius).max(0.0))
                                    - radius)
                                    .abs()
                            };
                            distance < 0.01
                        })
                        .expect("port on a shape outline");
                    assert!(
                        ports.insert((at.0.to_bits(), at.1.to_bits())),
                        "{}: {at:?}",
                        node.label
                    );
                    if at == start && node.shape == DiagramShape::Decision && !has_returning_edges {
                        assert!(
                            (at.0 - node.center.0).abs() < 0.01
                                || (at.1 - node.center.1).abs() < 0.01,
                            "small diamond fan-out uses tips"
                        );
                        diamond_tips += 1;
                    }
                }
            }
            assert_eq!(ports.len(), layout.edges.iter().filter(|edge| edge.arrow).count() * 2);
        }
    }
    assert!(diamond_tips > 0);
}

#[test]
fn long_loop_labels_clear_nodes_and_back_labels_keep_the_first_gap() {
    let mut checked = 0;
    for direction in ["TB", "BT", "LR", "RL"] {
        let source = format!("graph {direction}\n A -->|a long self loop label that needs room| A");
        let layout = Flowchart::parse(&source).expect("self loop").layout();
        assert_eq!(layout.nodes.len(), 1);
        let labels: Vec<_> = layout.edges.iter().filter(|edge| edge.label.is_some()).collect();
        assert_eq!(labels.len(), 1);
        let edge = labels[0];
        let (text, center) = edge.label.as_ref().expect("loop label");
        let (w, h) = label_size(text);
        assert!(
            !overlaps(
                label_rect((center.0 - w / 2.0, center.1 - h / 2.0), text),
                node_rect(&layout.nodes[0])
            ),
            "{direction}"
        );
        let first_gap = |label: &str| {
            let source = format!("graph {direction}\n A --> B --> C\n C -->{label} A");
            let layout = Flowchart::parse(&source).expect("back edge").layout();
            assert_eq!(layout.nodes.len(), 3);
            let arrows: Vec<_> = layout.edges.iter().filter(|edge| edge.arrow).collect();
            assert_eq!(arrows.len(), 3);
            let back = arrows[2];
            (back.tip.0 - back.tail.0).hypot(back.tip.1 - back.tail.1)
        };
        assert!(
            (first_gap("|a return label that needs room|") - first_gap("")).abs() < 0.01,
            "{direction}"
        );
        checked += 1;
    }
    assert_eq!(checked, 4);
}

#[test]
fn returning_edges_use_ports_on_the_side_facing_their_lane() {
    for direction in ["LR", "RL", "TB", "BT"] {
        let layout = Flowchart::parse(&NEUTRAL_FLOWCHART.replacen("LR", direction, 1))
            .expect("neutral diagram")
            .layout();
        assert_eq!(layout.nodes.len(), 6);
        let worker =
            layout.nodes.iter().find(|node| node.label == "Worker with runtime").expect("worker");
        let manager =
            layout.nodes.iter().find(|node| node.label == "Worker manager").expect("manager");
        let routes: Vec<_> = layout.edges.split_inclusive(|edge| edge.arrow).collect();
        assert_eq!(routes.len(), 9);
        let returning = routes
            .iter()
            .find(|route| {
                route.iter().any(|edge| {
                    edge.label.as_ref().is_some_and(|(label, _)| label.starts_with("ready:"))
                })
            })
            .expect("returning edge");
        let start = returning.first().expect("start").tail;
        let end = returning.last().expect("end").tip;
        for (port, node) in [(start, worker), (end, manager)] {
            let distance = if matches!(direction, "LR" | "RL") {
                (port.1 - (node.center.1 - node.size.1 / 2.0)).abs()
            } else {
                (port.0 - (node.center.0 - node.size.0 / 2.0)).abs()
            };
            assert!(distance < 0.01, "{direction}: {port:?}");
        }
    }
}

#[test]
fn neutral_flowchart_labels_fit_straight_spans_and_clear_other_lines() {
    use gitvane_gpui::model::Rect;
    for direction in ["LR", "RL", "TB", "BT"] {
        let layout = Flowchart::parse(&NEUTRAL_FLOWCHART.replacen("LR", direction, 1))
            .expect("neutral diagram")
            .layout();
        let routes: Vec<_> = layout.edges.split_inclusive(|edge| edge.arrow).collect();
        assert_eq!(routes.len(), 9);
        let mut labels = 0;
        for (owner, route) in routes.iter().enumerate() {
            for label in route.iter().filter(|edge| edge.label.is_some()) {
                labels += 1;
                let (text, center) = label.label.as_ref().expect("label");
                let size = label_size(text);
                let rect =
                    Rect::new(center.0 - size.0 / 2.0, center.1 - size.1 / 2.0, size.0, size.1);
                assert!(
                    route.iter().any(|span| {
                        (span.tail.1 == span.tip.1
                            && (span.tail.1 - center.1).abs() < 0.01
                            && span.tail.0.min(span.tip.0) < rect.x
                            && span.tail.0.max(span.tip.0) > rect.right())
                            || (span.tail.0 == span.tip.0
                                && (span.tail.0 - center.0).abs() < 0.01
                                && span.tail.1.min(span.tip.1) < rect.y
                                && span.tail.1.max(span.tip.1) > rect.bottom())
                    }),
                    "{direction}: label has no straight span"
                );
                for (other, path) in routes.iter().enumerate() {
                    for span in *path {
                        for node in &layout.nodes {
                            assert!(
                                !crosses(node_rect(node), span.tail, span.tip),
                                "{direction}: line crosses a node"
                            );
                        }
                        if other == owner
                            && ((span.tail.0 == span.tip.0
                                && (span.tail.0 - center.0).abs() < 0.01)
                                || (span.tail.1 == span.tip.1
                                    && (span.tail.1 - center.1).abs() < 0.01))
                        {
                            continue;
                        }
                        let wire = Rect::new(
                            span.tail.0.min(span.tip.0),
                            span.tail.1.min(span.tip.1),
                            (span.tail.0 - span.tip.0).abs(),
                            (span.tail.1 - span.tip.1).abs(),
                        )
                        .inflated(theme::CANVAS_EDGE_WIDTH_PX / 2.0);
                        assert!(!rect.intersects(&wire), "{direction}: label crosses a line");
                    }
                }
            }
        }
        assert_eq!(labels, 7);
    }
}
