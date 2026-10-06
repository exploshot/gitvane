use std::sync::Arc;

use shared_types::local_agent_review::{
    ListLocalAgentReviewsRequest, LocalAgentReviewAvailability, LocalAgentReviewListOutcome,
    LocalAgentReviewOutcome, LocalAgentSuggestionOutcome, SettleLocalAgentSuggestionRequest,
    StartLocalAgentReviewRequest,
};
use tauri::State;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::local_agent_review;

use crate::error::IpcError;
use crate::ipc::dispatch::{GitOperationKind, run_repository_workdir_operation};

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
static SUGGESTION_SETTLEMENT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn classify_local_agent_review_admission(
    error: IpcError,
) -> Result<LocalAgentReviewAvailability, IpcError> {
    match error.source.as_deref().and_then(local_agent_review::admission_unavailability) {
        Some(reason) => Ok(reason),
        None => Err(error),
    }
}

async fn admitted_path(
    repository_path: String,
) -> Result<Result<String, LocalAgentReviewAvailability>, IpcError> {
    match run_repository_workdir_operation(repository_path, GitOperationKind::Read, |path| {
        path.to_str().map(str::to_owned).ok_or_else(|| shared_errors::Error::Validation {
            reason: NON_UTF8_REPOSITORY_PATH.to_owned(),
        })
    })
    .await
    {
        Ok(path) => Ok(Ok(path)),
        Err(error) => classify_local_agent_review_admission(error).map(Err),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_local_agent_review_capability(
    services: State<'_, Arc<RunServices>>,
) -> Result<bool, IpcError> {
    Ok(services.local_reviewer_available())
}

#[tauri::command]
#[specta::specta]
pub async fn start_local_agent_review(
    mut request: StartLocalAgentReviewRequest,
    services: State<'_, Arc<RunServices>>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<LocalAgentReviewOutcome, IpcError> {
    let path = match admitted_path(request.repository_path.clone()).await? {
        Ok(path) => path,
        Err(reason) => return Ok(LocalAgentReviewOutcome::Unavailable(reason)),
    };
    request.repository_path = path;
    match local_agent_review::start_local_agent_review(
        services.inner().as_ref(),
        store.inner().as_ref(),
        request,
    )
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(_) => Ok(LocalAgentReviewOutcome::Unavailable(
            LocalAgentReviewAvailability::StorageUnavailable,
        )),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_local_agent_reviews(
    request: ListLocalAgentReviewsRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<LocalAgentReviewListOutcome, IpcError> {
    let path = match admitted_path(request.repository_path).await? {
        Ok(path) => path,
        Err(reason) => return Ok(LocalAgentReviewListOutcome::Unavailable(reason)),
    };
    match local_agent_review::list_local_agent_reviews(
        store.inner().as_ref(),
        &path,
        request.local_pull_request_id.as_str(),
    )
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(_) => Ok(LocalAgentReviewListOutcome::Unavailable(
            LocalAgentReviewAvailability::StorageUnavailable,
        )),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn settle_local_agent_suggestion(
    request: SettleLocalAgentSuggestionRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<LocalAgentSuggestionOutcome, IpcError> {
    let _settlement = SUGGESTION_SETTLEMENT.lock().await;
    let path = match admitted_path(request.repository_path.clone()).await? {
        Ok(path) => path,
        Err(reason) => return Ok(LocalAgentSuggestionOutcome::Unavailable(reason)),
    };
    Ok(local_agent_review::settle_local_agent_suggestion(store.inner().as_ref(), &path, &request)
        .await?)
}
