const DIFF_SOURCE: &str = include_str!("../src/diff.rs");
const STAGING_SOURCE: &str = include_str!("../src/staging.rs");
const EXPECTED_DIFF_PATCH_IDENTITY_CALLS: usize = 2;
const EXPECTED_STAGING_PATCH_IDENTITY_CALLS: usize = 1;

#[test]
fn hunk_selection_hashes_each_patch_once() {
    let diff_calls = DIFF_SOURCE.matches("let patch_oid = patch_identity(&mut patch)?;").count();
    let staging_calls =
        STAGING_SOURCE.matches("let patch_oid = patch_identity(&mut patch)?;").count();
    assert_eq!(diff_calls, EXPECTED_DIFF_PATCH_IDENTITY_CALLS);
    assert_eq!(staging_calls, EXPECTED_STAGING_PATCH_IDENTITY_CALLS);

    let identity = DIFF_SOURCE
        .split("pub(crate) fn selection_id(")
        .nth(1)
        .expect("selection identity function")
        .split("pub fn diff_tree_to_tree(")
        .next()
        .expect("selection identity body");
    assert!(identity.contains("patch_oid: &git2::Oid"));
    assert!(identity.contains("identity.extend_from_slice(patch_oid.as_bytes())"));
    assert!(!identity.contains("patch_bytes"));
    assert!(!identity.contains("patch.to_buf"));
}
