use std::sync::Arc;

use gitvane_core::ci_insights::collect;
use gitvane_core::provider_environment::ProviderEnvironment;
use shared_types::provider::ProviderRepository;
use shared_types::repository_insights::CiInsights;
use tokio::runtime::Handle;

use crate::model::CiTarget;
use crate::runtime::{RuntimeFuture, run_on};

pub struct CiInsightsRuntime {
    handle: Handle,
    environment: Arc<ProviderEnvironment>,
    cache: Arc<store::StoreHandle>,
}

impl CiInsightsRuntime {
    pub fn new(
        handle: Handle,
        environment: Arc<ProviderEnvironment>,
        cache: Arc<store::StoreHandle>,
    ) -> Self {
        Self { handle, environment, cache }
    }

    pub fn collect(&self, target: CiTarget) -> RuntimeFuture<CiInsights> {
        let environment = Arc::clone(&self.environment);
        let cache = Arc::clone(&self.cache);
        run_on(&self.handle, async move {
            let repository = ProviderRepository {
                connection_id: target.connection_id,
                remote_id: target.remote_id,
                full_path: target.full_path,
                web_url: String::new(),
                can_write: false,
            };
            collect(environment.provider(), &cache, repository, target.number).await
        })
    }
}
