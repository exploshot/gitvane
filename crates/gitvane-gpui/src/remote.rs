use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::remote_connections::{ConsentedTransportInputs, consented_transport};
use gitvane_core::remote_consent::{
    ConsentEnvironment, ConsentPreviewFailure, DeploymentConsentService,
};
use gitvane_core::remote_reopen::{SessionRemoteReopener, consent_target_for_recent};
use shared_errors::{Error, Result};
use shared_types::remote_consent::RemoteDeploymentConsentRequest;
use shared_types::remote_protocol::ProtocolText;
use tokio::runtime::Handle;
use workspace_runtime::dashboard_reopen::RemoteReopener;
use workspace_runtime::dashboard_source::RemoteSessionsProvider;

use crate::runtime::{RuntimeFuture, run_on};

const DAEMON_ARTIFACT_SUBDIR: &str = "daemon-bundles";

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
    pub fn build(
        handle: Handle,
        database: Arc<store::SqlStore>,
        data_dir: PathBuf,
    ) -> Result<Self> {
        let catalog = providers_remote::load_daemon_artifact_catalog(
            &data_dir.join(DAEMON_ARTIFACT_SUBDIR),
            env!("CARGO_PKG_VERSION"),
        );
        let transport = consented_transport(ConsentedTransportInputs {
            database,
            artifacts: catalog.artifacts,
            rejected_artifacts: catalog.rejected,
            resource_dir: None,
            grantee: store::DurableGrantee::Gui,
            known_hosts: providers_remote::user_known_hosts()
                .map_err(|error| Error::RemoteConnection { message: error.to_string() })?,
            client_version: ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned())?,
        });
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
            reopener
                .shutdown_all()
                .await
                .map_err(|error| Error::RemoteConnection { message: error.to_string() })
        })
    }
}
