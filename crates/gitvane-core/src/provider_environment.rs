use std::path::Path;
use std::sync::Arc;

use providers::transport::SpendCaller;
use shared_errors::Error;

use crate::provider_service::ProviderService;
use crate::pull_request_inbox::PullRequestInboxGate;

pub struct ProviderEnvironment {
    store: Arc<store::SqlStore>,
    provider: Arc<ProviderService>,
    inbox_gate: Arc<PullRequestInboxGate>,
}

impl ProviderEnvironment {
    pub fn open(data_dir: &Path, caller: SpendCaller) -> Result<Self, Error> {
        Self::from_store(Arc::new(store::open_app_sql_store(data_dir)?), caller)
    }

    pub fn from_store(store: Arc<store::SqlStore>, caller: SpendCaller) -> Result<Self, Error> {
        let provider =
            Arc::new(ProviderService::new(Arc::clone(&store), Arc::clone(&store), caller)?);
        Ok(Self::with_provider(store, provider))
    }

    pub fn with_provider(store: Arc<store::SqlStore>, provider: Arc<ProviderService>) -> Self {
        Self { store, provider, inbox_gate: Arc::new(PullRequestInboxGate::default()) }
    }

    pub fn store(&self) -> &Arc<store::SqlStore> {
        &self.store
    }

    pub fn provider(&self) -> &Arc<ProviderService> {
        &self.provider
    }

    pub fn inbox_gate(&self) -> &Arc<PullRequestInboxGate> {
        &self.inbox_gate
    }
}
