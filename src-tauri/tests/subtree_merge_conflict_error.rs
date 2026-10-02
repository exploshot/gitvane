use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::Error;

#[test]
fn subtree_merge_conflict_maps_to_the_conflict_code_with_readable_paths() {
    let error = IpcError::from(Error::SubtreeMergeConflict {
        prefix: "vendor/lib".to_string(),
        paths: vec!["vendor/lib/a.txt".to_string(), "vendor/lib/b.txt".to_string()],
    });
    assert_eq!(error.code, IpcErrorCode::Conflict);
    assert_eq!(
        error.message,
        "subtree pull at 'vendor/lib' conflicted in vendor/lib/a.txt; vendor/lib/b.txt"
    );
}
