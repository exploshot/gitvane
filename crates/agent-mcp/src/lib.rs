pub mod broker;
mod elapsed_milliseconds;
pub mod inbox;
pub mod relay;
pub mod retrieval;
pub mod rpc;
pub mod run_host;
pub mod server;
pub mod tools;

pub use broker::{ToolBroker, ToolReadSource, WorkspaceToolReadSource, dispatch_tool_call};
pub use relay::{RelayAuthenticator, RelayChannel, ToolContext};
pub use server::{GitVaneToolServer, RunToolAuthorization, ToolAudit, ToolAuthority, ToolExecutor};
pub use tools::GrantedToolExecutor;

fn rejected(reason: shared_errors::AgentToolingRejection) -> shared_errors::Error {
    shared_errors::Error::AgentTooling { reason }
}

fn now_ms() -> shared_errors::Result<i64> {
    workspace_runtime::unix_millis::now()
        .map_err(|_| rejected(shared_errors::AgentToolingRejection::StaleGrant))
}
