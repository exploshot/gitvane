use std::sync::Arc;

use shared_types::local_agent_review::{
    ListLocalAgentReviewsRequest, LocalAgentReviewAvailability, LocalAgentReviewListOutcome,
    LocalAgentReviewOutcome, LocalAgentSuggestionOutcome, LocalAgentSuggestionState,
    SettleLocalAgentSuggestionRequest, StartLocalAgentReviewRequest,
};
use tauri::State;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::local_agent_review;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_mutation, run_repository_workdir_operation,
};

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
static SUGGESTION_SETTLEMENT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn admitted_path(repository_path: String) -> Option<String> {
    run_repository_workdir_operation(repository_path, GitOperationKind::Read, |path| {
        path.to_str().map(str::to_owned).ok_or_else(|| shared_errors::Error::Validation {
            reason: NON_UTF8_REPOSITORY_PATH.to_owned(),
        })
    })
    .await
    .ok()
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
    let Some(path) = admitted_path(request.repository_path.clone()).await else {
        return Ok(LocalAgentReviewOutcome::Unavailable(
            LocalAgentReviewAvailability::RepositoryUnavailable,
        ));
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
    let Some(path) = admitted_path(request.repository_path).await else {
        return Ok(LocalAgentReviewListOutcome::Unavailable(
            LocalAgentReviewAvailability::RepositoryUnavailable,
        ));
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
    let Some(path) = admitted_path(request.repository_path).await else {
        return Ok(LocalAgentSuggestionOutcome::Unavailable(
            LocalAgentReviewAvailability::RepositoryUnavailable,
        ));
    };
    let suggestion = match local_agent_review::load_local_agent_suggestion(
        store.inner().as_ref(),
        &path,
        request.local_pull_request_id.as_str(),
        &request.suggestion_id,
    )
    .await
    {
        Ok(Some(suggestion)) if matches!(&suggestion.state, LocalAgentSuggestionState::Pending) => {
            suggestion
        }
        Ok(_) => {
            return Ok(LocalAgentSuggestionOutcome::Unavailable(
                LocalAgentReviewAvailability::SuggestionUnavailable,
            ));
        }
        Err(_) => {
            return Ok(LocalAgentSuggestionOutcome::Unavailable(
                LocalAgentReviewAvailability::StorageUnavailable,
            ));
        }
    };
    if request.accept {
        let id = request.local_pull_request_id.as_str().to_owned();
        let revision = request.expected_revision_oid.as_str().to_owned();
        let outcome = run_custom_repository_mutation(path, move |path, checkpoint| {
            checkpoint()?;
            let path = path.to_str().ok_or_else(|| shared_errors::Error::Validation {
                reason: NON_UTF8_REPOSITORY_PATH.to_owned(),
            })?;
            local_agent_review::accept_local_agent_suggestion(path, &id, &revision, &suggestion)
        })
        .await;
        match outcome {
            Ok(LocalAgentSuggestionOutcome::Accepted) => {
                match store::settle_local_agent_suggestion(
                    store.inner().as_ref(),
                    request.suggestion_id,
                    true,
                )
                .await
                {
                    Ok(true) => Ok(LocalAgentSuggestionOutcome::Accepted),
                    Ok(false) => Ok(LocalAgentSuggestionOutcome::Unavailable(
                        LocalAgentReviewAvailability::SuggestionUnavailable,
                    )),
                    Err(_) => Ok(LocalAgentSuggestionOutcome::Unavailable(
                        LocalAgentReviewAvailability::StorageUnavailable,
                    )),
                }
            }
            Ok(other) => Ok(other),
            Err(_) => Ok(LocalAgentSuggestionOutcome::Unavailable(
                LocalAgentReviewAvailability::RepositoryUnavailable,
            )),
        }
    } else {
        match store::settle_local_agent_suggestion(
            store.inner().as_ref(),
            request.suggestion_id,
            false,
        )
        .await
        {
            Ok(true) => Ok(LocalAgentSuggestionOutcome::Rejected),
            Ok(false) => Ok(LocalAgentSuggestionOutcome::Unavailable(
                LocalAgentReviewAvailability::SuggestionUnavailable,
            )),
            Err(_) => Ok(LocalAgentSuggestionOutcome::Unavailable(
                LocalAgentReviewAvailability::StorageUnavailable,
            )),
        }
    }
}
