use shared_types::{
    JobId, ListLocalReviewThreadsRequest, LocalReviewThreadListOutcome,
    LocalReviewThreadMutationOutcome, ReplyLocalReviewThreadRequest,
    ResolveLocalReviewThreadRequest,
};
use tauri::Window;
use workspace_runtime::local_review_quality;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_mutation, run_repository_identity_job_operation,
};
use crate::local_command_support::store;
use gitvane_core::stack_journal::block_on;

#[tauri::command]
#[specta::specta]
pub async fn reply_local_review_thread(
    request: ReplyLocalReviewThreadRequest,
    window: Window,
) -> Result<LocalReviewThreadMutationOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        block_on(local_review_quality::reply_thread(
            &path,
            projection_store.as_ref(),
            request,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_local_review_thread(
    request: ResolveLocalReviewThreadRequest,
    window: Window,
) -> Result<LocalReviewThreadMutationOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        block_on(local_review_quality::resolve_thread(
            &path,
            projection_store.as_ref(),
            request,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_local_review_threads(
    request: ListLocalReviewThreadsRequest,
    job: JobId,
) -> Result<LocalReviewThreadListOutcome, IpcError> {
    let repo_path = request.repository_path.clone();
    run_repository_identity_job_operation(repo_path, GitOperationKind::Read, job, move |path| {
        local_review_quality::list_threads(&path, request)
    })
    .await
}
