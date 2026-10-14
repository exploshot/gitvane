use crate::error::IpcError;
use crate::ipc::dispatch;
use shared_types::JobId;
use workspace_runtime::guest_layers::{self, GuestLayerStatus};

#[tauri::command]
#[specta::specta]
pub async fn get_guest_layer_status(job: JobId) -> Result<Vec<GuestLayerStatus>, IpcError> {
    let root = workspace_runtime::data_dir::app_data_dir().map_err(IpcError::from)?;
    dispatch::scheduler()
        .map_err(IpcError::from)?
        .run_background_async(job, move |context| async move {
            guest_layers::status_with_progress(&root, context).await
        })
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_guest_layer(name: String, job: JobId) -> Result<GuestLayerStatus, IpcError> {
    let root = workspace_runtime::data_dir::app_data_dir().map_err(IpcError::from)?;
    let scheduler = dispatch::scheduler().map_err(IpcError::from)?.runtime_clone();
    let fetcher = std::sync::Arc::new(
        providers::guest_layers::GuestLayerFetcher::new().map_err(IpcError::from)?,
    );
    guest_layers::schedule_fetch(&scheduler, root, name, job, fetcher).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_guest_layer(name: Option<String>, job: JobId) -> Result<usize, IpcError> {
    let root = workspace_runtime::data_dir::app_data_dir().map_err(IpcError::from)?;
    let scheduler = dispatch::scheduler().map_err(IpcError::from)?.runtime_clone();
    guest_layers::schedule_remove(&scheduler, root, name, job).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn prune_guest_layers(job: JobId) -> Result<usize, IpcError> {
    let root = workspace_runtime::data_dir::app_data_dir().map_err(IpcError::from)?;
    let scheduler = dispatch::scheduler().map_err(IpcError::from)?.runtime_clone();
    guest_layers::schedule_prune(&scheduler, root, job).await.map_err(IpcError::from)
}
