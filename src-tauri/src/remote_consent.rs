use std::sync::Arc;

use gitvane_core::remote_consent::ConsentPreviewFailure;
pub use gitvane_core::remote_consent::DeploymentConsentService;
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentList, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget,
};
use tauri::State;

use crate::error::IpcError;

const CONSENT_TASK_FAILED: &str = "remote deployment consent task failed";

pub fn preview_error(error: ConsentPreviewFailure) -> IpcError {
    match error {
        ConsentPreviewFailure::Operation(
            error @ (shared_errors::Error::RemoteDaemonArtifactUnavailable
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
    let ssh_binary = crate::remote_connections::service::discover_ssh_binary()?;
    let known_hosts = providers_remote::user_known_hosts()
        .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
    consent.inner().preview(target, ssh_binary, known_hosts).await.map_err(preview_error)
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_remote_worker_consent(
    target: RemoteDeploymentTarget,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentRequest, IpcError> {
    let ssh_binary = crate::remote_connections::service::discover_ssh_binary()?;
    let known_hosts = providers_remote::user_known_hosts()
        .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
    consent.inner().preview_resources(target, ssh_binary, known_hosts).await.map_err(preview_error)
}

#[tauri::command]
#[specta::specta]
pub async fn grant_remote_deployment_consent(
    approved_request: RemoteDeploymentConsentRequest,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentGrant, IpcError> {
    let consent = Arc::clone(consent.inner());
    tokio::task::spawn_blocking(move || consent.grant(approved_request))
        .await
        .map_err(|_| shared_errors::Error::Ipc { detail: CONSENT_TASK_FAILED.to_owned() })?
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn revoke_remote_deployment_consent(
    target: RemoteDeploymentTarget,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<bool, IpcError> {
    let consent = Arc::clone(consent.inner());
    tokio::task::spawn_blocking(move || consent.revoke(&target))
        .await
        .map_err(|_| shared_errors::Error::Ipc { detail: CONSENT_TASK_FAILED.to_owned() })?
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_remote_deployment_consent(
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentList, IpcError> {
    let consent = Arc::clone(consent.inner());
    tokio::task::spawn_blocking(move || consent.list())
        .await
        .map_err(|_| shared_errors::Error::Ipc { detail: CONSENT_TASK_FAILED.to_owned() })?
        .map_err(IpcError::from)
}
