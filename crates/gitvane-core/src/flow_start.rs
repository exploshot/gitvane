use std::sync::Arc;

use agents::ContainedWorkerBackend;
use shared_errors::Result;
use store::SqlStore;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::flow_execution::FlowNodeRunner;
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::local_checks::LocalCheckGuest;
use workspace_runtime::repository_scope::RepositoryScope;

use crate::agent_run_setup::{
    discover_packaged_resource_directory, locate_installed_worker_backend,
};

pub fn live_flow_runner(
    services: Arc<RunServices>,
    store: Arc<SqlStore>,
    guest: Option<Arc<dyn LocalCheckGuest>>,
    scope: Arc<RepositoryScope>,
) -> Arc<dyn FlowNodeRunner> {
    Arc::new(LiveFlowRunner::new(services, store, guest).with_repository_scope(scope))
}

pub fn installed_check_guest(
    services: &RunServices,
    repository_path: &str,
) -> Result<Option<Arc<dyn LocalCheckGuest>>> {
    services.check_guest(repository_path, installed_worker_backend)
}

pub fn installed_worker_backend() -> Result<Option<Arc<dyn ContainedWorkerBackend>>> {
    let Some(resources) = discover_packaged_resource_directory()? else {
        return Ok(None);
    };
    locate_installed_worker_backend(&resources, &workspace_runtime::app_data::app_data_dir()?)
}
