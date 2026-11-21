use std::sync::Arc;

pub use gitvane_core::remote_consent::DeploymentConsentService;
use gitvane_core::remote_consent::{ConsentEnvironment, ConsentPreviewFailure};
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentList, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget,
};
use tauri::State;

use crate::error::IpcError;

pub fn preview_error(error: ConsentPreviewFailure) -> IpcError {
    match error {
        ConsentPreviewFailure::Operation(
            error @ (shared_errors::Error::RemoteDaemonArtifactUnavailable { .. }
            | shared_errors::Error::RemoteDaemonArtifactMissing { .. }
            | shared_errors::Error::RemoteDaemonArtifactIncompatible { .. }),
        ) => {
            crate::remote_connections::ipc_error(shared_errors::RemoteConnectError::Protocol(error))
        }
        ConsentPreviewFailure::Operation(error) => error.into(),
        ConsentPreviewFailure::Discovery(error) => crate::remote_connections::ipc_error(error),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_remote_deployment_consent(
    target: RemoteDeploymentTarget,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentRequest, IpcError> {
    let environment = ConsentEnvironment::discover()?;
    consent.inner().prepare(target, &environment).await.map_err(preview_error)
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_remote_worker_consent(
    target: RemoteDeploymentTarget,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentRequest, IpcError> {
    let environment = ConsentEnvironment::discover()?;
    consent.inner().prepare_resources(target, &environment).await.map_err(preview_error)
}

#[tauri::command]
#[specta::specta]
pub async fn grant_remote_deployment_consent(
    approved_request: RemoteDeploymentConsentRequest,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentGrant, IpcError> {
    consent.inner().approve(approved_request).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn revoke_remote_deployment_consent(
    target: RemoteDeploymentTarget,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<bool, IpcError> {
    consent
        .inner()
        .on_blocking(move |consent| consent.revoke(&target))
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_remote_deployment_consent(
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentList, IpcError> {
    consent.inner().on_blocking(DeploymentConsentService::list).await.map_err(IpcError::from)
}
