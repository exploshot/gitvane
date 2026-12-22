use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers_remote::{
    DaemonDeploymentConsent, RejectedDaemonArtifact, VerifiedDaemonArtifact,
    VerifiedResourceBundle, daemon_artifact_unavailability, daemon_deployment_consent_request,
    discover_ssh_host_for_consent, resolve_ssh_deployment_target, select_daemon_artifact,
};
use shared_errors::{DaemonArtifactSearch, Error, RemoteConnectError, Result};
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentList, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget, ResourceBundleStatus,
};
use tokio::sync::Semaphore;
use tokio::time::Instant;

const PREVIEW_TTL: Duration = Duration::from_secs(300);
const MAX_PENDING_PREVIEWS: usize = 16;
const PREVIEW_UNAVAILABLE: &str = "remote deployment consent preview unavailable";
const PREVIEW_MISMATCH: &str = "remote deployment consent preview mismatch";
const PREVIEW_STATE_UNAVAILABLE: &str = "remote deployment consent preview state unavailable";
const CONSENT_MUTATION_STATE_UNAVAILABLE: &str =
    "remote deployment consent mutation state unavailable";
const PREVIEW_TASK_FAILED: &str = "remote deployment consent task failed";

#[derive(Debug)]
pub enum ConsentPreviewFailure {
    Operation(Error),
    Discovery(RemoteConnectError),
}

impl From<Error> for ConsentPreviewFailure {
    fn from(error: Error) -> Self {
        Self::Operation(error)
    }
}

impl From<RemoteConnectError> for ConsentPreviewFailure {
    fn from(error: RemoteConnectError) -> Self {
        Self::Discovery(error)
    }
}

pub struct ConsentEnvironment {
    ssh_binary: PathBuf,
    known_hosts: PathBuf,
}

impl ConsentEnvironment {
    pub fn new(ssh_binary: PathBuf, known_hosts: PathBuf) -> Self {
        Self { ssh_binary, known_hosts }
    }

    pub fn discover() -> Result<Self> {
        let ssh_binary = crate::remote_connections::discover_ssh_binary()?;
        let known_hosts = providers_remote::user_known_hosts()
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        Ok(Self { ssh_binary, known_hosts })
    }
}

struct PendingPreview {
    request: RemoteDeploymentConsentRequest,
    created_at: Instant,
}

pub struct DeploymentConsentService {
    database: Arc<store::SqlStore>,
    artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    rejected_artifacts: Vec<RejectedDaemonArtifact>,
    artifact_search: DaemonArtifactSearch,
    resource_dir: Option<PathBuf>,
    grantee: store::DurableGrantee,
    previews: Mutex<HashMap<String, PendingPreview>>,
    consent_mutations: Mutex<()>,
    connection_grants: Mutex<HashMap<String, RemoteDeploymentConsentGrant>>,
    preview_capacity: Arc<Semaphore>,
}

impl DeploymentConsentService {
    pub fn new(
        database: Arc<store::SqlStore>,
        artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
        resource_dir: Option<PathBuf>,
        grantee: store::DurableGrantee,
    ) -> Self {
        Self {
            database,
            artifacts,
            rejected_artifacts: Vec::new(),
            artifact_search: DaemonArtifactSearch::default(),
            resource_dir,
            grantee,
            previews: Mutex::new(HashMap::new()),
            consent_mutations: Mutex::new(()),
            connection_grants: Mutex::new(HashMap::new()),
            preview_capacity: Arc::new(Semaphore::new(MAX_PENDING_PREVIEWS)),
        }
    }

    pub fn with_rejected_artifacts(mut self, rejected: Vec<RejectedDaemonArtifact>) -> Self {
        self.rejected_artifacts = rejected;
        self
    }

    pub fn with_artifact_search(mut self, search: DaemonArtifactSearch) -> Self {
        self.artifact_search = search;
        self
    }

    pub fn request(
        &self,
        target: RemoteDeploymentTarget,
        ssh_binary: &Path,
    ) -> std::result::Result<RemoteDeploymentConsentRequest, ConsentPreviewFailure> {
        Self::resolved_request(
            &self.artifacts,
            &self.rejected_artifacts,
            &self.artifact_search,
            ssh_binary,
            target,
        )
        .map(|(_, request)| request)
    }

    fn resolved_request(
        artifacts: &[Arc<VerifiedDaemonArtifact>],
        rejected: &[RejectedDaemonArtifact],
        search: &DaemonArtifactSearch,
        ssh_binary: &Path,
        target: RemoteDeploymentTarget,
    ) -> std::result::Result<
        (RemoteDeploymentTarget, RemoteDeploymentConsentRequest),
        ConsentPreviewFailure,
    > {
        if artifacts.is_empty() {
            return Err(daemon_artifact_unavailability(rejected, search).into());
        }
        let target = resolve_ssh_deployment_target(ssh_binary, &target)
            .map_err(ConsentPreviewFailure::Discovery)?;
        let request = daemon_deployment_consent_request(target.clone(), artifacts)
            .map_err(ConsentPreviewFailure::Discovery)?;
        Ok((target, request))
    }

    pub async fn preview(
        &self,
        target: RemoteDeploymentTarget,
        ssh_binary: PathBuf,
        known_hosts: PathBuf,
    ) -> std::result::Result<RemoteDeploymentConsentRequest, ConsentPreviewFailure> {
        let request = self.discover_request(target, ssh_binary, known_hosts, false).await?;
        self.remember_preview(request.clone())?;
        Ok(request)
    }

    pub async fn preview_resources(
        &self,
        target: RemoteDeploymentTarget,
        ssh_binary: PathBuf,
        known_hosts: PathBuf,
    ) -> std::result::Result<RemoteDeploymentConsentRequest, ConsentPreviewFailure> {
        let request = self.discover_request(target, ssh_binary, known_hosts, true).await?;
        self.remember_preview(request.clone())?;
        Ok(request)
    }

    async fn discover_request(
        &self,
        target: RemoteDeploymentTarget,
        ssh_binary: PathBuf,
        known_hosts: PathBuf,
        include_resources: bool,
    ) -> std::result::Result<RemoteDeploymentConsentRequest, ConsentPreviewFailure> {
        let permit = Arc::clone(&self.preview_capacity)
            .try_acquire_owned()
            .map_err(|_| Error::Validation { reason: PREVIEW_UNAVAILABLE.to_owned() })?;
        let artifacts = self.artifacts.clone();
        let rejected = self.rejected_artifacts.clone();
        let search = self.artifact_search.clone();
        let resolution_binary = ssh_binary.clone();
        let resolution_target = target.clone();
        let (resolved, request, _permit) = tokio::task::spawn_blocking(move || {
            let (resolved, request) = Self::resolved_request(
                &artifacts,
                &rejected,
                &search,
                &resolution_binary,
                resolution_target,
            )?;
            Ok::<_, ConsentPreviewFailure>((resolved, request, permit))
        })
        .await
        .map_err(|_| Error::Ipc { detail: PREVIEW_TASK_FAILED.to_owned() })??;
        let host = discover_ssh_host_for_consent(&target, &resolved, ssh_binary, known_hosts, &[])
            .await
            .map_err(ConsentPreviewFailure::Discovery)?;
        select_daemon_artifact(&self.artifacts, &self.rejected_artifacts, host.target())
            .map_err(ConsentPreviewFailure::Discovery)?;
        let request = request
            .for_discovered_host(host.target(), host.uid(), host.runtime_base())
            .and_then(|request| request.with_host_keys(host.host_keys().to_vec()))
            .map_err(ConsentPreviewFailure::Discovery)?;
        let (status, resources) = if let Some(directory) = &self.resource_dir {
            let directory = directory.clone();
            let target = host.target();
            tokio::task::spawn_blocking(move || {
                match VerifiedResourceBundle::inspect(&directory, target) {
                    Ok(bundle) => (
                        ResourceBundleStatus::Available,
                        include_resources.then(|| bundle.consent_resources()),
                    ),
                    Err(status) => (status, None),
                }
            })
            .await
            .map_err(|_| Error::Ipc { detail: PREVIEW_UNAVAILABLE.to_owned() })?
        } else {
            (ResourceBundleStatus::Missing, None)
        };
        let request = request.with_resource_bundle_status(status);
        match resources {
            Some(resources) => request.with_resources(resources).map_err(Into::into),
            None => Ok(request),
        }
    }

    pub async fn grant_revalidated(
        &self,
        approved_request: RemoteDeploymentConsentRequest,
        original_target: RemoteDeploymentTarget,
        ssh_binary: PathBuf,
        known_hosts: PathBuf,
    ) -> std::result::Result<RemoteDeploymentConsentGrant, ConsentPreviewFailure> {
        let fresh_request = self
            .discover_request(
                original_target,
                ssh_binary,
                known_hosts,
                !approved_request.resources().is_empty(),
            )
            .await?;
        if fresh_request != approved_request {
            return Err(Error::Validation { reason: PREVIEW_MISMATCH.to_owned() }.into());
        }
        let _mutation = self
            .consent_mutations
            .lock()
            .map_err(|_| Error::Ipc { detail: CONSENT_MUTATION_STATE_UNAVAILABLE.to_owned() })?;
        store::record_remote_deployment_consent(
            self.database.as_ref(),
            self.grantee,
            &approved_request,
        )
        .map_err(ConsentPreviewFailure::Operation)
    }

    fn remember_preview(&self, request: RemoteDeploymentConsentRequest) -> Result<()> {
        let mut previews = self
            .previews
            .lock()
            .map_err(|_| Error::Ipc { detail: PREVIEW_STATE_UNAVAILABLE.to_owned() })?;
        let now = Instant::now();
        previews.retain(|_, preview| now.duration_since(preview.created_at) < PREVIEW_TTL);
        let key = request.consent_key();
        if !previews.contains_key(&key) && previews.len() >= MAX_PENDING_PREVIEWS {
            return Err(Error::Validation { reason: PREVIEW_UNAVAILABLE.to_owned() });
        }
        previews.insert(key, PendingPreview { request, created_at: now });
        Ok(())
    }

    pub fn grant(
        &self,
        approved_request: RemoteDeploymentConsentRequest,
    ) -> Result<RemoteDeploymentConsentGrant> {
        let _mutation = self
            .consent_mutations
            .lock()
            .map_err(|_| Error::Ipc { detail: CONSENT_MUTATION_STATE_UNAVAILABLE.to_owned() })?;
        let request = {
            let mut previews = self
                .previews
                .lock()
                .map_err(|_| Error::Ipc { detail: PREVIEW_STATE_UNAVAILABLE.to_owned() })?;
            let now = Instant::now();
            previews.retain(|_, preview| now.duration_since(preview.created_at) < PREVIEW_TTL);
            let key = approved_request.consent_key();
            let preview = previews
                .get(&key)
                .ok_or_else(|| Error::Validation { reason: PREVIEW_UNAVAILABLE.to_owned() })?;
            if preview.request != approved_request {
                return Err(Error::Validation { reason: PREVIEW_MISMATCH.to_owned() });
            }
            previews
                .remove(&key)
                .ok_or_else(|| Error::Ipc { detail: PREVIEW_STATE_UNAVAILABLE.to_owned() })?
                .request
        };
        store::record_remote_deployment_consent(self.database.as_ref(), self.grantee, &request)
    }

    pub async fn prepare(
        &self,
        target: RemoteDeploymentTarget,
        environment: &ConsentEnvironment,
    ) -> std::result::Result<RemoteDeploymentConsentRequest, ConsentPreviewFailure> {
        self.preview(target, environment.ssh_binary.clone(), environment.known_hosts.clone()).await
    }

    pub async fn on_blocking<T: Send + 'static>(
        self: &Arc<Self>,
        task: impl FnOnce(&Self) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let consent = Arc::clone(self);
        tokio::task::spawn_blocking(move || task(consent.as_ref()))
            .await
            .map_err(|_| Error::Ipc { detail: PREVIEW_TASK_FAILED.to_owned() })?
    }

    pub async fn approve(
        self: &Arc<Self>,
        approved_request: RemoteDeploymentConsentRequest,
    ) -> Result<RemoteDeploymentConsentGrant> {
        self.on_blocking(move |consent| consent.grant(approved_request)).await
    }

    pub fn decline(&self, declined_request: &RemoteDeploymentConsentRequest) -> Result<bool> {
        let mut previews = self
            .previews
            .lock()
            .map_err(|_| Error::Ipc { detail: PREVIEW_STATE_UNAVAILABLE.to_owned() })?;
        let key = declined_request.consent_key();
        let pending =
            previews.get(&key).is_some_and(|preview| preview.request == *declined_request);
        if pending {
            previews.remove(&key);
        }
        Ok(pending)
    }

    pub async fn standing_consent(
        &self,
        target: RemoteDeploymentTarget,
        daemon_version: &str,
        environment: &ConsentEnvironment,
    ) -> std::result::Result<(), RemoteConnectError> {
        let ssh_binary = environment.ssh_binary.clone();
        let resolution_target = target.clone();
        let resolved = tokio::task::spawn_blocking(move || {
            resolve_ssh_deployment_target(&ssh_binary, &resolution_target)
        })
        .await
        .map_err(|_| RemoteConnectError::ConsentUnreadable)??;
        let grant = store::get_remote_deployment_consent(
            self.database.as_ref(),
            self.grantee,
            &resolved.consent_key(),
        )
        .map_err(|_| RemoteConnectError::ConsentUnreadable)?
        .ok_or(RemoteConnectError::ConsentMissing)?;
        let host = discover_ssh_host_for_consent(
            &target,
            &resolved,
            environment.ssh_binary.clone(),
            environment.known_hosts.clone(),
            &[],
        )
        .await?;
        let same_computer = !grant.host_keys.is_empty() && grant.host_keys == host.host_keys();
        let same_daemon =
            grant.artifacts.iter().any(|artifact| artifact.binary_version == daemon_version);
        if !same_computer || !same_daemon {
            return Err(RemoteConnectError::ConsentArtifactUnapproved);
        }
        Ok(())
    }

    pub fn revoke(&self, target: &RemoteDeploymentTarget) -> Result<bool> {
        let _mutation = self
            .consent_mutations
            .lock()
            .map_err(|_| Error::Ipc { detail: CONSENT_MUTATION_STATE_UNAVAILABLE.to_owned() })?;
        let key = target.consent_key();
        let connected = self
            .connection_grants
            .lock()
            .map_err(|_| Error::Ipc { detail: CONSENT_MUTATION_STATE_UNAVAILABLE.to_owned() })?
            .remove(&key)
            .is_some();
        let stored =
            store::remove_remote_deployment_consent(self.database.as_ref(), self.grantee, &key)?;
        Ok(stored || connected)
    }

    pub fn list(&self) -> Result<RemoteDeploymentConsentList> {
        let load = store::list_remote_deployment_consent(self.database.as_ref(), self.grantee)?;
        Ok(RemoteDeploymentConsentList::new(load.grants, load.recoveries.len()))
    }
}

impl DeploymentConsentService {
    fn stored_grant(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> std::result::Result<Option<RemoteDeploymentConsentGrant>, RemoteConnectError> {
        store::get_remote_deployment_consent(
            self.database.as_ref(),
            self.grantee,
            &request.consent_key(),
        )
        .map_err(|_| RemoteConnectError::ConsentUnreadable)
    }
}

fn authorized(
    grant: Option<RemoteDeploymentConsentGrant>,
    request: &RemoteDeploymentConsentRequest,
) -> std::result::Result<(), RemoteConnectError> {
    if !grant.ok_or(RemoteConnectError::ConsentMissing)?.authorizes(request) {
        return Err(RemoteConnectError::ConsentArtifactUnapproved);
    }
    Ok(())
}

impl DaemonDeploymentConsent for DeploymentConsentService {
    fn evaluate(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), RemoteConnectError> {
        authorized(self.stored_grant(request)?, request)
    }

    fn still_granted(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), RemoteConnectError> {
        let grant = match self.stored_grant(request)? {
            Some(grant) => Some(grant),
            None => self
                .connection_grants
                .lock()
                .map_err(|_| RemoteConnectError::ConsentUnreadable)?
                .get(&request.consent_key())
                .cloned(),
        };
        authorized(grant, request)
    }

    fn consume_one_connection(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), RemoteConnectError> {
        if !request.host_keys().is_empty() {
            return Ok(());
        }
        let _mutation =
            self.consent_mutations.lock().map_err(|_| RemoteConnectError::ConsentUnreadable)?;
        let grant = self.stored_grant(request)?.ok_or(RemoteConnectError::ConsentMissing)?;
        let key = request.consent_key();
        if !store::remove_remote_deployment_consent(self.database.as_ref(), self.grantee, &key)
            .map_err(|_| RemoteConnectError::ConsentUnreadable)?
        {
            return Err(RemoteConnectError::ConsentMissing);
        }
        self.connection_grants
            .lock()
            .map_err(|_| RemoteConnectError::ConsentUnreadable)?
            .insert(key, grant);
        Ok(())
    }
}
