use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::Error;

const EXPECTED_CODE: &str = "worktree_rollback_failed";
const ORIGINAL_FAILURE: &str = "creation failed";
const CLEANUP_FAILURE: &str = "cleanup failed";

#[test]
fn composite_worktree_rollback_error_has_stable_ipc_code() {
    let error = Error::WorktreeRollbackFailed {
        original: Box::new(Error::Validation { reason: ORIGINAL_FAILURE.to_string() }),
        rollback_detail: CLEANUP_FAILURE.to_string(),
    };
    assert_eq!(error.code(), EXPECTED_CODE);
    let ipc = IpcError::from(&error);
    assert_eq!(ipc.code, IpcErrorCode::WorktreeRollbackFailed);
    assert!(ipc.message.contains(ORIGINAL_FAILURE));
    assert!(ipc.message.contains(CLEANUP_FAILURE));
}
