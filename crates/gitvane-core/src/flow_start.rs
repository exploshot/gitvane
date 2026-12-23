use std::sync::Arc;

use shared_errors::Result;
use shared_types::agent_runtime::IsolationClass;
use shared_types::flow::{FlowExecution, FlowPackage};
use store::SqlStore;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::flow_execution::FlowNodeRunner;
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::local_checks::{BackendGuest, LocalCheckGuest};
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
    match services.resolve_isolation_choice_for_path(repository_path)? {
        IsolationClass::Host => {
            services.require_fork_confirmation_for_path(IsolationClass::Host, repository_path)?;
            Ok(Some(Arc::new(BackendGuest::new(Arc::new(
                agents::HostContainedWorkerBackend::default(),
            ))) as Arc<dyn LocalCheckGuest>))
        }
        IsolationClass::MicroVm => installed_microvm_check_guest(),
    }
}

fn installed_microvm_check_guest() -> Result<Option<Arc<dyn LocalCheckGuest>>> {
    let Some(resources) = discover_packaged_resource_directory()? else {
        return Ok(None);
    };
    let root = workspace_runtime::app_data::app_data_dir()?;
    Ok(locate_installed_worker_backend(&resources, &root)?
        .map(|backend| Arc::new(BackendGuest::new(backend)) as Arc<dyn LocalCheckGuest>))
}

pub async fn start_flow(
    store: Arc<SqlStore>,
    runner: Arc<dyn FlowNodeRunner>,
    flow_id: String,
    version: u32,
    package: FlowPackage,
) -> Result<FlowExecution> {
    FlowService::new(store, runner).start(flow_id, version, package).await
}
