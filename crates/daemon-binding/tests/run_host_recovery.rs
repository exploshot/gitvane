#![cfg(unix)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use agents::{LeaseService, SystemLeaseClock};
use daemon_binding::AgentRunHost;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_errors::{Error, ErrorClass, RunHostUnavailableReason};
use store::{open_app_sql_store, sql_database_path};
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const EMPTY_POOL_STATE: &str = "{\"accounts\":[],\"leases\":{}}";
const RECOVERY_TIMEOUT: Duration = Duration::from_secs(12);
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(10);
const RECOVERED_ATTEMPTS: usize = 2;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writer_contention_recovers_the_run_host_after_release() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let scope = Arc::new(RepositoryScope::default());
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .expect("lease service"),
    );
    let services = Arc::new(
        RunServices::new_isolated_no_accounts(
            scope,
            Arc::clone(&store),
            scheduler,
            leases,
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::from_host_environment(),
        )
        .expect("run services"),
    );
    let path = sql_database_path(directory.path());
    let mut writer = diesel::SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("writer connection");
    writer.batch_execute("BEGIN IMMEDIATE").expect("writer lock");
    let host = Arc::new(AgentRunHost::new());
    let attempts = Arc::new(AtomicUsize::new(0));
    let busy_reports = Arc::new(AtomicUsize::new(0));
    let recovery = tokio::spawn({
        let host = Arc::clone(&host);
        let store = Arc::clone(&store);
        let services = Arc::clone(&services);
        let attempts = Arc::clone(&attempts);
        let busy_reports = Arc::clone(&busy_reports);
        async move {
            host.recover(
                move || {
                    let store = Arc::clone(&store);
                    let services = Arc::clone(&services);
                    let attempts = Arc::clone(&attempts);
                    async move {
                        attempts.fetch_add(1, Ordering::SeqCst);
                        store
                            .compare_model_account_pool_state(None, EMPTY_POOL_STATE.to_owned())?;
                        Ok((services, store))
                    }
                },
                move |error| {
                    if matches!(error, Error::StoreBusy { .. }) {
                        busy_reports.fetch_add(1, Ordering::SeqCst);
                    }
                },
            )
            .await
        }
    });
    tokio::time::timeout(RECOVERY_TIMEOUT, async {
        while busy_reports.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(STATUS_POLL_INTERVAL).await;
        }
    })
    .await
    .expect("run host must report store contention");
    let status = host.current().err().expect("host must report busy");
    assert!(matches!(
        status,
        Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::StoreBusy }
    ));
    assert_eq!(status.code(), "agent_run_host_busy");
    assert_eq!(status.class(), ErrorClass::Busy);
    writer.batch_execute("COMMIT").expect("writer release");
    tokio::time::timeout(RECOVERY_TIMEOUT, recovery)
        .await
        .expect("run host retry timeout")
        .expect("run host task")
        .expect("run host recovered");
    assert!(host.current().is_ok(), "run host must be ready after retry");
    assert!(attempts.load(Ordering::SeqCst) >= RECOVERED_ATTEMPTS);
}
