pub use agent_mcp::run_host::SharedMcpHost;
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_tooling::{
    AgentToolingService, StoreToolConfiguration, WorkspaceToolingSource,
};
use workspace_runtime::repository_scope::RepositoryScope;

pub type SharedToolingService = AgentToolingService<WorkspaceToolingSource>;

pub fn tooling_service(scope: Arc<RepositoryScope>, store: Arc<SqlStore>) -> SharedToolingService {
    let configuration = Arc::new(StoreToolConfiguration::new(Arc::clone(&store)));
    let source = WorkspaceToolingSource::new(Arc::clone(&scope), Arc::clone(&store), configuration);
    AgentToolingService::new(scope, store, source)
}
