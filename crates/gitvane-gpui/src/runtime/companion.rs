use std::sync::Arc;

use gitvane_core::companion::CompanionHost;
use providers::companion_iroh::CompanionService;
use providers::team_document_iroh::{DeviceId, TeamDocumentEndpoint};
use shared_errors::Result;
use shared_types::companion::{CompanionDevice, PairingLink};
use store::SqlStore;
use workspace_runtime::blocking::run_blocking;

use super::{RepositoryRuntime, TeamDocumentRuntime, resolve_run_services};

const COMPANION_OPERATION: &str = "companion_devices";

#[derive(Clone)]
pub struct CompanionRuntime {
    store: Arc<SqlStore>,
    documents: Arc<TeamDocumentRuntime>,
    host: Arc<CompanionHost>,
}

impl CompanionRuntime {
    pub(crate) fn new(
        repositories: &RepositoryRuntime,
        documents: Arc<TeamDocumentRuntime>,
    ) -> Self {
        let session = Arc::clone(&repositories.session);
        let store = session.store();
        let (runs, owner) = (Arc::clone(&repositories.run_services), Arc::clone(&session));
        let host =
            CompanionHost::new(session, Arc::new(move || resolve_run_services(&runs, &owner)));
        Self { store, documents, host: Arc::new(host) }
    }

    async fn accept(&self) -> Result<(Arc<TeamDocumentEndpoint>, DeviceId)> {
        let (endpoint, own) = self.documents.endpoint().await?;
        let service: Arc<dyn CompanionService> = Arc::<CompanionHost>::clone(&self.host);
        endpoint.accept_companions(service);
        Ok((endpoint, own))
    }

    async fn devices(&self) -> Result<Vec<CompanionDevice>> {
        let store = Arc::clone(&self.store);
        run_blocking(COMPANION_OPERATION, move || store::list_companion_devices(&store)).await
    }

    pub async fn resume(&self) -> Result<()> {
        if !self.devices().await?.is_empty() {
            self.accept().await?;
        }
        Ok(())
    }

    pub async fn pair(&self) -> Result<()> {
        let (endpoint, own) = self.accept().await?;
        let (relay, addresses) = endpoint.companion_routes().await;
        self.host.open_pairing(&own, relay, addresses).map(drop)
    }

    pub async fn pairing_settled(&self) -> Result<()> {
        self.host.pairing_settled().await
    }

    pub async fn readout(&self) -> Result<(Option<PairingLink>, Vec<CompanionDevice>)> {
        Ok((self.host.pairing()?, self.devices().await?))
    }
}
