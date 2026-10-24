use crate::error::IpcError;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::user_guest_layer::{
    USER_LAYER_BUILD_PROGRESS_EVENT, UserLayerBuildProgress, UserLayerBuildRequest, UserLayerStatus,
};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

#[tauri::command]
#[specta::specta]
pub async fn get_user_layer_status(app: AppHandle) -> Result<Vec<UserLayerStatus>, IpcError> {
    let data_dir = app.path().app_data_dir().map_err(|_| unavailable())?;
    workspace_runtime::user_layers::status(&data_dir).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn build_user_layer(
    request: UserLayerBuildRequest,
    app: AppHandle,
) -> Result<UserLayerStatus, IpcError> {
    request.validate().map_err(IpcError::from)?;
    workspace_runtime::guest_layers::pinned_artifact(
        workspace_runtime::guest_layers::host_architecture().map_err(IpcError::from)?,
        workspace_runtime::user_layers::NIX_BUILDER_LAYER_NAME,
    )
    .map_err(IpcError::from)?;
    let resource_dir = gitvane_core::agent_run_setup::resolve_gui_resource_directory(
        app.path().resource_dir(),
        gitvane_core::agent_run_setup::discover_daemon_resource_directory,
    )
    .map_err(IpcError::from)?;
    let data_dir = app.path().app_data_dir().map_err(|_| unavailable())?;
    let progress_app = app.clone();
    let publish = Arc::new(move |progress: UserLayerBuildProgress| {
        progress_app
            .emit(USER_LAYER_BUILD_PROGRESS_EVENT, progress)
            .map_err(|error| Error::Ipc { detail: error.to_string() })
    });
    gitvane_core::user_layers::build_with_progress(&resource_dir, &data_dir, request, publish)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn activate_user_layer(
    name: String,
    app: AppHandle,
) -> Result<UserLayerStatus, IpcError> {
    let data_dir = app.path().app_data_dir().map_err(|_| unavailable())?;
    workspace_runtime::user_layers::activate(&data_dir, &name).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_user_layer(name: String, app: AppHandle) -> Result<(), IpcError> {
    let data_dir = app.path().app_data_dir().map_err(|_| unavailable())?;
    workspace_runtime::user_layers::remove(&data_dir, &name).await.map_err(IpcError::from)
}

fn unavailable() -> IpcError {
    IpcError::from(Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    })
}
