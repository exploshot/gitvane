use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gitvane_core::flow_start::start_flow;
use shared_errors::{Error, Result};
use shared_types::flow::{FlowExecution, FlowExecutionState, FlowNode, FlowPackage};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flows::{BUILTIN_FLOW_ID, BUILTIN_FLOW_VERSION};

const MISSING_REPOSITORY: &str = "/missing/repository";

struct MissingRepositoryRunner;

impl FlowNodeRunner for MissingRepositoryRunner {
    fn admit_repository(&self, repository_path: &str) -> Result<()> {
        Err(Error::RepositoryPathUnavailable { path: repository_path.into() })
    }

    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        _execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async {
            Err(Error::RepositoryPathUnavailable { path: MISSING_REPOSITORY.into() })
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async {
            Err(Error::RepositoryPathUnavailable { path: MISSING_REPOSITORY.into() })
        })
    }
}

#[tokio::test]
async fn start_flow_persists_an_unavailable_execution_for_a_missing_repository() {
    let directory = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("store"));
    let package = FlowPackage {
        repository_path: MISSING_REPOSITORY.to_owned(),
        title: "Implement issue".to_owned(),
        brief: "Build and review this change".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        multiplan_approval: None,
    };

    let execution = start_flow(
        Arc::clone(&store),
        Arc::new(MissingRepositoryRunner),
        BUILTIN_FLOW_ID.to_owned(),
        BUILTIN_FLOW_VERSION,
        package,
    )
    .await
    .expect("start");

    assert_eq!(execution.state, FlowExecutionState::Unavailable);
    let listed = store.list_flow_executions(BUILTIN_FLOW_ID.to_owned()).await.expect("list");
    assert!(!listed.is_empty());
    assert!(listed.iter().any(|entry| entry.id == execution.id));
}
