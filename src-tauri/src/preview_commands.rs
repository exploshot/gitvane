use std::sync::Arc;

use shared_types::preview::{
    PreviewIdentity, PreviewIdentityOutcome, PreviewLocalAuthorization, PreviewProposalLayer,
    PreviewSessionOutcome, PreviewSettingsOutcome, PreviewStartOutcome, PreviewUnavailable,
    StartPreviewRequest,
};
use shared_types::repository_configuration::ResolutionContext;
use tauri::State;
use workspace_runtime::preview::PreviewService;

use crate::error::IpcError;
use crate::ipc::dispatch::{GitOperationKind, run_repository_operation};

#[tauri::command]
#[specta::specta]
pub async fn save_preview_proposal(
    identity: PreviewIdentity,
    layers: Vec<PreviewProposalLayer>,
    context: ResolutionContext,
    service: State<'_, Arc<PreviewService>>,
) -> Result<(), IpcError> {
    service.save_proposals(identity, layers, context).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn authorize_preview_configuration(
    identity: PreviewIdentity,
    authorization: PreviewLocalAuthorization,
    service: State<'_, Arc<PreviewService>>,
) -> Result<(), IpcError> {
    service.authorize(identity, authorization).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_preview_configuration(
    identity: PreviewIdentity,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewSettingsOutcome, IpcError> {
    match service.settings(identity) {
        Ok(Some(settings)) => Ok(PreviewSettingsOutcome::Settings(Box::new(settings))),
        Ok(None) => Ok(PreviewSettingsOutcome::Unavailable(PreviewUnavailable::Configuration)),
        Err(_) => Ok(PreviewSettingsOutcome::Unavailable(PreviewUnavailable::Storage)),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_preview_identity(
    repository_path: String,
    pull_request_id: String,
    revision: String,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewIdentityOutcome, IpcError> {
    let path = repository_path.clone();
    let common = run_repository_operation(repository_path, GitOperationKind::Read, move || {
        git_engine::repository_identity(&path)
    })
    .await;
    match common {
        Ok(common) => Ok(service.resolve_identity(&common, &pull_request_id, &revision).await),
        Err(_) => Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository)),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn start_preview(
    request: StartPreviewRequest,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewStartOutcome, IpcError> {
    if request.validate().is_err() {
        return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Repository));
    }
    if run_repository_operation(request.repository_path.clone(), GitOperationKind::Read, || Ok(()))
        .await
        .is_err()
    {
        return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Repository));
    }
    service.start(request).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_preview_session(
    identity: PreviewIdentity,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewSessionOutcome, IpcError> {
    service.session(identity).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn stop_preview(
    identity: PreviewIdentity,
    generation: u64,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewSessionOutcome, IpcError> {
    service.stop(identity, generation).map_err(IpcError::from)
}
