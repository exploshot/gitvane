use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use shared_errors::{AgentHistoryRejection, Error};
use shared_types::agent_history::{PoolHistoryRetentionSettings, PoolHistoryRetentionSweepStatus};
use store::{AGENT_RETENTION_BATCH_MAX, MAX_POOL_CAPACITY_SAMPLE_LIMIT};
use tokio::sync::{Barrier, watch};
use workspace_runtime::agent_history::{
    AGENT_HISTORY_RETENTION_INTERVAL, AGENT_HISTORY_SWEEP_BATCHES_PER_TICK, AgentHistoryService,
    configure_pool_history_retention,
};

const SWEEP_INTERVAL: Duration = Duration::from_millis(10);
const PEER_SWEEP_INTERVAL: Duration = Duration::from_secs(1);
const STARTUP_DEADLINE: Duration = Duration::from_secs(2);
const CONTINUATION_DEADLINE: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(1);
const RUN_SEEDS: [u8; 2] = [71, 72];
const RUN_ID_BYTES: usize = 16;
const EXPECTED_RETAINED_RUNS: i64 = 1;
const CHANGED_MAX_TERMINAL_RUNS: u32 = 3;
const CONTINUATION_SAMPLE_COUNT: u32 =
    AGENT_RETENTION_BATCH_MAX * AGENT_HISTORY_SWEEP_BATCHES_PER_TICK + 2;
const RETAINED_SAMPLE_COUNT: i64 = 1;
const STATUS_WRITE_BARRIER_PARTICIPANTS: usize = 2;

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
    let outcome = result.expect("saved setting outcome");
    assert_eq!(outcome.settings, proposed);
    assert_eq!(
        outcome.sweep,
        PoolHistoryRetentionSweepStatus::Failed {
            reason: Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable }
                .code()
                .to_owned(),
        }
    );
    assert_eq!(store.load_pool_history_retention().expect("saved setting"), proposed);
    assert_eq!(store.load_pool_history_retention_outcome().expect("saved status"), outcome);
}

#[tokio::test]
async fn retention_setting_reports_completed_after_the_sweep_drains() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let settings = store.load_pool_history_retention().expect("previous setting");
    let outcome = configure_pool_history_retention(
        Arc::clone(&store),
        Ok(directory.path().to_path_buf()),
        settings,
    )
    .await
    .expect("saved policy");
    assert_eq!(outcome.sweep, PoolHistoryRetentionSweepStatus::Completed);
    assert_eq!(store.load_pool_history_retention_outcome().expect("completed status"), outcome);
}

fn seed_capacity_samples(directory: &std::path::Path) {
    let database = store::sql_database_path(directory);
    let mut connection =
        diesel::SqliteConnection::establish(database.to_str().expect("database path"))
            .expect("connection");
    diesel::sql_query(
        "WITH RECURSIVE samples(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM samples WHERE id < ?) INSERT INTO model_pool_capacity_samples (observed_at_ms, eligible_slots, cooling_slots) SELECT id, 1, 0 FROM samples",
    )
    .bind::<BigInt, _>(i64::from(CONTINUATION_SAMPLE_COUNT))
    .execute(&mut connection)
    .expect("sample history");
    let count: RunCount =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("seeded sample count");
    assert_eq!(count.count, i64::from(CONTINUATION_SAMPLE_COUNT));
}

fn clear_capacity_samples(directory: &std::path::Path) {
    let database = store::sql_database_path(directory);
    let mut connection =
        diesel::SqliteConnection::establish(database.to_str().expect("database path"))
            .expect("connection");
    diesel::sql_query("DELETE FROM model_pool_capacity_samples")
        .execute(&mut connection)
        .expect("clear sample history");
}

async fn wait_for_sample_bound(directory: &std::path::Path) {
    let database = store::sql_database_path(directory);
    tokio::time::timeout(CONTINUATION_DEADLINE, async {
        loop {
            let mut connection =
                diesel::SqliteConnection::establish(database.to_str().expect("database path"))
                    .expect("connection");
            let count: RunCount =
                diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
                    .get_result(&mut connection)
                    .expect("remaining samples");
            if count.count == RETAINED_SAMPLE_COUNT {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("prompt continuation");
}

#[tokio::test]
async fn retention_scheduler_continues_after_bounded_tick_without_waiting_for_hourly_interval() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    seed_capacity_samples(directory.path());
    let mut settings = store.load_pool_history_retention().expect("previous setting");
    settings.capacity_sample_limit = MAX_POOL_CAPACITY_SAMPLE_LIMIT;
    store.set_pool_history_retention(settings).expect("large sample limit");
    settings.capacity_sample_limit = RETAINED_SAMPLE_COUNT as u32;
    store.set_pool_history_retention(settings).expect("reduced sample limit");
    let service = AgentHistoryService::new(store, directory.path().to_path_buf());
    let (stop, stopped) = watch::channel(false);
    let task = tokio::spawn(async move {
        service.run_retention_sweeps(AGENT_HISTORY_RETENTION_INTERVAL, stopped).await
    });
    wait_for_sample_bound(directory.path()).await;
    stop.send(true).expect("stop signal");
    task.await.expect("task joined").expect("task stopped");
}

#[tokio::test]
async fn setting_change_continues_bounded_sweeps_without_scheduler_tick() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    seed_capacity_samples(directory.path());
    let mut settings = store.load_pool_history_retention().expect("previous setting");
    settings.capacity_sample_limit = RETAINED_SAMPLE_COUNT as u32;
    let outcome = configure_pool_history_retention(
        Arc::clone(&store),
        Ok(directory.path().to_path_buf()),
        settings,
    )
    .await
    .expect("saved policy");
    assert_eq!(outcome.settings, settings);
    assert_eq!(outcome.sweep, PoolHistoryRetentionSweepStatus::Pending);
    assert_eq!(store.load_pool_history_retention_outcome().expect("pending status"), outcome);
    wait_for_sample_bound(directory.path()).await;
    tokio::time::timeout(CONTINUATION_DEADLINE, async {
        loop {
            if store.load_pool_history_retention_outcome().expect("completed status").sweep
                == PoolHistoryRetentionSweepStatus::Completed
            {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("completed continuation");
}

#[tokio::test]
async fn pending_retention_failure_is_visible_through_status_read() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    seed_capacity_samples(directory.path());
    let mut settings = store.load_pool_history_retention().expect("previous setting");
    settings.capacity_sample_limit = RETAINED_SAMPLE_COUNT as u32;
    let outcome = configure_pool_history_retention(
        Arc::clone(&store),
        Ok(directory.path().to_path_buf()),
        settings,
    )
    .await
    .expect("saved policy");
    assert_eq!(outcome.sweep, PoolHistoryRetentionSweepStatus::Pending);
    let artifact_root = directory.path().join("agent-artifacts");
    std::fs::remove_dir(&artifact_root).expect("remove artifact directory");
    std::fs::write(&artifact_root, b"").expect("block artifact directory");
    let expected = PoolHistoryRetentionSweepStatus::Failed {
        reason: Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable }
            .code()
            .to_owned(),
    };
    tokio::time::timeout(CONTINUATION_DEADLINE, async {
        loop {
            let current = store.load_pool_history_retention_outcome().expect("status read");
            if current.sweep == expected {
                assert_eq!(current.settings, settings);
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("failed continuation status");
}

#[tokio::test]
async fn retention_scheduler_completes_pending_generation_after_restart() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    seed_capacity_samples(directory.path());
    let mut settings = store.load_pool_history_retention().expect("settings");
    settings.capacity_sample_limit = RETAINED_SAMPLE_COUNT as u32;
    let (_, generation) = store.begin_pool_history_retention_sweep(settings).expect("start sweep");
    store.close().await.expect("close owner");

    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("restarted store"));
    assert_eq!(
        store.pending_pool_history_retention_generation().expect("pending generation"),
        Some(generation)
    );
    let service = AgentHistoryService::new(Arc::clone(&store), directory.path().to_path_buf());
    let (stop, stopped) = watch::channel(false);
    let task = tokio::spawn(async move {
        service.run_retention_sweeps(AGENT_HISTORY_RETENTION_INTERVAL, stopped).await
    });
    wait_for_sample_bound(directory.path()).await;
    tokio::time::timeout(CONTINUATION_DEADLINE, async {
        loop {
            if store.load_pool_history_retention_outcome().expect("retention outcome").sweep
                == PoolHistoryRetentionSweepStatus::Completed
            {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("completed pending generation");
    stop.send(true).expect("stop signal");
    task.await.expect("scheduler joined").expect("scheduler stopped");
    assert_eq!(
        store.pending_pool_history_retention_generation().expect("settled generation"),
        None
    );

    let database = store::sql_database_path(directory.path());
    let mut connection =
        diesel::SqliteConnection::establish(database.to_str().expect("database path"))
            .expect("connection");
    let recorded: GenerationRow = diesel::sql_query(
        "SELECT sweep_generation AS generation FROM pool_history_retention_settings",
    )
    .get_result(&mut connection)
    .expect("recorded generation");
    assert_eq!(recorded.generation, i64::try_from(generation).expect("generation bound"));
}

#[tokio::test]
async fn retention_scheduler_settles_peer_generation_started_after_startup() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    seed_capacity_samples(directory.path());
    let mut settings = store.load_pool_history_retention().expect("settings");
    settings.capacity_sample_limit = RETAINED_SAMPLE_COUNT as u32;
    let (_, startup_generation) =
        store.begin_pool_history_retention_sweep(settings).expect("startup sweep");
    let barrier = Arc::new(Barrier::new(STATUS_WRITE_BARRIER_PARTICIPANTS));
    let service = AgentHistoryService::new(Arc::clone(&store), directory.path().to_path_buf())
        .with_retention_status_write_barrier(Arc::clone(&barrier));
    let (stop, stopped) = watch::channel(false);
    let task =
        tokio::spawn(
            async move { service.run_retention_sweeps(PEER_SWEEP_INTERVAL, stopped).await },
        );
    wait_for_sample_bound(directory.path()).await;
    tokio::time::timeout(STARTUP_DEADLINE, barrier.wait()).await.expect("startup sweep drained");

    clear_capacity_samples(directory.path());
    seed_capacity_samples(directory.path());
    let peer = Arc::new(store::open_peer_sql_store(directory.path()).expect("peer store"));
    let (_, generation) = peer.begin_pool_history_retention_sweep(settings).expect("peer sweep");
    assert!(generation > startup_generation);
    let peer_service = AgentHistoryService::new(Arc::clone(&peer), directory.path().to_path_buf());
    assert!(peer_service.sweep_configured_tick().await.expect("bounded peer sweep"));
    assert_eq!(
        peer.pending_pool_history_retention_generation().expect("peer pending generation"),
        Some(generation)
    );
    drop(peer_service);
    drop(peer);

    tokio::time::timeout(STARTUP_DEADLINE, barrier.wait())
        .await
        .expect("release startup status write");
    tokio::time::timeout(STARTUP_DEADLINE, barrier.wait())
        .await
        .expect("startup status write finished");

    tokio::time::timeout(CONTINUATION_DEADLINE, barrier.wait())
        .await
        .expect("scheduler drained peer generation");
    tokio::time::timeout(STARTUP_DEADLINE, barrier.wait())
        .await
        .expect("release peer status write");
    tokio::time::timeout(STARTUP_DEADLINE, barrier.wait())
        .await
        .expect("peer status write finished");

    wait_for_sample_bound(directory.path()).await;
    tokio::time::timeout(CONTINUATION_DEADLINE, async {
        loop {
            if store.load_pool_history_retention_outcome().expect("retention outcome").sweep
                == PoolHistoryRetentionSweepStatus::Completed
            {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .expect("completed peer generation");
    assert_eq!(
        store.pending_pool_history_retention_generation().expect("settled peer generation"),
        None
    );
    stop.send(true).expect("stop signal");
    task.await.expect("scheduler joined").expect("scheduler stopped");
}

#[tokio::test]
async fn late_gui_tick_preserves_initiating_sweep_terminal_status() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let peer = store::open_peer_sql_store(directory.path()).expect("peer store");
    let settings = peer.load_pool_history_retention().expect("settings");
    let (_, generation) = peer.begin_pool_history_retention_sweep(settings).expect("peer sweep");
    let barrier = Arc::new(Barrier::new(STATUS_WRITE_BARRIER_PARTICIPANTS));
    let service = AgentHistoryService::new(Arc::clone(&store), directory.path().to_path_buf())
        .with_retention_status_write_barrier(Arc::clone(&barrier));
    let (stop, stopped) = watch::channel(false);
    let task = tokio::spawn(async move {
        service.run_retention_sweeps(AGENT_HISTORY_RETENTION_INTERVAL, stopped).await
    });
    tokio::time::timeout(STARTUP_DEADLINE, barrier.wait())
        .await
        .expect("GUI tick reached pending status write");

    let failure = PoolHistoryRetentionSweepStatus::Failed {
        reason: Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable }
            .code()
            .to_owned(),
    };
    peer.finish_pool_history_retention_sweep(generation, failure.clone())
        .expect("initiating terminal write");
    tokio::time::timeout(STARTUP_DEADLINE, barrier.wait())
        .await
        .expect("GUI tick released after initiating write");
    tokio::time::timeout(STARTUP_DEADLINE, barrier.wait())
        .await
        .expect("GUI tick finished recovery write");
    assert_eq!(
        store.load_pool_history_retention_outcome().expect("terminal outcome").sweep,
        failure
    );
    stop.send(true).expect("stop signal");
    task.await.expect("scheduler joined").expect("scheduler stopped");
}

#[tokio::test]
async fn retention_scheduler_records_pending_generation_failure_after_restart() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let settings = store.load_pool_history_retention().expect("settings");
    let (_, generation) = store.begin_pool_history_retention_sweep(settings).expect("start sweep");
    store.close().await.expect("close owner");

    let blocked_root = directory.path().join("agent-artifacts");
    std::fs::write(&blocked_root, b"").expect("block artifact directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("restarted store"));
    let service = AgentHistoryService::new(Arc::clone(&store), directory.path().to_path_buf());
    let (_stop, stopped) = watch::channel(false);
    let failure = tokio::time::timeout(
        STARTUP_DEADLINE,
        service.run_retention_sweeps(AGENT_HISTORY_RETENTION_INTERVAL, stopped),
    )
    .await
    .expect("failed startup sweep")
    .expect_err("retention failure");
    assert_eq!(
        store.load_pool_history_retention_outcome().expect("failed outcome").sweep,
        PoolHistoryRetentionSweepStatus::Failed { reason: failure.code().to_owned() }
    );
    assert_eq!(
        store.pending_pool_history_retention_generation().expect("settled generation"),
        None
    );

    let database = store::sql_database_path(directory.path());
    let mut connection =
        diesel::SqliteConnection::establish(database.to_str().expect("database path"))
            .expect("connection");
    let recorded: GenerationRow = diesel::sql_query(
        "SELECT sweep_generation AS generation FROM pool_history_retention_settings",
    )
    .get_result(&mut connection)
    .expect("recorded generation");
    assert_eq!(recorded.generation, i64::try_from(generation).expect("generation bound"));
}

#[derive(QueryableByName)]
struct RunCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct GenerationRow {
    #[diesel(sql_type = BigInt)]
    generation: i64,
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
