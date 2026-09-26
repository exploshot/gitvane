use std::sync::Arc;

use providers_remote::{
    daemon_deployment_consent_request, discover_ssh_host_for_consent,
    resolve_ssh_deployment_target, DaemonDeploymentConsent, VerifiedDaemonArtifact,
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
    pub async fn preview(
        &self,
        target: RemoteDeploymentTarget,
    ) -> Result<RemoteDeploymentConsentRequest, IpcError> {
        let ssh_binary =
            crate::remote_connections::service::discover_ssh_binary().map_err(IpcError::from)?;
        let known_hosts = providers_remote::user_known_hosts()
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })
            .map_err(IpcError::from)?;
        let artifacts = self.artifacts.clone();
        let resolution_binary = ssh_binary.clone();
        let resolution_target = target.clone();
        let (resolved, request) = tokio::task::spawn_blocking(move || {
            Self::resolved_request(&artifacts, &resolution_binary, resolution_target)
        })
        .await
        .map_err(|_| shared_errors::Error::Ipc {
            detail: "remote deployment consent task failed".to_owned(),
        })?
        .map_err(IpcError::from)?;
        let host = discover_ssh_host_for_consent(&target, &resolved, ssh_binary, known_hosts)
            .await
            .map_err(crate::remote_connections::ipc_error)?;
        request
            .for_discovered_host(host.target(), host.uid(), host.runtime_base())
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })
            .map_err(IpcError::from)
    }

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
        let ssh_binary = crate::remote_connections::service::discover_ssh_binary()?;
        Self::resolved_request(&self.artifacts, &ssh_binary, target).map(|(_, request)| request)
    }

    fn resolved_request(
        artifacts: &[Arc<VerifiedDaemonArtifact>],
        ssh_binary: &std::path::Path,
        target: RemoteDeploymentTarget,
    ) -> shared_errors::Result<(RemoteDeploymentTarget, RemoteDeploymentConsentRequest)> {
        if artifacts.is_empty() {
            return Err(shared_errors::Error::RemoteDaemonArtifactUnavailable);
        }
        let target = resolve_ssh_deployment_target(ssh_binary, &target)
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
        let request = daemon_deployment_consent_request(target.clone(), artifacts)
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
        Ok((target, request))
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
    consent.inner().preview(target).await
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
