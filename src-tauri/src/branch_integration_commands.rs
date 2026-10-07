use shared_types::{
    BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest,
    BranchIntegrationSession, ConflictResolution, MergeConflict, RebasePause,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind};

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not UTF-8";

fn canonical_repository_path(path: &std::path::Path) -> shared_errors::Result<&str> {
    path.to_str().ok_or_else(|| shared_errors::Error::Validation {
        reason: NON_UTF8_REPOSITORY_PATH.to_owned(),
    })
}

fn admitted_local_path(path: &str) -> shared_errors::Result<std::path::PathBuf> {
    Ok(dispatch::repository_scope().admit(std::path::Path::new(path))?.canonical().to_path_buf())
}

#[tauri::command]
#[specta::specta]
pub async fn preview_branch_integration(
    repo_path: String,
    source_ref: String,
) -> Result<BranchIntegrationPreview, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| {
            let canonical = admitted_local_path(&target)?;
            gitvane_core::branch_integration::preview_branch_integration_impl(
                canonical_repository_path(&canonical)?,
                &source_ref,
            )
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_branch_integration_sessions(
    repo_path: String,
) -> Result<Vec<BranchIntegrationSession>, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| {
            let canonical = admitted_local_path(&target)?;
            gitvane_core::branch_integration::list_branch_integration_sessions_impl(
                canonical_repository_path(&canonical)?,
            )
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_branch_integration_moved_commits(
    repo_path: String,
    source_oid: String,
    target_oid: String,
    offset: u32,
    limit: u32,
) -> Result<Vec<String>, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| {
            let canonical = admitted_local_path(&target)?;
            gitvane_core::branch_integration::list_branch_integration_moved_commits_impl(
                canonical_repository_path(&canonical)?,
                &source_oid,
                &target_oid,
                offset,
                limit,
            )
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn integrate_branches(
    repo_path: String,
    request: BranchIntegrationRequest,
) -> Result<BranchIntegrationOutcome, IpcError> {
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _context| {
        gitvane_core::branch_integration::integrate_branches_impl(
            canonical_repository_path(&canonical)?,
            &request,
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_branch_integration_conflicts(
    repo_path: String,
    source_worktree_path: Option<String>,
    worktree_path: String,
    request: BranchIntegrationRequest,
    pause: Option<RebasePause>,
) -> Result<Vec<MergeConflict>, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| {
            let canonical = admitted_local_path(&target)?;
            gitvane_core::branch_integration::get_branch_integration_conflicts_impl(
                canonical_repository_path(&canonical)?,
                source_worktree_path.as_deref(),
                &worktree_path,
                &request,
                pause.as_ref(),
            )
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_branch_integration_conflicts(
    repo_path: String,
    source_worktree_path: Option<String>,
    worktree_path: String,
    request: BranchIntegrationRequest,
    pause: Option<RebasePause>,
    resolutions: Vec<ConflictResolution>,
) -> Result<(), IpcError> {
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _context| {
        gitvane_core::branch_integration::resolve_branch_integration_conflicts_impl(
            canonical_repository_path(&canonical)?,
            source_worktree_path.as_deref(),
            &worktree_path,
            &request,
            pause.as_ref(),
            &resolutions,
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn continue_branch_integration_merge(
    repo_path: String,
    worktree_path: String,
    request: BranchIntegrationRequest,
) -> Result<BranchIntegrationOutcome, IpcError> {
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _context| {
        gitvane_core::branch_integration::continue_branch_integration_merge_impl(
            canonical_repository_path(&canonical)?,
            &worktree_path,
            &request,
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn abort_branch_integration_merge(
    repo_path: String,
    worktree_path: String,
    request: BranchIntegrationRequest,
) -> Result<(), IpcError> {
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _context| {
        gitvane_core::branch_integration::abort_branch_integration_merge_impl(
            canonical_repository_path(&canonical)?,
            &worktree_path,
            &request,
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn continue_branch_integration_rebase(
    repo_path: String,
    source_worktree_path: String,
    request: BranchIntegrationRequest,
    pause: RebasePause,
) -> Result<BranchIntegrationOutcome, IpcError> {
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _context| {
        gitvane_core::branch_integration::continue_branch_integration_rebase_impl(
            canonical_repository_path(&canonical)?,
            &source_worktree_path,
            &request,
            pause,
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn abort_branch_integration_rebase(
    repo_path: String,
    source_worktree_path: String,
    request: BranchIntegrationRequest,
    pause: RebasePause,
) -> Result<(), IpcError> {
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _context| {
        gitvane_core::branch_integration::abort_branch_integration_rebase_impl(
            canonical_repository_path(&canonical)?,
            &source_worktree_path,
            &request,
            pause,
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn undo_branch_integration(
    repo_path: String,
    branch_ref: String,
    expected_current_oid: String,
    previous_oid: String,
) -> Result<BranchIntegrationOutcome, IpcError> {
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _context| {
        gitvane_core::branch_integration::undo_branch_integration_impl(
            canonical_repository_path(&canonical)?,
            &branch_ref,
            &expected_current_oid,
            &previous_oid,
        )
    })
    .await
}
