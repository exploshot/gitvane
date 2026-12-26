use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitvane_core::agent_run_setup::resolve_daemon_resource_directory;
use gitvane_core::live_jobs::connection_failure;
use gitvane_core::remote_connections::{
    ReleaseTransportInputs, SshConfigListingFailure, SshProbeFailure, consented_release_transport,
    discover_ssh_binary, effective_ssh_user_impl, list_remote_directory_impl,
    list_ssh_config_hosts_impl, load_packaged_daemon_catalog, remote_host_specs_impl,
};
use gitvane_core::remote_consent::{
    ConsentEnvironment, ConsentPreviewFailure, DeploymentConsentService,
};
use gitvane_core::remote_reconnect::ReconnectSupervision;
use gitvane_core::remote_reopen::{
    RemoteHostSummary, RemoteRepositoryDisplay, RemoteSession, SessionClone, SessionRemoteReopener,
    cancel_session_clone, consent_target_for_recent, launch_session_worker,
    list_session_worker_profiles, restart_session_watch, session_worktree_blocked,
    start_session_clone,
};
use gitvane_core::remote_repository_events::RepositoryEvents;
use gitvane_core::remote_workers::{
    RemoteWorkerLaunch, RemoteWorkerOrigin, RemoteWorkerOutputEvent, RemoteWorkerProfile,
    RemoteWorkerSubscription, SendOutput,
};
use shared_errors::{Error, RemoteConnectError, ResourceDirectoryUnresolved, Result};
use shared_types::remote_clone::{CloneCancelOutcome, RemoteCloneRequest};
use shared_types::remote_connect::{
    RemoteDirectoryListing, RemoteDirectoryRequest, SshConfigHosts,
};
use shared_types::remote_consent::{
    RemoteDeploymentConsentList, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
    ResourceBundleStatus,
};
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};
use shared_types::remote_protocol::RemoteCloneJobId;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use workspace_runtime::dashboard_reopen::RemoteReopener;
use workspace_runtime::dashboard_source::RemoteSessionsProvider;
use workspace_runtime::recent_repositories::RemoteRecentLocation;

use crate::runtime::{RuntimeFuture, run_on};

const PREPARE_TICKETS_UNAVAILABLE: &str = "consent prepare tickets unavailable";
const SHUTDOWN_BUDGET: Duration = Duration::from_millis(150);
const SSH_CONFIG_TASK_FAILED: &str = "ssh config listing task failed";
const SHUTDOWN_TIMED_OUT: &str = "remote session shutdown exceeded its budget";

fn preview_failure(failure: ConsentPreviewFailure) -> Error {
    match failure {
        ConsentPreviewFailure::Operation(error) => error,
        ConsentPreviewFailure::Discovery(error) => {
            Error::RemoteConnection { message: error.to_string() }
        }
    }
}

pub type HostSpecsProbe =
    Arc<dyn Fn(RemoteHostSpecsRequest) -> RuntimeFuture<RemoteHostSpecs> + Send + Sync>;

pub fn ssh_host_specs_probe() -> HostSpecsProbe {
    Arc::new(|request| {
        Box::pin(async move {
            remote_host_specs_impl(&request, discover_ssh_binary).await.map_err(|failure| {
                match failure {
                    SshProbeFailure::Setup(error) => error,
                    SshProbeFailure::Probe(error) => Error::RemoteHostSpecs(error),
                }
            })
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrepareTicket(u64);

pub struct WorkerOutput {
    pub subscription: RemoteWorkerSubscription,
    pub events: mpsc::UnboundedReceiver<RemoteWorkerOutputEvent>,
}

pub struct RemoteRuntime {
    handle: Handle,
    next_ticket: AtomicU64,
    latest_tickets: Arc<Mutex<HashMap<String, PrepareTicket>>>,
    consent: Arc<DeploymentConsentService>,
    reopener: Arc<SessionRemoteReopener>,
    host_specs_probe: HostSpecsProbe,
    resource_dir_failure: Option<String>,
    known_hosts_failure: Option<String>,
    reconnect: ReconnectSupervision,
}

impl RemoteRuntime {
    pub fn build(handle: Handle, database: Arc<store::SqlStore>) -> Result<Self> {
        let (resolved, resource_dir_failure) = match resolve_daemon_resource_directory() {
            Ok(resolved) => (resolved, None),
            Err(error) => (None, Some(error.to_string())),
        };
        let catalog =
            load_packaged_daemon_catalog(resolved.as_ref().ok_or_else(
                || match &resource_dir_failure {
                    Some(detail) => ResourceDirectoryUnresolved::ResolutionFailed(detail.clone()),
                    None => ResourceDirectoryUnresolved::PackagedLookupMissed,
                },
            ));
        let transport = consented_release_transport(ReleaseTransportInputs {
            database,
            artifacts: catalog.artifacts,
            rejected_artifacts: catalog.rejected,
            artifact_search: catalog.search,
            resource_dir: resolved.map(|resolved| resolved.path),
            grantee: store::DurableGrantee::Gui,
        })?;
        let known_hosts_failure = transport.config.known_hosts.as_ref().err().cloned();
        let reopener = Arc::new(SessionRemoteReopener::staged(Arc::new(transport.config)));
        let mut runtime = Self::with_reopener(
            handle,
            transport.consent,
            reopener,
            ssh_host_specs_probe(),
            resource_dir_failure,
        );
        runtime.known_hosts_failure = known_hosts_failure;
        Ok(runtime)
    }

    pub fn with_reopener(
        handle: Handle,
        consent: Arc<DeploymentConsentService>,
        reopener: Arc<SessionRemoteReopener>,
        host_specs_probe: HostSpecsProbe,
        resource_dir_failure: Option<String>,
    ) -> Self {
        let reconnect = reopener.supervise(&handle);
        Self {
            handle,
            next_ticket: AtomicU64::new(0),
            latest_tickets: Arc::new(Mutex::new(HashMap::new())),
            consent,
            reopener,
            host_specs_probe,
            resource_dir_failure,
            known_hosts_failure: None,
            reconnect,
        }
    }

    pub fn resource_dir_failure(&self) -> Option<&str> {
        self.resource_dir_failure.as_deref()
    }

    pub fn known_hosts_failure(&self) -> Option<&str> {
        self.known_hosts_failure.as_deref()
    }

    pub fn reopener(&self) -> Arc<dyn RemoteReopener> {
        Arc::clone(&self.reopener) as Arc<dyn RemoteReopener>
    }

    pub fn sessions_provider(&self) -> RemoteSessionsProvider {
        let reopener = Arc::clone(&self.reopener);
        Arc::new(move || Ok((reopener.sessions()?, reopener.live_locations()?)))
    }

    fn session(&self, endpoint: &str) -> Result<Arc<dyn RemoteSession>> {
        self.reopener.session(endpoint)?.ok_or(Error::RemoteSessionUnavailable)
    }

    pub fn end_waiting(&self, endpoint: &str) -> Result<bool> {
        Ok(self.reopener.session(endpoint)?.is_some_and(|session| session.end_waiting(endpoint)))
    }

    pub fn repository_display(&self, endpoint: &str) -> Result<RemoteRepositoryDisplay> {
        self.reopener.repository_display(endpoint)
    }

    pub fn host_summary(&self, endpoint: &str) -> Result<RemoteHostSummary> {
        self.reopener.host_summary(endpoint)
    }

    pub fn location(&self, endpoint: &str) -> Result<RemoteRecentLocation> {
        self.reopener.location(endpoint)
    }

    pub fn host_name(&self, endpoint: &str) -> Result<String> {
        Ok(self.location(endpoint)?.host)
    }

    pub fn host_specs(&self, request: RemoteHostSpecsRequest) -> RuntimeFuture<RemoteHostSpecs> {
        run_on(&self.handle, (self.host_specs_probe)(request))
    }

    pub fn ssh_config_hosts(&self) -> RuntimeFuture<SshConfigHosts> {
        run_on(&self.handle, async {
            list_ssh_config_hosts_impl().await.map_err(|failure| {
                let message = match failure {
                    SshConfigListingFailure::Task => SSH_CONFIG_TASK_FAILED.to_owned(),
                    SshConfigListingFailure::Config(error) => error.to_string(),
                };
                Error::RemoteConnection { message }
            })
        })
    }

    pub fn effective_ssh_user(&self, target: RemoteDeploymentTarget) -> RuntimeFuture<String> {
        run_on(&self.handle, async move {
            effective_ssh_user_impl(target, discover_ssh_binary).await.map_err(|failure| {
                match failure {
                    SshProbeFailure::Setup(error) => error,
                    SshProbeFailure::Probe(error) => {
                        Error::RemoteConnection { message: error.to_string() }
                    }
                }
            })
        })
    }

    pub fn list_directory(
        &self,
        request: RemoteDirectoryRequest,
    ) -> RuntimeFuture<RemoteDirectoryListing> {
        run_on(&self.handle, async move {
            list_remote_directory_impl(&request, discover_ssh_binary).await.map_err(|failure| {
                match failure {
                    SshProbeFailure::Setup(error) => error,
                    SshProbeFailure::Probe(error) => {
                        Error::RemoteConnection { message: error.to_string() }
                    }
                }
            })
        })
    }

    pub fn worker_origin(&self, endpoint: &str) -> Result<RemoteWorkerOrigin> {
        self.session(endpoint)?.worker_origin(endpoint)
    }

    pub fn resource_bundle_status(&self, endpoint: &str) -> Result<ResourceBundleStatus> {
        Ok(self.session(endpoint)?.resource_bundle_status())
    }

    pub fn subscribe_worker_output(&self, endpoint: &str) -> Result<WorkerOutput> {
        let (sender, events) = mpsc::unbounded_channel();
        let send: SendOutput = Arc::new(move |event| {
            sender.send(event).map_err(|_| RemoteConnectError::SupervisorStopped)
        });
        let subscription = self.session(endpoint)?.subscribe_worker_output(send)?;
        Ok(WorkerOutput { subscription, events })
    }

    pub fn reconnection(&self) -> &ReconnectSupervision {
        &self.reconnect
    }

    pub fn subscribe_repository_events(&self) -> RepositoryEvents {
        self.reopener.events().subscribe_channel()
    }

    pub fn acknowledge_worker_output(
        &self,
        endpoint: &str,
        subscription: u64,
        delivered: u64,
    ) -> Result<()> {
        self.session(endpoint)?.acknowledge_worker_output(subscription, delivered)
    }

    pub fn release_worker_output(&self, endpoint: &str, subscription: u64) -> Result<()> {
        self.session(endpoint)?.release_worker_output(subscription)
    }

    pub fn worker_output_ended(&self, endpoint: &str) -> Result<Option<String>> {
        self.session(endpoint)?.worker_output_ended()
    }

    pub fn restart_watch(&self, endpoint: &str) -> RuntimeFuture<()> {
        let session = self.session(endpoint);
        let endpoint = endpoint.to_owned();
        run_on(
            &self.handle,
            async move { restart_session_watch(session?.as_ref(), &endpoint).await },
        )
    }

    pub fn worker_profiles(&self, endpoint: &str) -> RuntimeFuture<Vec<RemoteWorkerProfile>> {
        let session = self.session(endpoint);
        let endpoint = endpoint.to_owned();
        run_on(&self.handle, async move {
            list_session_worker_profiles(session?.as_ref(), &endpoint).await
        })
    }

    pub fn launch_worker(
        &self,
        endpoint: &str,
        profile_id: String,
        input: String,
    ) -> RuntimeFuture<RemoteWorkerLaunch> {
        let session = self.session(endpoint);
        let endpoint = endpoint.to_owned();
        run_on(&self.handle, async move {
            launch_session_worker(session?.as_ref(), &endpoint, profile_id, input).await
        })
    }

    pub fn start_clone(
        &self,
        endpoint: &str,
        request: RemoteCloneRequest,
    ) -> RuntimeFuture<SessionClone> {
        let session = self.session(endpoint);
        let endpoint = endpoint.to_owned();
        run_on(&self.handle, async move {
            start_session_clone(session?.as_ref(), endpoint, request).await
        })
    }

    pub fn cancel_clone(
        &self,
        endpoint: &str,
        job_id: RemoteCloneJobId,
    ) -> RuntimeFuture<CloneCancelOutcome> {
        let session = self.session(endpoint);
        let endpoint = endpoint.to_owned();
        run_on(&self.handle, async move {
            cancel_session_clone(session?.as_ref(), endpoint, &job_id).await
        })
    }

    pub fn worker_blocked(&self, endpoint: &str) -> RuntimeFuture<bool> {
        let session = self.session(endpoint);
        let endpoint = endpoint.to_owned();
        run_on(
            &self.handle,
            async move { session_worktree_blocked(session?.as_ref(), &endpoint).await },
        )
    }

    pub fn prepare(
        &self,
        path: String,
    ) -> Result<(PrepareTicket, RuntimeFuture<RemoteDeploymentConsentRequest>)> {
        let target = consent_target_for_recent(&path)
            .map_err(|error| Error::RemoteConnection { message: error.to_string() })?;
        let ticket = PrepareTicket(self.next_ticket.fetch_add(1, Ordering::AcqRel));
        let consent = Arc::clone(&self.consent);
        let latest_tickets = Arc::clone(&self.latest_tickets);
        let preparing = run_on(&self.handle, async move {
            let environment = ConsentEnvironment::discover()?;
            let request = consent.prepare(target, &environment).await.map_err(preview_failure)?;
            latest_tickets
                .lock()
                .map_err(|_| Error::Ipc { detail: PREPARE_TICKETS_UNAVAILABLE.to_owned() })?
                .insert(request.consent_key(), ticket);
            Ok(request)
        });
        Ok((ticket, preparing))
    }

    pub fn release_abandoned(
        &self,
        ticket: PrepareTicket,
        request: RemoteDeploymentConsentRequest,
    ) -> RuntimeFuture<()> {
        let consent = Arc::clone(&self.consent);
        let latest_tickets = Arc::clone(&self.latest_tickets);
        let key = request.consent_key();
        run_on(&self.handle, async move {
            let owns_preview = {
                let mut tickets = latest_tickets
                    .lock()
                    .map_err(|_| Error::Ipc { detail: PREPARE_TICKETS_UNAVAILABLE.to_owned() })?;
                let owns = tickets.get(&key) == Some(&ticket);
                if owns {
                    tickets.remove(&key);
                }
                owns
            };
            if owns_preview { consent.decline(&request).map(|_| ()) } else { Ok(()) }
        })
    }

    pub fn approve(&self, request: RemoteDeploymentConsentRequest) -> RuntimeFuture<()> {
        let consent = Arc::clone(&self.consent);
        run_on(&self.handle, async move { consent.approve(request).await.map(|_| ()) })
    }

    pub fn decline(&self, request: RemoteDeploymentConsentRequest) -> RuntimeFuture<()> {
        let consent = Arc::clone(&self.consent);
        run_on(&self.handle, async move { consent.decline(&request).map(|_| ()) })
    }

    pub fn consent_grants(&self) -> RuntimeFuture<RemoteDeploymentConsentList> {
        let consent = Arc::clone(&self.consent);
        run_on(
            &self.handle,
            async move { consent.on_blocking(move |service| service.list()).await },
        )
    }

    pub fn revoke_consent(&self, key: String) -> RuntimeFuture<()> {
        let consent = Arc::clone(&self.consent);
        run_on(&self.handle, async move {
            consent
                .on_blocking(move |service| {
                    let grant = service
                        .list()?
                        .grants
                        .into_iter()
                        .find(|grant| grant.consent_key() == key)
                        .ok_or(Error::RemoteGrantRevoked)?;
                    let target = RemoteDeploymentTarget::new(grant.host, grant.user, grant.port)
                        .and_then(|target| target.with_proxy_command(grant.proxy_command))
                        .and_then(|target| target.with_proxy_jump(grant.proxy_jump))
                        .map_err(connection_failure)?;
                    service.revoke(&target).map(drop)
                })
                .await
        })
    }

    pub fn take_cleanup_failures(&self) -> Result<Vec<String>> {
        Ok(self.reopener.take_cleanup_failures()?.iter().map(ToString::to_string).collect())
    }

    pub fn shutdown(&self) -> RuntimeFuture<()> {
        let reopener = Arc::clone(&self.reopener);
        run_on(&self.handle, async move {
            match tokio::time::timeout(SHUTDOWN_BUDGET, reopener.shutdown_all()).await {
                Ok(outcome) => {
                    outcome.map_err(|error| Error::RemoteConnection { message: error.to_string() })
                }
                Err(_) => Err(Error::RemoteConnection { message: SHUTDOWN_TIMED_OUT.to_owned() }),
            }
        })
    }
}
