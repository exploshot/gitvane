use std::sync::Arc;

use shared_types::local_agent_review::{
    ListLocalAgentReviewsRequest, LocalAgentReviewAvailability, LocalAgentReviewListOutcome,
    LocalAgentReviewOutcome, LocalAgentSuggestionOutcome, SettleLocalAgentSuggestionRequest,
    StartLocalAgentReviewRequest,
};
use tauri::{AppHandle, Manager, State};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::local_agent_review::{self, LocalReviewer};

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_mutation, run_repository_operation,
    run_repository_workdir_operation,
};
use gitvane_core::stack_journal::block_on;

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";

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
    services.local_reviewer_available().map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn start_local_agent_review(
    request: StartLocalAgentReviewRequest,
    services: State<'_, Arc<RunServices>>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<LocalAgentReviewOutcome, IpcError> {
    start_admitted_local_agent_review(services.inner().as_ref(), Arc::clone(store.inner()), request)
        .await
}

pub async fn start_admitted_local_agent_review(
    reviewer: &dyn LocalReviewer,
    store: Arc<store::SqlStore>,
    mut request: StartLocalAgentReviewRequest,
) -> Result<LocalAgentReviewOutcome, IpcError> {
    if let Err(error) =
        run_repository_operation(request.repository_path.clone(), GitOperationKind::Read, || Ok(()))
            .await
    {
        return Ok(LocalAgentReviewOutcome::Unavailable(classify_local_agent_review_admission(
            error,
        )?));
    }
    let path = match admitted_path(request.repository_path.clone()).await? {
        Ok(path) => path,
        Err(reason) => return Ok(LocalAgentReviewOutcome::Unavailable(reason)),
    };
    request.repository_path = path;
    let repository_path = request.repository_path.clone();
    let prepared =
        match run_repository_operation(repository_path.clone(), GitOperationKind::Read, move || {
            local_agent_review::prepare_local_agent_review(request)
        })
        .await
        {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(reason)) => return Ok(LocalAgentReviewOutcome::Unavailable(reason)),
            Err(error) => return unavailable_review(error),
        };
    let reviewed = reviewer.review(prepared.run_request()).await?;
    match run_repository_operation(repository_path, GitOperationKind::Read, move || {
        block_on(local_agent_review::complete_local_agent_review(
            store.as_ref(),
            prepared,
            Ok(reviewed),
        ))
    })
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(error) => unavailable_review(error),
    }
}

fn unavailable_review(error: IpcError) -> Result<LocalAgentReviewOutcome, IpcError> {
    classify_local_agent_review_operation_failure(error).map(LocalAgentReviewOutcome::Unavailable)
}

fn storage_failure(error: &shared_errors::Error) -> bool {
    match error {
        shared_errors::Error::Dispatch { source, .. } => storage_failure(source),
        shared_errors::Error::Store { .. } | shared_errors::Error::Migration { .. } => true,
        _ => false,
    }
}

pub fn classify_local_agent_review_operation_failure(
    error: IpcError,
) -> Result<LocalAgentReviewAvailability, IpcError> {
    match classify_local_agent_review_admission(error) {
        Ok(reason) => Ok(reason),
        Err(error) if error.source.as_deref().is_some_and(storage_failure) => {
            Ok(LocalAgentReviewAvailability::StorageUnavailable)
        }
        Err(error) => Err(error),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_local_agent_reviews(
    request: ListLocalAgentReviewsRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<LocalAgentReviewListOutcome, IpcError> {
    if let Err(error) =
        run_repository_operation(request.repository_path.clone(), GitOperationKind::Read, || Ok(()))
            .await
    {
        return Ok(LocalAgentReviewListOutcome::Unavailable(
            classify_local_agent_review_admission(error)?,
        ));
    }
    let path = match admitted_path(request.repository_path).await? {
        Ok(path) => path,
        Err(reason) => return Ok(LocalAgentReviewListOutcome::Unavailable(reason)),
    };
    let repository_path = path.clone();
    let local_pull_request_id = request.local_pull_request_id;
    let store = Arc::clone(store.inner());
    match run_repository_operation(path, GitOperationKind::Read, move || {
        block_on(local_agent_review::list_admitted_local_agent_reviews(
            store.as_ref(),
            &repository_path,
            local_pull_request_id.as_str(),
        ))
    })
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(error) => classify_local_agent_review_operation_failure(error)
            .map(LocalAgentReviewListOutcome::Unavailable),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn settle_local_agent_suggestion(
    request: SettleLocalAgentSuggestionRequest,
    store: State<'_, Arc<store::SqlStore>>,
    app: AppHandle,
) -> Result<LocalAgentSuggestionOutcome, IpcError> {
    let data_dir = match app.path().app_data_dir() {
        Ok(data_dir) => data_dir,
        Err(_) => {
            return Ok(LocalAgentSuggestionOutcome::Unavailable(
                LocalAgentReviewAvailability::StorageUnavailable,
            ));
        }
    };
    if let Err(error) =
        run_repository_operation(request.repository_path.clone(), GitOperationKind::Read, || Ok(()))
            .await
    {
        return Ok(LocalAgentSuggestionOutcome::Unavailable(
            classify_local_agent_review_admission(error)?,
        ));
    }
    let path = match admitted_path(request.repository_path.clone()).await? {
        Ok(path) => path,
        Err(reason) => return Ok(LocalAgentSuggestionOutcome::Unavailable(reason)),
    };
    let repository_path = path.clone();
    let store = Arc::clone(store.inner());
    match run_custom_repository_mutation(path, move |_, checkpoint| {
        checkpoint()?;
        let outcome = block_on(local_agent_review::settle_serialized_local_agent_suggestion(
            &data_dir,
            store.as_ref(),
            &repository_path,
            &request,
        ))?;
        checkpoint()?;
        Ok(outcome)
    })
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(error) => match classify_local_agent_review_admission(error) {
            Ok(reason) => Ok(LocalAgentSuggestionOutcome::Unavailable(reason)),
            Err(error) => Err(error),
        },
    }
}
