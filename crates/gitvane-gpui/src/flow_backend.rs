use std::path::PathBuf;
use std::sync::Arc;

use shared_errors::{Error, FlowRejection};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowPackage, FlowRecord};
use shared_types::repository_settings::{RepositorySettings, RepositorySettingsOperation};
use store::SqlStore;
use tokio::runtime::Handle;
use workspace_runtime::agent_runs::IsolationPreflight;
use workspace_runtime::{flow_library, flow_service};

use crate::model::{FlowDecision, FlowListing};
use crate::runtime::{RepositoryRuntime, RuntimeFuture, run_on};

#[derive(Clone)]
pub struct FlowBackend {
    handle: Handle,
    store: Arc<SqlStore>,
    engine: Option<RepositoryRuntime>,
}

async fn listing(
    store: &SqlStore,
    created: Option<FlowRecord>,
) -> shared_errors::Result<FlowListing> {
    Ok(FlowListing {
        opened: created.map(|record| record.summary.id),
        summaries: flow_library::list(store).await?,
    })
}

impl FlowBackend {
    pub fn new(handle: Handle, store: Arc<SqlStore>, engine: Option<RepositoryRuntime>) -> Self {
        Self { handle, store, engine }
    }

    pub fn start(
        &self,
        flow_id: String,
        version: u32,
        package: FlowPackage,
    ) -> RuntimeFuture<FlowExecution> {
        match &self.engine {
            Some(engine) => engine.start_flow(flow_id, version, package),
            None => run_on(&self.handle, async {
                Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
            }),
        }
    }

    pub fn isolation(
        &self,
        repository: PathBuf,
        definition: FlowDefinition,
    ) -> RuntimeFuture<IsolationPreflight> {
        match &self.engine {
            Some(engine) => engine.flow_isolation(repository, definition),
            None => run_on(&self.handle, async {
                Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
            }),
        }
    }

    pub fn enable_os_sandbox(&self, repository: PathBuf) -> RuntimeFuture<RepositorySettings> {
        match &self.engine {
            Some(engine) => engine.set_repository_setting(
                repository,
                RepositorySettingsOperation::SetOsSandboxAgentsEnabled(true),
            ),
            None => run_on(&self.handle, async {
                Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
            }),
        }
    }

    pub fn decide(
        &self,
        id: String,
        revision: u64,
        decision: FlowDecision,
    ) -> RuntimeFuture<FlowExecution> {
        match &self.engine {
            Some(engine) => engine.decide_flow(id, revision, decision),
            None => run_on(&self.handle, async {
                Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
            }),
        }
    }

    pub fn executions(&self, flow_id: String) -> RuntimeFuture<Vec<FlowExecution>> {
        let store = Arc::clone(&self.store);
        run_on(
            &self.handle,
            async move { flow_service::list_flow_executions(&store, flow_id).await },
        )
    }

    pub fn live_executions(&self) -> RuntimeFuture<Vec<FlowExecution>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let mut executions = Vec::new();
            for summary in flow_library::list(&store).await?.into_iter().filter(|s| !s.archived) {
                executions.extend(flow_service::list_flow_executions(&store, summary.id).await?);
            }
            Ok(executions)
        })
    }

    pub fn load(&self) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move { listing(&store, None).await })
    }

    pub fn record(&self, id: String) -> RuntimeFuture<FlowRecord> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move { flow_library::get(&store, id).await })
    }

    pub fn save_draft(&self, definition: FlowDefinition) -> RuntimeFuture<FlowRecord> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move { flow_library::save_draft(&store, definition).await })
    }

    pub fn save_version(&self, id: String) -> RuntimeFuture<FlowRecord> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            flow_library::save_version(&store, id.clone()).await?;
            flow_library::get(&store, id).await
        })
    }

    pub fn create(&self, name: String) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let created = flow_library::create_from_builtin(&store, name).await?;
            listing(&store, Some(created)).await
        })
    }

    pub fn import_yaml(&self, yaml: String) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let created = flow_library::import_yaml(&store, &yaml).await?;
            listing(&store, Some(created)).await
        })
    }

    pub fn read_file(&self, path: PathBuf) -> RuntimeFuture<String> {
        run_on(&self.handle, flow_library::read_flow_file_async(path))
    }

    pub fn duplicate(&self, id: String) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let created = flow_library::duplicate_keeping_name(&store, id).await?;
            listing(&store, Some(created)).await
        })
    }

    pub fn set_archived(&self, id: String, archived: bool) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            flow_library::set_archived(&store, id, archived).await?;
            listing(&store, None).await
        })
    }
}
