use ngg::{error::IpcErrorCode, ipc};
use shared_types::{ConflictResolution, ConflictResolutionChoice};

#[test]
fn worktree_state_ipc_rejects_duplicate_and_oversized_requests() {
    let duplicate_paths = vec!["/repo/worktree".to_owned(), "/repo/worktree".to_owned()];
    let duplicate_error = ipc::validate_worktree_states_request(&duplicate_paths)
        .expect_err("duplicate worktree paths must be rejected at IPC");
    assert_eq!(duplicate_error.code, IpcErrorCode::Validation);

    let oversized_paths: Vec<String> = (0..=git_engine::MAX_WORKTREE_STATE_PATHS)
        .map(|index| format!("/repo/worktree-{index}"))
        .collect();
    assert!(oversized_paths.len() >= 2, "expected multiple requested paths");
    assert!(oversized_paths.len() > git_engine::MAX_WORKTREE_STATE_PATHS);
    let oversized_error = ipc::validate_worktree_states_request(&oversized_paths)
        .expect_err("oversized worktree requests must be rejected at IPC");
    assert_eq!(oversized_error.code, IpcErrorCode::Validation);
}

#[test]
fn conflict_resolution_ipc_rejects_oversized_batches_and_content() {
    let batch: Vec<ConflictResolution> = (0..=git_engine::MAX_CONFLICT_RESOLUTIONS)
        .map(|index| ConflictResolution {
            path: format!("file-{index}"),
            choice: ConflictResolutionChoice::Ours,
        })
        .collect();
    assert!(batch.len() >= 2, "expected multiple conflict resolutions");
    assert!(batch.len() > git_engine::MAX_CONFLICT_RESOLUTIONS);
    let batch_error = ipc::validate_merge_conflict_request(&batch)
        .expect_err("oversized batches must be rejected at IPC");
    assert_eq!(batch_error.code, IpcErrorCode::Validation);

    let resolutions = vec![ConflictResolution {
        path: "conflict.txt".to_owned(),
        choice: ConflictResolutionChoice::Merged {
            content: vec![0; git_engine::MAX_MERGED_CONFLICT_CONTENT_BYTES + 1],
        },
    }];
    let content_error = ipc::validate_merge_conflict_request(&resolutions)
        .expect_err("oversized merged content must be rejected at IPC");
    assert_eq!(content_error.code, IpcErrorCode::Validation);
}
