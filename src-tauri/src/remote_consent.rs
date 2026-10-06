use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use providers_remote::{
    DaemonDeploymentConsent, VerifiedDaemonArtifact, VerifiedResourceBundle,
    daemon_deployment_consent_request, discover_ssh_host_for_consent,
    resolve_ssh_deployment_target,
};
use shared_errors::RemoteConnectError;
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentList, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget,
};
use tauri::State;
use tokio::sync::Semaphore;

use crate::error::IpcError;

const PREVIEW_TTL: Duration = Duration::from_secs(300);
const MAX_PENDING_PREVIEWS: usize = 16;
const PREVIEW_UNAVAILABLE: &str = "remote deployment consent preview unavailable";
const PREVIEW_MISMATCH: &str = "remote deployment consent preview mismatch";
const PREVIEW_STATE_UNAVAILABLE: &str = "remote deployment consent preview state unavailable";
const CONSENT_MUTATION_STATE_UNAVAILABLE: &str =
    "remote deployment consent mutation state unavailable";

struct PendingPreview {
    request: RemoteDeploymentConsentRequest,
    created_at: Instant,
}

pub struct DeploymentConsentService {
    database: Arc<store::SqlStore>,
    artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    resource_dir: Option<PathBuf>,
    previews: Mutex<HashMap<String, PendingPreview>>,
    consent_mutations: Mutex<()>,
    preview_capacity: Arc<Semaphore>,
}

impl DeploymentConsentService {
    pub async fn preview(
        &self,
        target: RemoteDeploymentTarget,
    ) -> Result<RemoteDeploymentConsentRequest, IpcError> {
        let permit = Arc::clone(&self.preview_capacity).try_acquire_owned().map_err(|_| {
            shared_errors::Error::Validation { reason: PREVIEW_UNAVAILABLE.to_owned() }
        })?;
        let ssh_binary =
            crate::remote_connections::service::discover_ssh_binary().map_err(IpcError::from)?;
        let known_hosts = providers_remote::user_known_hosts()
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })
            .map_err(IpcError::from)?;
        let artifacts = self.artifacts.clone();
        let resolution_binary = ssh_binary.clone();
        let resolution_target = target.clone();
        let (resolved, request, _permit) = tokio::task::spawn_blocking(move || {
            let (resolved, request) =
                Self::resolved_request(&artifacts, &resolution_binary, resolution_target)?;
            Ok::<_, shared_errors::Error>((resolved, request, permit))
        })
        .await
        .map_err(|_| shared_errors::Error::Ipc {
            detail: "remote deployment consent task failed".to_owned(),
        })?
        .map_err(IpcError::from)?;
        let host = discover_ssh_host_for_consent(&target, &resolved, ssh_binary, known_hosts)
            .await
            .map_err(crate::remote_connections::ipc_error)?;
        let mut request = request
            .for_discovered_host(host.target(), host.uid(), host.runtime_base())
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })
            .map_err(IpcError::from)?;
        if let Some(directory) = &self.resource_dir {
            let directory = directory.clone();
            let target = host.target();
            let resources = tokio::task::spawn_blocking(move || {
                VerifiedResourceBundle::open(&directory, target)
                    .map(|bundle| bundle.consent_resources())
            })
            .await
            .map_err(|_| shared_errors::Error::Ipc { detail: PREVIEW_UNAVAILABLE.to_owned() })
            .map_err(IpcError::from)?
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })
            .map_err(IpcError::from)?;
            request = request
                .with_resources(resources)
                .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })
                .map_err(IpcError::from)?;
        }
        self.remember_preview(request.clone()).map_err(IpcError::from)?;
        Ok(request)
    }

    pub fn new(
        database: Arc<store::SqlStore>,
        artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
        resource_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            database,
            artifacts,
            resource_dir,
            previews: Mutex::new(HashMap::new()),
            consent_mutations: Mutex::new(()),
            preview_capacity: Arc::new(Semaphore::new(MAX_PENDING_PREVIEWS)),
        }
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

    fn remember_preview(
        &self,
        request: RemoteDeploymentConsentRequest,
    ) -> shared_errors::Result<()> {
        let mut previews = self.previews.lock().map_err(|_| shared_errors::Error::Ipc {
            detail: PREVIEW_STATE_UNAVAILABLE.to_owned(),
        })?;
        let now = Instant::now();
        previews.retain(|_, preview| now.duration_since(preview.created_at) < PREVIEW_TTL);
        let key = request.consent_key();
        if !previews.contains_key(&key) && previews.len() >= MAX_PENDING_PREVIEWS {
            return Err(shared_errors::Error::Validation {
                reason: PREVIEW_UNAVAILABLE.to_owned(),
            });
        }
        previews.insert(key, PendingPreview { request, created_at: now });
        Ok(())
    }

    pub fn grant(
        &self,
        approved_request: RemoteDeploymentConsentRequest,
    ) -> shared_errors::Result<RemoteDeploymentConsentGrant> {
        self.grant_with_record(approved_request, |database, request| {
            store::record_remote_deployment_consent(database, store::DurableGrantee::Gui, request)
        })
    }

    fn grant_with_record<F>(
        &self,
        approved_request: RemoteDeploymentConsentRequest,
        record: F,
    ) -> shared_errors::Result<RemoteDeploymentConsentGrant>
    where
        F: FnOnce(
            &store::SqlStore,
            &RemoteDeploymentConsentRequest,
        ) -> shared_errors::Result<RemoteDeploymentConsentGrant>,
    {
        let _mutation = self.consent_mutations.lock().map_err(|_| shared_errors::Error::Ipc {
            detail: CONSENT_MUTATION_STATE_UNAVAILABLE.to_owned(),
        })?;
        let request = {
            let mut previews = self.previews.lock().map_err(|_| shared_errors::Error::Ipc {
                detail: PREVIEW_STATE_UNAVAILABLE.to_owned(),
            })?;
            let now = Instant::now();
            previews.retain(|_, preview| now.duration_since(preview.created_at) < PREVIEW_TTL);
            let key = approved_request.consent_key();
            let preview = previews.get(&key).ok_or_else(|| shared_errors::Error::Validation {
                reason: PREVIEW_UNAVAILABLE.to_owned(),
            })?;
            if preview.request != approved_request {
                return Err(shared_errors::Error::Validation {
                    reason: PREVIEW_MISMATCH.to_owned(),
                });
            }
            previews
                .remove(&key)
                .ok_or_else(|| shared_errors::Error::Ipc {
                    detail: PREVIEW_STATE_UNAVAILABLE.to_owned(),
                })?
                .request
        };
        record(self.database.as_ref(), &request)
    }

    pub fn revoke(&self, target: &RemoteDeploymentTarget) -> shared_errors::Result<bool> {
        let _mutation = self.consent_mutations.lock().map_err(|_| shared_errors::Error::Ipc {
            detail: CONSENT_MUTATION_STATE_UNAVAILABLE.to_owned(),
        })?;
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
    approved_request: RemoteDeploymentConsentRequest,
    consent: State<'_, Arc<DeploymentConsentService>>,
) -> Result<RemoteDeploymentConsentGrant, IpcError> {
    let consent = Arc::clone(consent.inner());
    tokio::task::spawn_blocking(move || consent.grant(approved_request))
        .await
        .map_err(|_| shared_errors::Error::Ipc {
            detail: "remote deployment consent task failed".to_owned(),
        })?
        .map_err(IpcError::from)
}

#[cfg(test)]
#[path = "../tests/private/remote_consent.rs"]
mod tests;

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
