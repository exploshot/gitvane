use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use shared_errors::Result;
use store::{
    LocalDirectoryPath, RepositoryRecord, SHM_SIDECAR_SUFFIX, SqlStore, WAL_SIDECAR_SUFFIX,
    open_app_sql_store, sidecar_path, sql_database_path,
};

use crate::sql_support::{BASE_TIMESTAMP, repository, scratch, seeded_id};

const APP_DATA_CHILD: &str = "gitvane";
const BACKUP_CHILD: &str = "backups";
const BACKUP_FILE_NAME: &str = "state.sqlite3.bak";
const SECOND_REPOSITORY_SEED: &str = "5c";
const SECOND_REPOSITORY_GIT_DIR: &str = "/workspace/ngg-review/.git";
const SECOND_REPOSITORY_NAME: &str = "ngg-review";
const SECOND_PINNED_RANK: i32 = 2;
const ROWS_BEFORE_BACKUP: usize = 1;
const ROWS_AFTER_MUTATION: usize = 2;
const CONCURRENT_READERS: usize = 8;

fn second_repository() -> RepositoryRecord {
    RepositoryRecord {
        id: seeded_id(SECOND_REPOSITORY_SEED),
        canonical_git_dir: LocalDirectoryPath::parse(SECOND_REPOSITORY_GIT_DIR)
            .expect("second canonical git dir"),
        display_name: SECOND_REPOSITORY_NAME.to_string(),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: Some(SECOND_PINNED_RANK),
    }
}

struct ReaderProbe {
    stop: AtomicBool,
    restored: AtomicBool,
    completed: AtomicUsize,
    completed_after_restore: AtomicUsize,
}

struct ReadOutcome {
    started_after_restore: bool,
    rows: Result<usize>,
}

async fn read_until_stopped(sql_store: Arc<SqlStore>, probe: Arc<ReaderProbe>) -> Vec<ReadOutcome> {
    let mut outcomes = Vec::new();
    while !probe.stop.load(Ordering::SeqCst) {
        let started_after_restore = probe.restored.load(Ordering::SeqCst);
        let rows = sql_store.list_repositories().await.map(|rows| rows.len());
        if started_after_restore {
            probe.completed_after_restore.fetch_add(1, Ordering::SeqCst);
        }
        probe.completed.fetch_add(1, Ordering::SeqCst);
        outcomes.push(ReadOutcome { started_after_restore, rows });
    }
    outcomes
}

async fn wait_for_count(counter: &AtomicUsize, target: usize) {
    while counter.load(Ordering::SeqCst) < target {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn closing_the_store_after_a_read_removes_the_write_ahead_sidecars() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let database = sql_database_path(&app_data_dir);
    let sidecars =
        [sidecar_path(&database, WAL_SIDECAR_SUFFIX), sidecar_path(&database, SHM_SIDECAR_SUFFIX)];
    let sql_store = open_app_sql_store(&app_data_dir).expect("sql store opened");

    sql_store.upsert_repository(repository()).await.expect("repository written");
    let rows = sql_store.list_repositories().await.expect("repository listing");
    assert_eq!(rows.len(), ROWS_BEFORE_BACKUP);
    let present_while_open = sidecars.iter().filter(|path| path.exists()).count();
    assert!(present_while_open > 0, "write ahead logging produced no sidecars");

    sql_store.close().await.expect("store closed");

    let lingering: Vec<&std::path::PathBuf> =
        sidecars.iter().filter(|path| path.exists()).collect();
    assert!(lingering.is_empty(), "sidecars survived the close: {lingering:?}");
}

#[tokio::test]
async fn a_restore_under_concurrent_reads_serves_the_restored_rows_without_reader_errors() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let sql_store = Arc::new(open_app_sql_store(&app_data_dir).expect("sql store opened"));
    sql_store.upsert_repository(repository()).await.expect("first repository written");
    sql_store.backup_to(backup_path.clone()).await.expect("backup taken");
    sql_store.upsert_repository(second_repository()).await.expect("second repository written");

    let probe = Arc::new(ReaderProbe {
        stop: AtomicBool::new(false),
        restored: AtomicBool::new(false),
        completed: AtomicUsize::new(0),
        completed_after_restore: AtomicUsize::new(0),
    });
    let readers: Vec<_> = (0..CONCURRENT_READERS)
        .map(|_| tokio::spawn(read_until_stopped(Arc::clone(&sql_store), Arc::clone(&probe))))
        .collect();
    wait_for_count(&probe.completed, CONCURRENT_READERS).await;

    sql_store.restore_from(backup_path).await.expect("backup restored");
    probe.restored.store(true, Ordering::SeqCst);
    wait_for_count(&probe.completed_after_restore, CONCURRENT_READERS).await;
    probe.stop.store(true, Ordering::SeqCst);

    let mut outcomes = Vec::new();
    for reader in readers {
        outcomes.extend(reader.await.expect("reader task joined"));
    }
    assert_eq!(outcomes.len(), probe.completed.load(Ordering::SeqCst));
    let failures: Vec<_> =
        outcomes.iter().filter_map(|outcome| outcome.rows.as_ref().err()).collect();
    assert!(failures.is_empty(), "readers failed during the restore: {failures:?}");
    let after_restore: Vec<usize> = outcomes
        .iter()
        .filter(|outcome| outcome.started_after_restore)
        .map(|outcome| outcome.rows.as_ref().copied().expect("reader outcome"))
        .collect();
    assert_eq!(after_restore.len(), probe.completed_after_restore.load(Ordering::SeqCst));
    assert!(after_restore.len() >= CONCURRENT_READERS);
    assert!(after_restore.iter().all(|rows| *rows == ROWS_BEFORE_BACKUP), "{after_restore:?}");
    for outcome in outcomes.iter().filter(|outcome| !outcome.started_after_restore) {
        let rows = outcome.rows.as_ref().copied().expect("reader outcome");
        assert!(rows == ROWS_BEFORE_BACKUP || rows == ROWS_AFTER_MUTATION);
    }

    let survivors = sql_store.list_repositories().await.expect("repository listing");
    assert_eq!(survivors, vec![repository()]);
}
