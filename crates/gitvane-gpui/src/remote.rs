use std::sync::Arc;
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

const SHUTDOWN_BUDGET: Duration = Duration::from_millis(150);
const SHUTDOWN_TIMED_OUT: &str = "remote session shutdown exceeded its budget";
const REMOTE_RESOURCE_DIR_UNAVAILABLE: &str = "remote resource directory unavailable";

fn preview_failure(failure: ConsentPreviewFailure) -> Error {
    match failure {
        ConsentPreviewFailure::Operation(error) => error,
        ConsentPreviewFailure::Discovery(error) => {
            Error::RemoteConnection { message: error.to_string() }
        }
    }
}

pub struct RemoteRuntime {
    handle: Handle,
    consent: Arc<DeploymentConsentService>,
    reopener: Arc<SessionRemoteReopener>,
}

impl RemoteRuntime {
    pub fn build(handle: Handle, database: Arc<store::SqlStore>) -> Result<Self> {
        let resource_dir = match discover_daemon_resource_directory() {
            Ok(directory) => directory,
            Err(error) => {
                eprintln!("{REMOTE_RESOURCE_DIR_UNAVAILABLE}: {error}");
                None
            }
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
        Ok(Self { handle, consent: transport.consent, reopener })
    }

    pub fn reopener(&self) -> Arc<dyn RemoteReopener> {
        Arc::clone(&self.reopener) as Arc<dyn RemoteReopener>
    }

    pub fn sessions_provider(&self) -> RemoteSessionsProvider {
        let reopener = Arc::clone(&self.reopener);
        Arc::new(move || reopener.sessions())
    }

    pub fn prepare(&self, path: String) -> RuntimeFuture<RemoteDeploymentConsentRequest> {
        let consent = Arc::clone(&self.consent);
        run_on(&self.handle, async move {
            let target = consent_target_for_recent(&path)
                .map_err(|error| Error::RemoteConnection { message: error.to_string() })?;
            let environment = ConsentEnvironment::discover()?;
            consent.prepare(target, &environment).await.map_err(preview_failure)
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
