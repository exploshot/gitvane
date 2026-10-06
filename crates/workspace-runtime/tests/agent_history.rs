use std::sync::Arc;
use std::time::Duration;

use shared_types::agent_history::AgentRetentionPolicy;
use tokio::sync::watch;
use workspace_runtime::agent_history::AgentHistoryService;

const SWEEP_INTERVAL: Duration = Duration::from_millis(10);
const STARTUP_DEADLINE: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(1);

#[tokio::test]
async fn retention_scheduler_sweeps_on_start_and_stops() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let service = AgentHistoryService::new(store, directory.path().to_path_buf());
    let (stop, stopped) = watch::channel(false);
    let task = tokio::spawn(async move {
        service
            .run_retention_sweeps(
                AgentRetentionPolicy { terminal_run_age_ms: 1, max_terminal_runs: 1 },
                SWEEP_INTERVAL,
                stopped,
            )
            .await
    });
    let root = directory.path().join("agent-artifacts");
    tokio::time::timeout(STARTUP_DEADLINE, async {
        while !root.is_dir() {
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("startup sweep");
    stop.send(true).expect("stop signal");
    task.await.expect("task joined").expect("task stopped");
}
