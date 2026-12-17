use gitvane_gpui::model::{BodySegment, body_segments};

const BODY: &str = "intro\n```mermaid\ngraph TD\n  A-->B\n```\noutro";

#[test]
fn mermaid_fence_is_its_own_diagram_segment() {
    let segments = body_segments(BODY);
    assert_eq!(
        segments,
        vec![
            BodySegment::Markdown("intro".to_owned()),
            BodySegment::Diagram { source: "graph TD\n  A-->B".to_owned() },
            BodySegment::Markdown("outro".to_owned()),
        ]
    );
}
