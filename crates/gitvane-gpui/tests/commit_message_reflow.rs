use gitvane_gpui::model::reflow_message;

const HARD_WRAPPED: &str = "Route the health check through the proxy\nnext to the existing listener.\n\nChanges:\n- add `use-http2: true`\n  to the listener\n2. keep the retry\n\n    indented stays\n```\nkept\nverbatim\n```\nlast\nline";
const REFLOWED: &str = "Route the health check through the proxy next to the existing listener.\n\nChanges:\n- add `use-http2: true`\n  to the listener\n2. keep the retry\n\n    indented stays\n```\nkept\nverbatim\n```\nlast line";

#[test]
fn hard_wrapped_paragraphs_join_while_structure_is_kept() {
    assert_eq!(reflow_message(HARD_WRAPPED), REFLOWED);
}
