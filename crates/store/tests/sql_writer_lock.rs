#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use diesel::migration::MigrationSource;
use diesel_migrations::MigrationHarness;
use shared_errors::{AgentBusRejection, Error};
use store::{
    LocalDirectoryPath, MIGRATIONS, PEER_PRESENCE_LOCK_SUFFIX, RepositoryRecord,
    SQL_WRITER_BATCH_JOB_LIMIT, SqlStore, WRITER_LOCK_SUFFIX, WRITER_LOCK_WAIT,
    hold_writer_lock_for_test, open_app_sql_store, open_migrated, open_peer_sql_store,
    sidecar_path, sql_database_path,
};

use crate::sql_support::{
    BASE_TIMESTAMP, EMBEDDED_MIGRATION_COUNT, LATEST_MIGRATION_VERSION, scratch, seeded_id,
};

const APP_DATA_CHILD: &str = "gitvane";
const BACKUP_CHILD: &str = "backup";
const BACKUP_FILE_NAME: &str = "backup.sqlite3";
const WRITER_LOCK_OPERATION: &str = "sql_writer_lock";
const RESTORE_OPERATION: &str = "sql_store_restore";
const BUSY_SLACK: Duration = Duration::from_secs(3);
const HOLD_START_SETTLE: Duration = Duration::from_millis(150);
const BATCH_HOLD: Duration = Duration::from_millis(800);
const DISPATCH_BOUND: Duration = Duration::from_secs(30);
const SEQUENTIAL_WRITES: usize = 5;
const GROUPED_GROUPS: usize = 2;
const CONTENDED_WRITES: usize = 40;
const APP_INDEX_BASE: usize = 0x1000;
const PEER_INDEX_BASE: usize = 0x2000;
const BUSY_INDEX: usize = 0x10;
const AFTER_RELEASE_INDEX: usize = 0x11;
const SEED_INDEX: usize = 0x12;
const NFS_SUPER_MAGIC: u64 = 0x6969;
const SMB2_MAGIC_NUMBER: u64 = 0xfe53_4d42;
const CIFS_MAGIC_NUMBER: u64 = 0xff53_4d42;
const MACOS_NETWORK_KINDS: [&str; 4] = ["nfs", "smbfs", "afpfs", "webdav"];
const EXPECTED_LOCK_FILE_MODE: u32 = 0o600;

fn indexed_repository(index: usize) -> RepositoryRecord {
    let seed = format!("{index:04x}");
    RepositoryRecord {
        id: seeded_id(&seed),
        canonical_git_dir: LocalDirectoryPath::parse(&format!("/workspace/lock/{seed}/.git"))
            .expect("canonical git dir"),
        display_name: format!("lock-{seed}"),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: None,
    }
}

async fn stored_rows(sql_store: &SqlStore) -> usize {
    sql_store.list_repositories().await.expect("repositories listed").len()
}

async fn wait_for_dispatched(sql_store: &SqlStore, expected: u64) {
    tokio::time::timeout(DISPATCH_BOUND, async {
        while sql_store.dispatched_round_trips() < expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("writes dispatched");
}

fn app_data_dir(root: &Path) -> std::path::PathBuf {
    root.join(APP_DATA_CHILD)
}

#[tokio::test]
async fn a_held_writer_lock_returns_store_busy_within_the_bound_and_writes_pass_after_release() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let sql_store = open_app_sql_store(&app_dir).expect("store opened");
    sql_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");
    let held = hold_writer_lock_for_test(&sql_database_path(&app_dir), WRITER_LOCK_WAIT)
        .expect("writer lock held");

    let started = Instant::now();
    let refused = sql_store.upsert_repository(indexed_repository(BUSY_INDEX)).await;
    let waited = started.elapsed();
    drop(held);

    assert!(matches!(refused, Err(Error::StoreBusy { operation: WRITER_LOCK_OPERATION, .. })));
    assert!(waited >= WRITER_LOCK_WAIT.saturating_sub(HOLD_START_SETTLE), "waited {waited:?}");
    assert!(waited <= WRITER_LOCK_WAIT + BUSY_SLACK, "waited {waited:?}");
    assert_eq!(stored_rows(&sql_store).await, 1);

    sql_store
        .upsert_repository(indexed_repository(AFTER_RELEASE_INDEX))
        .await
        .expect("write after release");
    assert_eq!(stored_rows(&sql_store).await, 2);
}

#[tokio::test]
async fn the_writer_lock_sidecar_is_private_and_next_to_the_database() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let sql_store = open_app_sql_store(&app_dir).expect("store opened");
    sql_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");

    let lock_path = sidecar_path(&sql_database_path(&app_dir), WRITER_LOCK_SUFFIX);
    let metadata = std::fs::symlink_metadata(&lock_path).expect("writer lock sidecar");
    use std::os::unix::fs::PermissionsExt;
    assert!(metadata.is_file());
    assert_eq!(metadata.permissions().mode() & 0o777, EXPECTED_LOCK_FILE_MODE);
}

#[tokio::test]
async fn lock_acquisitions_equal_commit_groups() {
    let directory = scratch();
    let sql_store = Arc::new(open_app_sql_store(&app_data_dir(directory.path())).expect("opened"));
    sql_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");

    let before = sql_store.writer_lock_acquisitions();
    let groups_before = sql_store.grouped_writer_transactions();
    for write in 0..SEQUENTIAL_WRITES {
        sql_store
            .upsert_repository(indexed_repository(APP_INDEX_BASE + write))
            .await
            .expect("sequential write");
    }
    assert_eq!(sql_store.writer_lock_acquisitions() - before, SEQUENTIAL_WRITES as u64);
    assert_eq!(sql_store.grouped_writer_transactions(), groups_before);

    let holder = {
        let sql_store = Arc::clone(&sql_store);
        tokio::spawn(async move { sql_store.hold_interactive_lane(BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let acquisitions_before = sql_store.writer_lock_acquisitions();
    let groups_before = sql_store.grouped_writer_transactions();
    let dispatched_before = sql_store.dispatched_round_trips();
    let total_writes = SQL_WRITER_BATCH_JOB_LIMIT * GROUPED_GROUPS;
    let mut writes = tokio::task::JoinSet::new();
    for write in 0..total_writes {
        let sql_store = Arc::clone(&sql_store);
        writes.spawn(async move {
            sql_store.upsert_repository(indexed_repository(PEER_INDEX_BASE + write)).await
        });
    }
    wait_for_dispatched(&sql_store, dispatched_before + total_writes as u64).await;
    holder.await.expect("holder joined").expect("hold completed");
    while let Some(joined) = writes.join_next().await {
        joined.expect("write joined").expect("write committed");
    }

    let groups = sql_store.grouped_writer_transactions() - groups_before;
    let acquisitions = sql_store.writer_lock_acquisitions() - acquisitions_before;
    assert!(groups >= 1);
    assert_eq!(acquisitions, groups);
}

#[tokio::test]
async fn two_contending_writers_both_progress() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let app_store = Arc::new(open_app_sql_store(&app_dir).expect("app store opened"));
    let peer_store = Arc::new(open_peer_sql_store(&app_dir).expect("peer store opened"));

    let app_writer = {
        let app_store = Arc::clone(&app_store);
        tokio::spawn(async move {
            for write in 0..CONTENDED_WRITES {
                app_store.upsert_repository(indexed_repository(APP_INDEX_BASE + write)).await?;
            }
            Ok::<(), Error>(())
        })
    };
    let peer_writer = {
        let peer_store = Arc::clone(&peer_store);
        tokio::spawn(async move {
            for write in 0..CONTENDED_WRITES {
                peer_store.upsert_repository(indexed_repository(PEER_INDEX_BASE + write)).await?;
            }
            Ok::<(), Error>(())
        })
    };
    app_writer.await.expect("app writer joined").expect("app writer progressed");
    peer_writer.await.expect("peer writer joined").expect("peer writer progressed");

    assert_eq!(stored_rows(&app_store).await, CONTENDED_WRITES * 2);
}

#[tokio::test]
async fn a_restore_is_refused_while_a_peer_is_live_and_passes_after_it_leaves() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let app_store = open_app_sql_store(&app_dir).expect("app store opened");
    app_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");
    app_store.backup_to(backup_path.clone()).await.expect("backup taken");
    app_store.upsert_repository(indexed_repository(BUSY_INDEX)).await.expect("row after backup");
    let peer_store = open_peer_sql_store(&app_dir).expect("peer store opened");

    let refused = app_store.restore_from(backup_path.clone()).await;
    assert!(matches!(refused, Err(Error::StoreBusy { operation: RESTORE_OPERATION, .. })));
    assert_eq!(stored_rows(&app_store).await, 2);

    drop(peer_store);
    app_store.restore_from(backup_path).await.expect("restore after the peer left");
    assert_eq!(stored_rows(&app_store).await, 1);
    assert!(sidecar_path(&sql_database_path(&app_dir), PEER_PRESENCE_LOCK_SUFFIX).is_file());
}

#[test]
fn network_filesystems_are_classified_as_refused() {
    for kind in [NFS_SUPER_MAGIC, SMB2_MAGIC_NUMBER, CIFS_MAGIC_NUMBER] {
        assert!(!store::is_local_linux_filesystem(kind));
        assert!(matches!(
            store::require_local_linux_filesystem(kind),
            Err(Error::AgentBus { reason: AgentBusRejection::NetworkMountRefused })
        ));
    }
    for kind in MACOS_NETWORK_KINDS {
        assert!(!store::is_local_macos_filesystem(kind, true));
    }
    assert!(!store::is_local_macos_filesystem("apfs", false));
    assert!(store::is_local_macos_filesystem("apfs", true));
}

#[test]
fn the_latest_migration_marks_the_profile_writer_lock_and_changes_no_schema() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated database");
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), EMBEDDED_MIGRATION_COUNT);
    let applied = connection.applied_migrations().expect("applied migrations");
    assert_eq!(applied.len(), EMBEDDED_MIGRATION_COUNT);

    let reverted = connection.revert_last_migration(MIGRATIONS).expect("latest migration reverted");
    assert_eq!(reverted.to_string(), format!("{LATEST_MIGRATION_VERSION:014}"));
    assert_eq!(
        connection.applied_migrations().expect("applied after revert").len(),
        EMBEDDED_MIGRATION_COUNT - 1
    );
}
