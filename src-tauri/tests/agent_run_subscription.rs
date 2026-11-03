#![cfg(unix)]

use agents::{LeaseService, SystemLeaseClock};
use shared_types::agent_runtime::{
    AgentRunEvent, AgentRunId, AgentRunReplay, AgentWorktreeOwnershipSnapshot, RunState,
};
use std::sync::Arc;
use std::time::Duration;
use store::open_app_sql_store;
use tauri::ipc::Channel;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const AGENT_WORKERS: usize = 4;
const FIRST_EVENT_SEQUENCE: u64 = 0;
const SHORT_SUBSCRIPTION_LIFETIME: Duration = Duration::from_millis(20);
const TEST_DEADLINE: Duration = Duration::from_millis(200);

#[tokio::test]
async fn subscription_delivers_typed_gap_and_exits_at_its_lifetime() {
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
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            DEFAULT_RUN_CAPACITY,
            workspace_runtime::agent_run_launch::RunLaunchConfig::default(),
        )
        .expect("run services"),
    );
    services.reconcile().await.expect("reconciliation");
    let captured = Arc::new(std::sync::Mutex::new(Vec::<AgentRunReplay>::new()));
    let sink = Arc::clone(&captured);
    let channel = Channel::<AgentRunReplay>::new(move |body| {
        let replay = match body {
            tauri::ipc::InvokeResponseBody::Json(json) => serde_json::from_str(&json)?,
            tauri::ipc::InvokeResponseBody::Raw(bytes) => serde_json::from_slice(&bytes)?,
        };
        sink.lock().expect("capture lock").push(replay);
        Ok(())
    });
    let run_id = AgentRunId::from_bytes([1; 16]);
    let replay = AgentRunReplay {
        events: vec![
            AgentRunEvent {
                run_id,
                state: RunState::Queued,
                revision: 1,
                sequence: 4,
                failure: None,
            },
            AgentRunEvent {
                run_id,
                state: RunState::Running,
                revision: 2,
                sequence: 6,
                failure: None,
            },
        ],
        next_sequence: 6,
        gap_after_sequence: Some(4),
    };
    tokio::time::timeout(
        TEST_DEADLINE,
        ngg::agent_run_commands::stream_events(
            services,
            path.to_str().expect("UTF-8 path").to_owned(),
            FIRST_EVENT_SEQUENCE,
            replay.clone(),
            channel,
            SHORT_SUBSCRIPTION_LIFETIME,
            None,
        ),
    )
    .await
    .expect("subscription must end")
    .expect("clean subscription end");
    let delivered = captured.lock().expect("capture lock");
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0], replay);
}

#[tokio::test]
async fn ownership_command_reports_vanished_repository_as_unavailable() {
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
    let services = RunServices::new(
        scope,
        store,
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        workspace_runtime::agent_run_launch::RunLaunchConfig::default(),
    )
    .expect("run services");
    std::fs::remove_dir_all(&path).expect("remove repository");
    let repository_path = path.to_str().expect("UTF-8 path").to_owned();
    let snapshot = services
        .list_worktree_ownership(repository_path.clone())
        .await
        .expect("typed unavailable snapshot");
    assert!(matches!(
        snapshot,
        AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { repository_path: path }
            if path == repository_path
    ));
}
