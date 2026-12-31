use gitvane_core::build_identity::{product_version, version_label};

const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");

#[test]
fn a_release_shows_its_tag_and_commit() {
    let shown = product_version(Some("v0.1.0-beta.8"), Some("009278d1c7"));
    assert_eq!(shown, "0.1.0-beta.8 (009278d1c7)");
}

#[test]
fn a_build_without_a_tag_says_so() {
    let shown = product_version(None, Some("c024dcf496"));
    assert_eq!(shown, format!("{PACKAGE_VERSION} development build (c024dcf496)"));
}

#[test]
fn an_unknown_commit_is_left_out() {
    assert_eq!(product_version(Some("v0.1.0-beta.8"), None), "0.1.0-beta.8");
    let untagged = product_version(None, Some("not a commit"));
    assert_eq!(untagged, format!("{PACKAGE_VERSION} development build"));
}

#[test]
fn the_command_line_shows_the_release_and_keeps_the_schema_last() {
    let shown = version_label(Some("v0.1.0-beta.12"), Some("6161427cb2"));
    assert!(shown.starts_with("0.1.0-beta.12 (6161427cb2) schema "), "{shown}");
    assert!(version_label(None, None).starts_with(&format!("{PACKAGE_VERSION} schema ")));
}
