use crate::agent_run_egress::ProviderSessionGateway;
use agents::LeaseService;
use agents::microvm::session::MicroVmRunner;
use shared_errors::Result;
use shared_types::agent_runtime::{AgentRun, AgentRunRequest};
use std::path::Path;
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_accounts::initialize_model_pool;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

pub fn initialize_run_services(
    store: Arc<SqlStore>,
    app_data_dir: &Path,
    resource_dir: Option<&Path>,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    leases: Arc<LeaseService>,
    mcp_host: Arc<dyn RunMcpHost>,
    bus: Option<BusService>,
) -> Result<(Arc<RunServices>, Option<Arc<MicroVmRunner>>)> {
    let (registry, pool, dispatcher) = initialize_model_pool(&store, app_data_dir)?;
    let launch = RunLaunchConfig::from_host_environment();
    let mut services = if registry.accounts().is_empty() {
        RunServices::new_isolated_no_accounts(
            scope,
            Arc::clone(&store),
            scheduler,
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )?
    } else {
        RunServices::new_isolated(
            scope,
            Arc::clone(&store),
            scheduler,
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )?
    }
    .with_mcp_host(mcp_host)
    .with_history_root(app_data_dir.to_path_buf());
    if let Some(bus) = bus {
        services = services.with_bus(bus);
    }
    if let (Some(pool), Some(dispatcher)) = (pool, dispatcher) {
        services = services.with_account_pool(pool).with_lane_dispatcher(dispatcher);
    }

    let mut local_check_vm = None;
    if let Some(resource_dir) = resource_dir {
        match MicroVmBundle::locate(resource_dir, app_data_dir).and_then(|bundle| {
            let gateway = ProviderSessionGateway::configured(Arc::clone(&store));
            bundle.runner(store, Arc::new(gateway))
        }) {
            Ok(runner) => {
                services = services.with_micro_vm_runner(Arc::clone(&runner));
                local_check_vm = Some(runner);
            }
            Err(error) => eprintln!("agent run isolation unavailable: {error}"),
        }
    }
    Ok((Arc::new(services), local_check_vm))
}

pub async fn submit_agent_run(
    services: &RunServices,
    request: AgentRunRequest,
) -> Result<AgentRun> {
    services.submit_external(request).await
}
