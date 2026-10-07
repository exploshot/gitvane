use shared_types::{MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest};
use tauri::Window;

use crate::error::IpcError;
use crate::ipc::dispatch::run_custom_repository_identity_mutation;
use crate::local_command_support::store;
use gitvane_core::stack_journal::block_on;

#[tauri::command]
#[specta::specta]
pub async fn merge_local_pull_request(
    request: MergeLocalPullRequestRequest,
    window: Window,
) -> Result<MergeLocalPullRequestOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_custom_repository_identity_mutation(repo_path, move |path, common, checkpoint| {
        checkpoint()?;
        block_on(workspace_runtime::local_review_quality::merge(
            &path,
            &common,
            projection_store.as_ref(),
            request,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ))
    })
    .await
}
