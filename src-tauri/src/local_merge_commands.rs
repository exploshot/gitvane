use std::sync::Arc;

use shared_errors::Error;
use shared_types::{
    LocalCheckVerdict, LocalMergeRefusal, MergeLocalPullRequestOutcome,
    MergeLocalPullRequestRequest,
};
use tauri::{Manager, Window};

use crate::error::IpcError;
use crate::ipc::dispatch::run_repository_mutation;

const STORE_UNAVAILABLE: &str = "local pull request store is not registered";

fn store(window: &Window) -> Result<Arc<store::SqlStore>, IpcError> {
    window
        .try_state::<Arc<store::SqlStore>>()
        .map(|state| Arc::clone(state.inner()))
        .ok_or_else(|| Error::Ipc { detail: STORE_UNAVAILABLE.to_owned() }.into())
}

fn unresolved_thread_count_for_merge(
    _repo: &str,
    _id: &shared_types::LocalPullRequestId,
) -> Result<usize, LocalMergeRefusal> {
    Err(LocalMergeRefusal::ThreadStateUnavailable)
}

fn latest_local_check_verdict(
    _store: &store::SqlStore,
    _repo: &str,
    _id: &shared_types::LocalPullRequestId,
    _head_oid: &shared_types::LocalCommitOid,
) -> LocalCheckVerdict {
    LocalCheckVerdict::NotRun
}

#[tauri::command]
#[specta::specta]
pub async fn merge_local_pull_request(
    request: MergeLocalPullRequestRequest,
    window: Window,
) -> Result<MergeLocalPullRequestOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    let checks = latest_local_check_verdict(
        projection_store.as_ref(),
        &repo_path,
        &request.id,
        &request.expected_head_oid,
    );
    let unresolved_threads = match unresolved_thread_count_for_merge(&repo_path, &request.id) {
        Ok(count) => count,
        Err(reason) => return Ok(MergeLocalPullRequestOutcome::Refused { reason }),
    };
    let unresolved_threads = u64::try_from(unresolved_threads).map_err(|_| Error::Validation {
        reason: "unresolved local review thread count exceeds the IPC range".to_owned(),
    })?;
    let operation = workspace_runtime::mutations::MutationOperation::MergeLocalPullRequest {
        request,
        checks,
        unresolved_threads,
    };
    run_repository_mutation(None, repo_path, operation, None)
        .await?
        .into_merge_local_pull_request()
        .map_err(IpcError::from)
}
