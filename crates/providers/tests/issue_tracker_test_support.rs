use std::fs;
use std::path::Path;

#[test]
fn issue_tracker_transport_cannot_be_injected_under_any_feature() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let source = fs::read_to_string(root.join("src/issue_tracker/mod.rs")).unwrap();
    assert!(!manifest.contains("issue-tracker-test-support"));
    assert!(!source.contains("with_transport"));
    assert!(!source.contains("from_transport"));
}
