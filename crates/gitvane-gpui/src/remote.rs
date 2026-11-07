use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitvane_core::agent_run_setup::discover_daemon_resource_directory;
use gitvane_core::remote_connections::{
    ReleaseTransportInputs, consented_release_transport, load_packaged_daemon_catalog,
};
use gitvane_core::remote_consent::{
    ConsentEnvironment, ConsentPreviewFailure, DeploymentConsentService,
};
use gitvane_core::remote_reopen::{SessionRemoteReopener, consent_target_for_recent};
use shared_errors::{Error, Result};
use shared_types::remote_consent::RemoteDeploymentConsentRequest;
use tokio::runtime::Handle;
use workspace_runtime::dashboard_reopen::RemoteReopener;
use workspace_runtime::dashboard_source::RemoteSessionsProvider;

use crate::runtime::{RuntimeFuture, run_on};

const PREPARE_TICKETS_UNAVAILABLE: &str = "consent prepare tickets unavailable";
const SHUTDOWN_BUDGET: Duration = Duration::from_millis(150);
const SHUTDOWN_TIMED_OUT: &str = "remote session shutdown exceeded its budget";

fn preview_failure(failure: ConsentPreviewFailure) -> Error {
    match failure {
        ConsentPreviewFailure::Operation(error) => error,
        ConsentPreviewFailure::Discovery(error) => {
            Error::RemoteConnection { message: error.to_string() }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrepareTicket(u64);

pub struct RemoteRuntime {
    handle: Handle,
    next_ticket: AtomicU64,
    latest_tickets: Arc<Mutex<HashMap<String, PrepareTicket>>>,
    consent: Arc<DeploymentConsentService>,
    reopener: Arc<SessionRemoteReopener>,
    resource_dir_failure: Option<String>,
}

impl RemoteRuntime {
    pub fn build(handle: Handle, database: Arc<store::SqlStore>) -> Result<Self> {
        let (resource_dir, resource_dir_failure) = match discover_daemon_resource_directory() {
            Ok(directory) => (directory, None),
            Err(error) => (None, Some(error.to_string())),
        };
        let catalog = load_packaged_daemon_catalog(resource_dir.as_deref());
        let transport = consented_release_transport(ReleaseTransportInputs {
            database,
            artifacts: catalog.artifacts,
            rejected_artifacts: catalog.rejected,
            resource_dir,
            grantee: store::DurableGrantee::Gui,
        })?;
        let reopener = Arc::new(SessionRemoteReopener::staged(Arc::new(transport.config)));
        Ok(Self {
            handle,
            next_ticket: AtomicU64::new(0),
            latest_tickets: Arc::new(Mutex::new(HashMap::new())),
            consent: transport.consent,
            reopener,
            resource_dir_failure,
        })
    }

    pub fn resource_dir_failure(&self) -> Option<&str> {
        self.resource_dir_failure.as_deref()
    }

    pub fn reopener(&self) -> Arc<dyn RemoteReopener> {
        Arc::clone(&self.reopener) as Arc<dyn RemoteReopener>
    }

    pub fn sessions_provider(&self) -> RemoteSessionsProvider {
        let reopener = Arc::clone(&self.reopener);
        Arc::new(move || reopener.sessions())
    }

    pub fn prepare(
        &self,
        path: String,
    ) -> Result<(PrepareTicket, RuntimeFuture<RemoteDeploymentConsentRequest>)> {
        let ticket = PrepareTicket(self.next_ticket.fetch_add(1, Ordering::AcqRel));
        self.latest_tickets
            .lock()
            .map_err(|_| Error::Ipc { detail: PREPARE_TICKETS_UNAVAILABLE.to_owned() })?
            .insert(path.clone(), ticket);
        let consent = Arc::clone(&self.consent);
        let preparing = run_on(&self.handle, async move {
            let target = consent_target_for_recent(&path)
                .map_err(|error| Error::RemoteConnection { message: error.to_string() })?;
            let environment = ConsentEnvironment::discover()?;
            consent.prepare(target, &environment).await.map_err(preview_failure)
        });
        Ok((ticket, preparing))
    }

    pub fn release_abandoned(
        &self,
        path: &str,
        ticket: PrepareTicket,
        request: RemoteDeploymentConsentRequest,
    ) -> RuntimeFuture<()> {
        let consent = Arc::clone(&self.consent);
        let latest_tickets = Arc::clone(&self.latest_tickets);
        let path = path.to_owned();
        run_on(&self.handle, async move {
            let owns_preview = {
                let mut tickets = latest_tickets
                    .lock()
                    .map_err(|_| Error::Ipc { detail: PREPARE_TICKETS_UNAVAILABLE.to_owned() })?;
                let owns = tickets.get(&path) == Some(&ticket);
                if owns {
                    tickets.remove(&path);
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
