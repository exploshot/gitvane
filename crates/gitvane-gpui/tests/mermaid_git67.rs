use gitvane_gpui::model::Flowchart;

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
