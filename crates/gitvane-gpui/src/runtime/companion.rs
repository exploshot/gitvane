use std::sync::Arc;

use gitvane_core::companion::{CompanionHost, DeviceRoutesSource, PairingStage};
use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::provider_environment::ProviderEnvironment;
use providers::companion_iroh::CompanionService;
use providers::team_document_iroh::TeamDocumentEndpoint;
use shared_errors::Result;
use shared_types::companion::{CompanionActionRecord, CompanionDevice};
use store::SqlStore;
use tokio::sync::broadcast;
use workspace_runtime::blocking::run_blocking;

use super::{RepositoryRuntime, TeamDocumentRuntime, resolve_run_services};
use crate::model::CompanionReadout;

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
        providers: Arc<ProviderEnvironment>,
    ) -> Self {
        let session = Arc::clone(&repositories.session);
        let store = session.store();
        let (runs, owner) = (Arc::clone(&repositories.run_services), Arc::clone(&session));
        let runs = Arc::new(move || resolve_run_services(&runs, &owner));
        let routes_source = Arc::clone(&documents);
        let routes: DeviceRoutesSource = Arc::new(move || {
            let documents = Arc::clone(&routes_source);
            Box::pin(async move {
                let (endpoint, own) = documents.endpoint().await?;
                let (relay, addresses) = endpoint.companion_routes().await;
                Ok((own, relay, addresses))
            })
        });
        let host = CompanionHost::new(session, runs, providers, routes);
        Self { store, documents, host: Arc::new(host) }
    }

    pub fn acted(&self) -> broadcast::Receiver<CompanionActionRecord> {
        self.host.acted()
    }

    pub(crate) fn keep_phones_registered(&self, account: Arc<GitVaneAccountRelay>) {
        let host = Arc::clone(&self.host);
        tokio::spawn(async move { host.keep_phones_registered(account).await });
    }

    async fn accept(&self, endpoint: &TeamDocumentEndpoint) {
        let service: Arc<dyn CompanionService> = Arc::<CompanionHost>::clone(&self.host);
        endpoint.accept_companions(service).await;
    }

    async fn rest(&self) {
        if let Some(endpoint) = self.documents.opened().await
            && let Err(error) = endpoint.rest_companions().await
        {
            tracing::warn!(code = error.code(), "companion listener failed");
        }
    }

    async fn devices(&self) -> Result<Vec<CompanionDevice>> {
        let store = Arc::clone(&self.store);
        run_blocking(COMPANION_OPERATION, move || store::list_companion_devices(&store)).await
    }

    pub async fn resume(&self) -> Result<()> {
        if !self.devices().await?.is_empty() {
            let (endpoint, _) = self.documents.endpoint().await?;
            self.accept(&endpoint).await;
        }
        Ok(())
    }

    pub async fn reconnect(&self) -> Result<()> {
        self.documents.close().await;
        self.resume().await
    }

    pub async fn pair(&self) -> Result<()> {
        let (endpoint, own) = self.documents.endpoint().await?;
        let (relay, addresses) = endpoint.companion_routes().await;
        self.host.open_pairing(&own, relay, addresses)?;
        self.accept(&endpoint).await;
        Ok(())
    }

    pub async fn next_pairing(&self, seen: Option<PairingStage>) -> Option<PairingStage> {
        let next = self.host.next_pairing(seen.as_ref()).await;
        if next.is_none() {
            self.rest().await;
        }
        next
    }

    pub async fn settle(&self, device: &str, confirmed: bool) -> Result<()> {
        if confirmed {
            return self.host.confirm_pairing(device).await.map(drop);
        }
        self.host.decline_pairing(device)
    }

    pub async fn revoke(&self, device: String) -> Result<()> {
        self.host.revoke(device).await?;
        self.rest().await;
        Ok(())
    }

    pub async fn readout(&self) -> Result<CompanionReadout> {
        let store = Arc::clone(&self.store);
        let actions =
            run_blocking(COMPANION_OPERATION, move || store::list_companion_actions(&store, None))
                .await?;
        Ok(CompanionReadout {
            actions,
            pairing: self.host.pairing(),
            devices: self.devices().await?,
            endpoint: self.documents.opened().await.map(|endpoint| endpoint.status()),
            registration_failure: self.host.registration_failure(),
        })
    }
}
