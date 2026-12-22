use super::{validate_absolute_path, validate_label};
use shared_errors::LeaseError;
use std::path::Path;

#[test]
fn shared_label_validation_rejects_blank_control_and_oversized_values() {
    assert!(validate_label("owner").is_ok());
    assert!(validate_label(&"a".repeat(super::MAX_LABEL_BYTES)).is_ok());
    assert!(matches!(validate_label("  "), Err(LeaseError::InvalidInput)));
    assert!(matches!(validate_label("a\n"), Err(LeaseError::InvalidInput)));
    assert!(matches!(
        validate_label(&"a".repeat(super::MAX_LABEL_BYTES + 1)),
        Err(LeaseError::InvalidInput)
    ));
}

#[test]
fn shared_path_validation_rejects_relative_and_parent_components() {
    assert!(validate_absolute_path(Path::new("/repo/worktree")).is_ok());
    assert!(matches!(
        validate_absolute_path(Path::new("repo/worktree")),
        Err(LeaseError::InvalidInput)
    ));
    assert!(matches!(
        validate_absolute_path(Path::new("/repo/../worktree")),
        Err(LeaseError::InvalidInput)
    ));
    assert!(matches!(
        validate_absolute_path(Path::new("/repo/./worktree")),
        Err(LeaseError::InvalidInput)
    ));
}
