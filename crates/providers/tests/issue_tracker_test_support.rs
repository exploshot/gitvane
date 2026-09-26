use std::fs;
use std::path::Path;

#[test]
fn injected_issue_tracker_transport_requires_nondefault_self_test_feature() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let source = fs::read_to_string(root.join("src/issue_tracker/mod.rs")).unwrap();
    assert!(manifest.contains("[features]\nissue-tracker-test-support = []"));
    assert!(manifest
        .contains("providers = { path = \".\", features = [\"issue-tracker-test-support\"] }"));
    assert!(source
        .contains("#[cfg(feature = \"issue-tracker-test-support\")]\n    pub fn with_transport("));
    assert!(source.contains("Self::from_transport(connection, token, client)"));
}
