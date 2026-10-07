use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use shared_errors::{AgentHistoryRejection, Error};
use shared_types::agent_history::PoolHistoryRetentionSettings;
use tokio::sync::watch;
use workspace_runtime::agent_history::{AgentHistoryService, configure_pool_history_retention};

const SWEEP_INTERVAL: Duration = Duration::from_millis(10);
const STARTUP_DEADLINE: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(1);
const RUN_SEEDS: [u8; 2] = [71, 72];
const RUN_ID_BYTES: usize = 16;
const EXPECTED_RETAINED_RUNS: i64 = 1;
const CHANGED_MAX_TERMINAL_RUNS: u32 = 3;

#[tokio::test]
async fn retention_setting_does_not_save_when_app_data_path_is_unavailable() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let previous = store.load_pool_history_retention().expect("previous setting");
    let proposed =
        PoolHistoryRetentionSettings { max_terminal_runs: CHANGED_MAX_TERMINAL_RUNS, ..previous };
    let unavailable: shared_errors::Result<PathBuf> =
        Err(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable });
    let result = configure_pool_history_retention(Arc::clone(&store), unavailable, proposed).await;
    assert!(matches!(
        result,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })
    ));
    assert_eq!(store.load_pool_history_retention().expect("unchanged setting"), previous);
}

#[tokio::test]
async fn retention_setting_reports_sweep_failure_after_saving() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let previous = store.load_pool_history_retention().expect("previous setting");
    let proposed =
        PoolHistoryRetentionSettings { max_terminal_runs: CHANGED_MAX_TERMINAL_RUNS, ..previous };
    let blocked_root = directory.path().join("blocked-root");
    std::fs::write(&blocked_root, b"").expect("blocked root file");
    let result =
        configure_pool_history_retention(Arc::clone(&store), Ok(blocked_root), proposed).await;
    assert!(matches!(
        result,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })
    ));
    assert_eq!(store.load_pool_history_retention().expect("saved setting"), proposed);
}

#[derive(QueryableByName)]
struct RunCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[tokio::test]
async fn retention_scheduler_sweeps_on_start_and_stops() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let service = AgentHistoryService::new(store, directory.path().to_path_buf());
    let (stop, stopped) = watch::channel(false);
    let task =
        tokio::spawn(async move { service.run_retention_sweeps(SWEEP_INTERVAL, stopped).await });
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

#[tokio::test]
async fn retention_scheduler_applies_changed_configured_policy() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let now_ms =
        i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_millis())
            .expect("timestamp");
    let database = store::sql_database_path(directory.path());
    let mut connection =
        diesel::SqliteConnection::establish(database.to_str().expect("database path"))
            .expect("connection");
    for (index, seed) in RUN_SEEDS.into_iter().enumerate() {
        diesel::sql_query("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES (?, 'group', 'repository', 'local_task', 'task', 'completed', 'direct_process', 0, 0, 'none', ?, ?)")
            .bind::<Text, _>(shared_types::agent_runtime::AgentRunId::from_bytes([seed; RUN_ID_BYTES]).to_hex())
            .bind::<BigInt, _>(now_ms + index as i64)
            .bind::<BigInt, _>(now_ms + index as i64)
            .execute(&mut connection)
            .expect("terminal run");
    }
    drop(connection);
    let service = AgentHistoryService::new(Arc::clone(&store), directory.path().to_path_buf());
    let (stop, stopped) = watch::channel(false);
    let task =
        tokio::spawn(async move { service.run_retention_sweeps(SWEEP_INTERVAL, stopped).await });
    let root = directory.path().join("agent-artifacts");
    tokio::time::timeout(STARTUP_DEADLINE, async {
        while !root.is_dir() {
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("default sweep");
    let mut connection =
        diesel::SqliteConnection::establish(database.to_str().expect("database path"))
            .expect("connection");
    let before: RunCount = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs")
        .get_result(&mut connection)
        .expect("default retained runs");
    assert_eq!(before.count, RUN_SEEDS.len() as i64);
    drop(connection);
    let default = store.load_pool_history_retention().expect("default policy");
    store
        .set_pool_history_retention(PoolHistoryRetentionSettings {
            max_terminal_runs: EXPECTED_RETAINED_RUNS as u32,
            ..default
        })
        .expect("changed policy");
    tokio::time::timeout(STARTUP_DEADLINE, async {
        loop {
            let mut connection =
                diesel::SqliteConnection::establish(database.to_str().expect("database path"))
                    .expect("connection");
            let count: RunCount = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs")
                .get_result(&mut connection)
                .expect("remaining runs");
            if count.count == EXPECTED_RETAINED_RUNS {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("configured sweep");
    stop.send(true).expect("stop signal");
    task.await.expect("task joined").expect("task stopped");
}
