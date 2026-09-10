use std::sync::Arc;

use providers_remote::{
    daemon_deployment_consent_request, DaemonDeploymentConsent, VerifiedDaemonArtifact,
};
use shared_errors::RemoteConnectError;
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentList, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget,
};
use tauri::State;

use crate::error::IpcError;

pub struct DeploymentConsentService {
    database: Arc<store::StoreHandle>,
    artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
}

impl DeploymentConsentService {
    pub fn new(
        database: Arc<store::StoreHandle>,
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
        daemon_deployment_consent_request(target, &self.artifacts)
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })
    }

    pub fn grant(
        &self,
        target: RemoteDeploymentTarget,
    ) -> shared_errors::Result<RemoteDeploymentConsentGrant> {
        let request = self.request(target)?;
        store::record_remote_deployment_consent(self.database.as_ref(), &request)
    }

    pub fn revoke(&self, target: &RemoteDeploymentTarget) -> shared_errors::Result<bool> {
        store::remove_remote_deployment_consent(self.database.as_ref(), &target.consent_key())
    }

    pub fn list(&self) -> shared_errors::Result<RemoteDeploymentConsentList> {
        let load = store::list_remote_deployment_consent(self.database.as_ref())?;
        Ok(RemoteDeploymentConsentList::new(load.grants, load.recoveries.len()))
    }
}

impl DaemonDeploymentConsent for DeploymentConsentService {
    fn authorize(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> Result<(), RemoteConnectError> {
        let grant =
            store::get_remote_deployment_consent(self.database.as_ref(), &request.consent_key())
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
    Ok(consent.inner().grant(target)?)
}

#[tauri::command]
#[specta::specta]
pub async fn revoke_remote_deployment_consent(
    target: RemoteDeploymentTarget,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<bool, IpcError> {
    Ok(consent.inner().revoke(&target)?)
}

#[tauri::command]
#[specta::specta]
pub async fn list_remote_deployment_consent(
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentList, IpcError> {
    Ok(consent.inner().list()?)
}
