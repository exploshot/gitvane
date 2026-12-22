use serde_json::json;
use shared_types::*;

#[test]
fn a_hunk_selection_without_lines_is_rejected() {
    let legacy = json!({ "id": "selection-1" });
    assert!(serde_json::from_value::<HunkSelection>(legacy).is_err());
    let whole = json!({ "id": "selection-1", "lines": { "kind": "wholeHunk" } });
    let decoded: HunkSelection = serde_json::from_value(whole).unwrap();
    assert_eq!(decoded.lines, HunkLineSelection::WholeHunk);
}
