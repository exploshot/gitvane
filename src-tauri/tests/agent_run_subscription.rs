#![cfg(unix)]

use agents::{LeaseService, SystemLeaseClock};
use shared_types::agent_runtime::AgentRunEvent;
use std::sync::Arc;
use std::time::Duration;
use store::open_app_sql_store;
use tauri::ipc::Channel;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RUN_WORKTREE_DIRECTORY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const AGENT_WORKERS: usize = 4;
const FIRST_EVENT_SEQUENCE: u64 = 0;
const SHORT_SUBSCRIPTION_LIFETIME: Duration = Duration::from_millis(20);
const TEST_DEADLINE: Duration = Duration::from_millis(200);

#[tokio::test]
async fn idle_subscription_exits_at_its_lifetime() {
    let scratch = tempfile::tempdir().expect("scratch");
    let path = scratch.path().join("repository");
    git2::Repository::init(&path).expect("repository");
    let path = path.canonicalize().expect("canonical repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let leases = Arc::new(
        LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock::default()))
            .expect("lease service"),
    );
    let services = Arc::new(
        RunServices::new(
            scope,
            store,
            GitScheduler::default(),
            leases,
            DEFAULT_RUN_CAPACITY,
            scratch.path().join(RUN_WORKTREE_DIRECTORY),
            workspace_runtime::agent_run_launch::RunLaunchConfig::default(),
        )
        .expect("run services"),
    );
    services.reconcile().await.expect("reconciliation");
    let channel = Channel::<AgentRunEvent>::new(|_| Ok(()));
    tokio::time::timeout(
        TEST_DEADLINE,
        ngg::agent_run_commands::stream_events(
            services,
            path.to_str().expect("UTF-8 path").to_owned(),
            FIRST_EVENT_SEQUENCE,
            Vec::new(),
            channel,
            SHORT_SUBSCRIPTION_LIFETIME,
        ),
    )
    .await
    .expect("subscription must end")
    .expect("clean subscription end");
}
