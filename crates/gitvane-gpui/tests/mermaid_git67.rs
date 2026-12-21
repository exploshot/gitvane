use gitvane_gpui::model::Flowchart;
use gitvane_gpui::theme;

#[test]
fn flowchart_preserves_semicolons_inside_quoted_labels() {
    let layout = Flowchart::parse("flowchart LR\n A[\"first; second\"]; A --> B")
        .expect("quoted semicolon must not split a statement")
        .layout();
    assert_eq!(layout.nodes.len(), 2);
    assert_eq!(layout.nodes[0].label, "first; second");
}

#[test]
fn flowchart_decodes_and_sizes_multiline_labels() {
    let layout = Flowchart::parse("flowchart LR\n A[\"first<br/>second &lt;port&gt;\"]")
        .expect("HTML label must parse")
        .layout();
    assert_eq!(layout.nodes.len(), 1);
    let node = &layout.nodes[0];
    assert_eq!(node.label, "first\nsecond <port>");
    assert_eq!(node.size.1, theme::DIAGRAM_NODE_HEIGHT_PX + theme::DIAGRAM_LABEL_HEIGHT_PX);
    assert_eq!(
        node.size.0,
        "second <port>".chars().count() as f32 * theme::DIAGRAM_CHAR_WIDTH_PX
            + theme::DIAGRAM_NODE_PAD_PX * 2.0
    );
}

#[test]
fn flowchart_cylinder_delimiters_are_not_label_text() {
    let layout = Flowchart::parse("flowchart LR\n sentry[(sentry-relay.sentry)]")
        .expect("cylinder must parse")
        .layout();
    assert_eq!(layout.nodes.len(), 1);
    assert_eq!(layout.nodes[0].label, "sentry-relay.sentry");
}

#[test]
fn git67_exact_source_parses_as_a_native_diagram() {
    let layout = Flowchart::parse(include_str!("git67_diagram.mmd"))
        .expect("GIT-67 must render a diagram instead of source")
        .layout();
    assert_eq!(layout.nodes.len(), 15);
    assert_eq!(layout.edges.iter().filter(|edge| edge.arrow).count(), 16);
    assert_eq!(layout.nodes[0].label, "Client");
    assert_eq!(
        layout.nodes[1].label,
        "Gateway public\nhttps-<port> listeners\ncerts: wildcard on dev,\nedge-tls-* on IONOS"
    );
    assert_eq!(
        layout.edges.iter().filter(|edge| edge.label.as_deref() == Some("TLS passthrough")).count(),
        2
    );
}
