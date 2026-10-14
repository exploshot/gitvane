pub use agent_mcp::run_host::SharedMcpHost;
use shared_errors::Error;
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_tooling::{
    AgentToolingService, StoreToolConfiguration, WorkspaceToolingSource,
};
use workspace_runtime::repository_scope::RepositoryScope;

pub type SharedToolingService = AgentToolingService<WorkspaceToolingSource>;

pub fn redact_agent_tooling_error(error: Error) -> Error {
    match error {
        Error::AgentTooling { .. }
        | Error::RepositoryNotInSession { .. }
        | Error::RepositoryPathUnavailable { .. }
        | Error::RepositoryNotFound { .. } => error,
        _ => Error::AgentTooling { reason: shared_errors::AgentToolingRejection::Denied },
    }
}

pub fn tooling_service(scope: Arc<RepositoryScope>, store: Arc<SqlStore>) -> SharedToolingService {
    let configuration = Arc::new(StoreToolConfiguration::new(Arc::clone(&store)));
    let source = WorkspaceToolingSource::new(Arc::clone(&scope), Arc::clone(&store), configuration);
    AgentToolingService::new(scope, store, source)
}
