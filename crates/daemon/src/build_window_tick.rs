use std::sync::Arc;
use std::time::Duration;

use daemon_binding::AgentRunHost;
use shared_errors::Result;
use workspace_runtime::build_window::run_all_due_builds;
use workspace_runtime::repository_scope::RepositoryScope;

const TICK_INTERVAL: Duration = Duration::from_secs(30);
const TICK_FAILED: &str = "build window tick failed";
const BUILD_START_FAILED: &str = "build window could not start a queued build";
const BUILD_STARTED: &str = "build window started a queued build";

pub(crate) async fn run(host: &AgentRunHost, scope: &Arc<RepositoryScope>) {
    let mut ticker = tokio::time::interval(TICK_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        if let Err(error) = tick(host, scope).await {
            eprintln!("{TICK_FAILED}: {error}");
        }
    }
}

async fn tick(host: &AgentRunHost, scope: &Arc<RepositoryScope>) -> Result<()> {
    let (services, store) = host.current()?;
    let runner = gitvane_core::flow_start::live_flow_runner(
        services,
        Arc::clone(&store),
        None,
        Arc::clone(scope),
    );
    let report = run_all_due_builds(store, runner, scope, jiff::Timestamp::now()).await?;
    for execution in &report.started {
        eprintln!("{BUILD_STARTED}: {}", execution.id);
    }
    for failure in &report.failures {
        eprintln!(
            "{BUILD_START_FAILED}: {} {:?}: {}",
            failure.multiplan_id, failure.pr_id, failure.error
        );
    }
    Ok(())
}
