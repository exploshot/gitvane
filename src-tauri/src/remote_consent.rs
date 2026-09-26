use std::sync::Arc;

use providers_remote::{
    daemon_deployment_consent_request, resolve_ssh_deployment_target, DaemonDeploymentConsent,
    VerifiedDaemonArtifact,
};
use shared_errors::RemoteConnectError;
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentList, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget,
};
use tauri::State;

use crate::error::IpcError;

pub struct DeploymentConsentService {
    database: Arc<store::SqlStore>,
    artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
}

impl DeploymentConsentService {
    pub fn new(
        database: Arc<store::SqlStore>,
        artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    ) -> Self {
        Self { database, artifacts }
    }

    pub fn request(
        &self,
        target: RemoteDeploymentTarget,
    ) -> shared_errors::Result<RemoteDeploymentConsentRequest> {
        if self.artifacts.is_empty() {
            return Err(shared_errors::Error::RemoteDaemonArtifactUnavailable);
        }
        let ssh_binary = crate::remote_connection_service::discover_ssh_binary()?;
        let target = resolve_ssh_deployment_target(&ssh_binary, &target)
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
        daemon_deployment_consent_request(target, &self.artifacts)
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })
    }

    pub fn grant(
        &self,
        target: RemoteDeploymentTarget,
    ) -> shared_errors::Result<RemoteDeploymentConsentGrant> {
        let request = daemon_deployment_consent_request(target, &self.artifacts)
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
        store::record_remote_deployment_consent(
            self.database.as_ref(),
            store::DurableGrantee::Gui,
            &request,
        )
    }

    pub fn revoke(&self, target: &RemoteDeploymentTarget) -> shared_errors::Result<bool> {
        store::remove_remote_deployment_consent(
            self.database.as_ref(),
            store::DurableGrantee::Gui,
            &target.consent_key(),
        )
    }

    pub fn list(&self) -> shared_errors::Result<RemoteDeploymentConsentList> {
        let load = store::list_remote_deployment_consent(
            self.database.as_ref(),
            store::DurableGrantee::Gui,
        )?;
        Ok(RemoteDeploymentConsentList::new(load.grants, load.recoveries.len()))
    }
}

impl DaemonDeploymentConsent for DeploymentConsentService {
    fn evaluate(&self, request: &RemoteDeploymentConsentRequest) -> Result<(), RemoteConnectError> {
        let ssh_binary = crate::remote_connection_service::discover_ssh_binary()
            .map_err(|_| RemoteConnectError::ConsentUnreadable)?;
        let target = RemoteDeploymentTarget::new(
            request.host().to_owned(),
            request.user().map(str::to_owned),
            request.port(),
        )?;
        let resolved = resolve_ssh_deployment_target(&ssh_binary, &target)?;
        let request = RemoteDeploymentConsentRequest::new(resolved, request.artifacts().to_vec())?;
        let grant = store::get_remote_deployment_consent(
            self.database.as_ref(),
            store::DurableGrantee::Gui,
            &request.consent_key(),
        )
        .map_err(|_| RemoteConnectError::ConsentUnreadable)?
        .ok_or(RemoteConnectError::ConsentMissing)?;
        if !grant.authorizes(request) {
            return Err(RemoteConnectError::ConsentArtifactUnapproved);
        }
        Ok(())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_remote_deployment_consent(
    target: RemoteDeploymentTarget,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentRequest, IpcError> {
    Ok(consent.inner().request(target)?)
}

#[tauri::command]
#[specta::specta]
pub async fn grant_remote_deployment_consent(
    target: RemoteDeploymentTarget,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentGrant, IpcError> {
    let consent = Arc::clone(consent.inner());
    tokio::task::spawn_blocking(move || consent.grant(target))
        .await
        .map_err(|_| shared_errors::Error::Ipc {
            detail: "remote deployment consent task failed".to_owned(),
        })?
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
        .map_err(|_| shared_errors::Error::Ipc {
            detail: "remote deployment consent task failed".to_owned(),
        })?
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
        .map_err(|_| shared_errors::Error::Ipc {
            detail: "remote deployment consent task failed".to_owned(),
        })?
        .map_err(IpcError::from)
}
