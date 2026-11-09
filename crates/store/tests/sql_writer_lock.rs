#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use diesel::connection::SimpleConnection;
use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::Error;
use store::{
    DATABASE_REPLACED, LocalDirectoryPath, MIGRATIONS, PEER_PRESENCE_LOCK_SUFFIX, RepositoryRecord,
    ReviewDraftState, SQL_WRITER_BATCH_JOB_LIMIT, SqlStore, WRITER_LOCK_SUFFIX, WRITER_LOCK_WAIT,
    hold_writer_lock_for_test, open_app_sql_store, open_migrated, open_peer_sql_store,
    sidecar_path, sql_database_path,
};

use crate::sql_support::{
    BASE_TIMESTAMP, EMBEDDED_MIGRATION_COUNT, LATEST_MIGRATION_VERSION, provider_account,
    provider_repository, pull_request, repository, review_draft, scratch, seeded_id, seeded_oid,
    user_table_names, worktree,
};

diesel::table! {
    #[sql_name = "__diesel_schema_migrations"]
    recorded_migrations (version) {
        version -> Text,
    }
}

const APP_DATA_CHILD: &str = "gitvane";
const BACKUP_CHILD: &str = "backup";
const BACKUP_FILE_NAME: &str = "backup.sqlite3";
const REFUSED_BACKUP_FILE_NAME: &str = "refused.sqlite3";
const WRITER_LOCK_OPERATION: &str = "sql_writer_lock";
const WRITER_LOCK_VERSION: &str = "00000000000131";
const RESTORE_OPERATION: &str = "sql_store_restore";
const IDENTITY_OPERATION: &str = "sql_database_identity";
const REPLACEMENT_SUFFIX: &str = "-replacement";
const REPLACED_ROW_COUNT: usize = 1;
const BUSY_SLACK: Duration = Duration::from_secs(3);
const QUEUED_WAIT_SLACK: Duration = Duration::from_secs(1);
const QUEUE_STAGGER: Duration = Duration::from_secs(2);
const ACQUISITION_BOUND: Duration = Duration::from_secs(30);
const STARVATION_BOUND: Duration = Duration::from_secs(4);
const STARVATION_APP_WRITES: usize = 20;
const BATCH_HOLD: Duration = Duration::from_millis(800);
const DISPATCH_BOUND: Duration = Duration::from_secs(30);
const SEQUENTIAL_WRITES: usize = 5;
const GROUPED_GROUPS: usize = 2;
const APP_INDEX_BASE: usize = 0x1000;
const PEER_INDEX_BASE: usize = 0x2000;
const BUSY_INDEX: usize = 0x10;
const AFTER_RELEASE_INDEX: usize = 0x11;
const SEED_INDEX: usize = 0x12;
const EXPECTED_LOCK_FILE_MODE: u32 = 0o600;
const RELEASE_DELAY: Duration = Duration::from_millis(500);
const SUBMISSION_HEAD_SEED: &str = "aa";
const SUBMISSION_STARTED_AT: i64 = BASE_TIMESTAMP + 1;
const PENDING_BACKFILL_RESET: &str = "PRAGMA user_version = 0";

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

async fn wait_for_acquisitions_above(sql_store: &SqlStore, floor: u64) {
    tokio::time::timeout(ACQUISITION_BOUND, async {
        while sql_store.writer_lock_acquisitions() <= floor {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("writer lock acquired");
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
    assert!(waited >= WRITER_LOCK_WAIT, "waited {waited:?}");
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

    let holder_floor = sql_store.writer_lock_acquisitions();
    let holder = {
        let sql_store = Arc::clone(&sql_store);
        tokio::spawn(async move { sql_store.hold_interactive_lane(BATCH_HOLD).await })
    };
    wait_for_acquisitions_above(&sql_store, holder_floor).await;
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
async fn a_peer_committing_back_to_back_cannot_starve_the_other_writer() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let app_store = open_app_sql_store(&app_dir).expect("app store opened");
    let peer_store = Arc::new(open_peer_sql_store(&app_dir).expect("peer store opened"));
    let stop = Arc::new(AtomicBool::new(false));
    let peer_progress = Arc::new(AtomicU64::new(0));
    let saturator = {
        let peer_store = Arc::clone(&peer_store);
        let stop = Arc::clone(&stop);
        let peer_progress = Arc::clone(&peer_progress);
        tokio::spawn(async move {
            let mut commits = 0_u64;
            let mut busy = 0_u64;
            while !stop.load(Ordering::SeqCst) {
                match peer_store.upsert_repository(indexed_repository(PEER_INDEX_BASE)).await {
                    Ok(()) => {
                        commits += 1;
                        peer_progress.store(commits, Ordering::SeqCst);
                    }
                    Err(Error::StoreBusy { .. }) => busy += 1,
                    Err(other) => return Err(other),
                }
            }
            Ok((commits, busy))
        })
    };
    wait_for_acquisitions_above(&peer_store, 0).await;

    let mut app_busy = 0_u64;
    let mut slowest = Duration::ZERO;
    for write in 0..STARVATION_APP_WRITES {
        let started = Instant::now();
        match app_store.upsert_repository(indexed_repository(APP_INDEX_BASE + write)).await {
            Ok(()) => {}
            Err(Error::StoreBusy { .. }) => app_busy += 1,
            Err(other) => panic!("app write failed: {other:?}"),
        }
        slowest = slowest.max(started.elapsed());
        let seen = peer_progress.load(Ordering::SeqCst);
        tokio::time::timeout(STARVATION_BOUND, async {
            while peer_progress.load(Ordering::SeqCst) <= seen {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("peer committed between app writes");
    }
    stop.store(true, Ordering::SeqCst);
    let (peer_commits, peer_busy) =
        saturator.await.expect("saturator joined").expect("saturator committed");

    assert_eq!(app_busy, 0);
    assert_eq!(peer_busy, 0);
    assert!(slowest <= STARVATION_BOUND, "slowest app write took {slowest:?}");
    assert!(peer_commits >= STARVATION_APP_WRITES as u64, "peer committed {peer_commits}");
    assert_eq!(stored_rows(&app_store).await, STARVATION_APP_WRITES + 1);
}

#[tokio::test]
async fn a_queued_writer_is_refused_within_the_bound_of_its_own_dispatch() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let sql_store = Arc::new(open_app_sql_store(&app_dir).expect("store opened"));
    sql_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");
    let held = hold_writer_lock_for_test(&sql_database_path(&app_dir), WRITER_LOCK_WAIT)
        .expect("writer lock held");

    let dispatched_before = sql_store.dispatched_round_trips();
    let first = {
        let sql_store = Arc::clone(&sql_store);
        tokio::spawn(
            async move { sql_store.upsert_repository(indexed_repository(BUSY_INDEX)).await },
        )
    };
    wait_for_dispatched(&sql_store, dispatched_before + 1).await;
    tokio::time::sleep(QUEUE_STAGGER).await;
    let started = Instant::now();
    let queued = sql_store.upsert_repository(indexed_repository(AFTER_RELEASE_INDEX)).await;
    let waited = started.elapsed();
    let first = first.await.expect("first joined");
    drop(held);

    assert!(matches!(first, Err(Error::StoreBusy { operation: WRITER_LOCK_OPERATION, .. })));
    assert!(matches!(queued, Err(Error::StoreBusy { operation: WRITER_LOCK_OPERATION, .. })));
    assert!(waited <= WRITER_LOCK_WAIT + QUEUED_WAIT_SLACK, "queued writer waited {waited:?}");
    assert_eq!(stored_rows(&sql_store).await, 1);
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
fn the_writer_lock_migration_marks_the_profile_and_changes_no_schema() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated database");
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), EMBEDDED_MIGRATION_COUNT);
    let applied = connection.applied_migrations().expect("applied migrations");
    assert_eq!(applied.len(), EMBEDDED_MIGRATION_COUNT);
    let previews =
        connection.revert_last_migration(MIGRATIONS).expect("previews migration reverted");
    assert_eq!(previews.to_string(), format!("{LATEST_MIGRATION_VERSION:014}"));
    let resolutions =
        connection.revert_last_migration(MIGRATIONS).expect("resolutions migration reverted");
    assert_eq!(resolutions.to_string(), format!("{:014}", LATEST_MIGRATION_VERSION - 1));
    let review_marks =
        connection.revert_last_migration(MIGRATIONS).expect("review marks migration reverted");
    assert_eq!(review_marks.to_string(), format!("{:014}", LATEST_MIGRATION_VERSION - 2));
    let rename = connection.revert_last_migration(MIGRATIONS).expect("rename migration reverted");
    assert_eq!(rename.to_string(), format!("{:014}", LATEST_MIGRATION_VERSION - 3));
    let tables_before = user_table_names(&mut connection);
    assert!(!tables_before.is_empty());

    let reverted = connection.revert_last_migration(MIGRATIONS).expect("writer lock reverted");
    assert_eq!(reverted.to_string(), WRITER_LOCK_VERSION);
    assert_eq!(
        connection.applied_migrations().expect("applied after revert").len(),
        EMBEDDED_MIGRATION_COUNT - 5
    );
    assert_eq!(user_table_names(&mut connection), tables_before);
}

#[tokio::test]
async fn a_binary_one_migration_behind_the_latest_refuses_the_profile() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let path = sql_database_path(&app_dir);
    std::fs::create_dir_all(&app_dir).expect("app data directory");
    let mut connection = open_migrated(&path).expect("migrated database");
    diesel::insert_into(recorded_migrations::table)
        .values(recorded_migrations::version.eq(format!("{:014}", LATEST_MIGRATION_VERSION + 1)))
        .execute(&mut connection)
        .expect("newer migration version recorded");
    drop(connection);
    let ahead = (EMBEDDED_MIGRATION_COUNT + 1) as u32;
    let embedded = EMBEDDED_MIGRATION_COUNT as u32;

    match open_migrated(&path) {
        Ok(_) => panic!("a profile from a newer build was adopted"),
        Err(Error::Migration { version_found, version_expected }) => {
            assert_eq!(version_found, ahead);
            assert_eq!(version_expected, embedded);
        }
        Err(other) => panic!("wrong refusal for the app open: {other:?}"),
    }
    match open_peer_sql_store(&app_dir) {
        Ok(_) => panic!("a peer adopted a profile from a newer build"),
        Err(Error::PeerDatabaseNewer { version_found, version_expected }) => {
            assert_eq!(version_found, ahead);
            assert_eq!(version_expected, embedded);
        }
        Err(other) => panic!("wrong refusal for the peer open: {other:?}"),
    }
}

fn store_with_pending_backfill(path: &Path) {
    let mut connection = open_migrated(path).expect("migrated database");
    connection.batch_execute(PENDING_BACKFILL_RESET).expect("backfill marked pending");
}

#[test]
fn an_open_that_needs_a_backfill_is_refused_while_a_peer_holds_the_writer_lock() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    store_with_pending_backfill(&path);
    let held = hold_writer_lock_for_test(&path, WRITER_LOCK_WAIT).expect("writer lock held");

    let started = Instant::now();
    let refused = open_migrated(&path);
    let waited = started.elapsed();
    drop(held);

    assert!(matches!(refused, Err(Error::StoreBusy { operation: WRITER_LOCK_OPERATION, .. })));
    assert!(waited >= WRITER_LOCK_WAIT, "waited {waited:?}");
    assert!(waited <= WRITER_LOCK_WAIT + BUSY_SLACK, "waited {waited:?}");
    open_migrated(&path).expect("open after the peer released");
}

#[test]
fn an_open_that_needs_a_backfill_waits_for_the_peer_and_proceeds_once_it_releases() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    store_with_pending_backfill(&path);
    let held = hold_writer_lock_for_test(&path, WRITER_LOCK_WAIT).expect("writer lock held");
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(RELEASE_DELAY);
        drop(held);
    });

    let started = Instant::now();
    let opened = open_migrated(&path);
    let waited = started.elapsed();
    releaser.join().expect("releaser joined");

    opened.expect("open proceeded after the peer released");
    assert!(waited >= RELEASE_DELAY, "waited {waited:?}");
    assert!(waited < WRITER_LOCK_WAIT, "waited {waited:?}");
}

#[test]
fn an_open_with_no_pending_work_does_not_contend_for_the_writer_lock() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    drop(open_migrated(&path).expect("migrated database"));
    let held = hold_writer_lock_for_test(&path, WRITER_LOCK_WAIT).expect("writer lock held");

    let started = Instant::now();
    let opened = open_migrated(&path);
    let waited = started.elapsed();
    drop(held);

    opened.expect("read-only open while a peer commits");
    assert!(waited < WRITER_LOCK_WAIT, "waited {waited:?}");
}

async fn seed_review_draft(app_dir: &Path, state: ReviewDraftState) -> store::RecordId {
    let head = seeded_oid(SUBMISSION_HEAD_SEED);
    let sql_store = open_app_sql_store(app_dir).expect("store opened");
    sql_store.upsert_repository(repository()).await.expect("repository written");
    sql_store.upsert_worktree(worktree()).await.expect("worktree written");
    sql_store.upsert_provider_account(provider_account()).await.expect("account written");
    sql_store
        .upsert_provider_repository(provider_repository())
        .await
        .expect("provider repository written");
    sql_store.upsert_pull_request(pull_request(&head)).await.expect("pull request written");
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    sql_store.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");
    if state != ReviewDraftState::Drafting {
        sql_store
            .transition_review_draft_state(
                draft.id.clone(),
                ReviewDraftState::Drafting,
                state,
                SUBMISSION_STARTED_AT,
            )
            .await
            .expect("draft transitioned");
    }
    sql_store.close().await.expect("store closed");
    draft.id
}

async fn draft_state(sql_store: &SqlStore, id: &store::RecordId) -> ReviewDraftState {
    sql_store
        .find_review_draft(id.clone())
        .await
        .expect("draft lookup")
        .expect("draft present")
        .state
}

#[tokio::test]
async fn an_open_with_an_interrupted_submission_waits_for_the_peer_and_recovers_after_release() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let draft_id = seed_review_draft(&app_dir, ReviewDraftState::Submitting).await;
    let held = hold_writer_lock_for_test(&sql_database_path(&app_dir), WRITER_LOCK_WAIT)
        .expect("writer lock held");
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(RELEASE_DELAY);
        drop(held);
    });

    let started = Instant::now();
    let opened = open_app_sql_store(&app_dir);
    let waited = started.elapsed();
    releaser.join().expect("releaser joined");

    let sql_store = opened.expect("open recovered after the peer released");
    assert!(waited >= RELEASE_DELAY, "waited {waited:?}");
    assert!(waited < WRITER_LOCK_WAIT, "waited {waited:?}");
    assert_eq!(draft_state(&sql_store, &draft_id).await, ReviewDraftState::Unconfirmed);
}

#[tokio::test]
async fn an_open_with_an_interrupted_submission_is_refused_while_a_peer_holds_the_writer_lock() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let draft_id = seed_review_draft(&app_dir, ReviewDraftState::Submitting).await;
    let held = hold_writer_lock_for_test(&sql_database_path(&app_dir), WRITER_LOCK_WAIT)
        .expect("writer lock held");

    let started = Instant::now();
    let refused = open_app_sql_store(&app_dir);
    let waited = started.elapsed();
    drop(held);

    assert!(matches!(refused, Err(Error::StoreBusy { operation: WRITER_LOCK_OPERATION, .. })));
    assert!(waited >= WRITER_LOCK_WAIT, "waited {waited:?}");
    assert!(waited <= WRITER_LOCK_WAIT + BUSY_SLACK, "waited {waited:?}");
    let recovered = open_app_sql_store(&app_dir).expect("open after the peer released");
    assert_eq!(draft_state(&recovered, &draft_id).await, ReviewDraftState::Unconfirmed);
}

#[tokio::test]
async fn an_open_with_nothing_to_recover_does_not_contend_for_the_writer_lock() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let draft_id = seed_review_draft(&app_dir, ReviewDraftState::Drafting).await;
    let held = hold_writer_lock_for_test(&sql_database_path(&app_dir), WRITER_LOCK_WAIT)
        .expect("writer lock held");

    let started = Instant::now();
    let opened = open_app_sql_store(&app_dir);
    let waited = started.elapsed();
    drop(held);

    let sql_store = opened.expect("open while a peer holds the writer lock");
    assert!(waited < WRITER_LOCK_WAIT, "waited {waited:?}");
    assert_eq!(draft_state(&sql_store, &draft_id).await, ReviewDraftState::Drafting);
}

fn replace_database_file(app_dir: &Path, replacement: &Path) {
    let database_path = sql_database_path(app_dir);
    let held = hold_writer_lock_for_test(&database_path, WRITER_LOCK_WAIT)
        .expect("restoring process holds the writer lock");
    std::fs::rename(replacement, &database_path).expect("database file replaced");
    for suffix in [store::WAL_SIDECAR_SUFFIX, store::SHM_SIDECAR_SUFFIX] {
        let sidecar = sidecar_path(&database_path, suffix);
        if sidecar.exists() {
            std::fs::remove_file(sidecar).expect("stale sidecar removed");
        }
    }
    drop(held);
}

#[tokio::test]
async fn a_commit_from_a_handle_whose_database_file_was_replaced_is_refused_and_stays_refused() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let replacement = sidecar_path(&backup_path, REPLACEMENT_SUFFIX);
    let stale_store = open_app_sql_store(&app_dir).expect("store opened");
    stale_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");
    stale_store.backup_to(backup_path.clone()).await.expect("backup taken");
    std::fs::copy(&backup_path, &replacement).expect("replacement staged");
    stale_store.upsert_repository(indexed_repository(BUSY_INDEX)).await.expect("row after backup");
    assert_eq!(stored_rows(&stale_store).await, 2);

    replace_database_file(&app_dir, &replacement);

    for attempt in 0..SEQUENTIAL_WRITES {
        let refused =
            stale_store.upsert_repository(indexed_repository(APP_INDEX_BASE + attempt)).await;
        match refused {
            Err(Error::Store { operation: IDENTITY_OPERATION, detail, .. }) => {
                assert_eq!(detail, DATABASE_REPLACED);
            }
            other => panic!("stale commit was not refused: {other:?}"),
        }
    }
    drop(stale_store);

    let restored_store = open_app_sql_store(&app_dir).expect("store opened on the new file");
    assert_eq!(stored_rows(&restored_store).await, REPLACED_ROW_COUNT);
    restored_store
        .upsert_repository(indexed_repository(AFTER_RELEASE_INDEX))
        .await
        .expect("restored handle writes");
    assert_eq!(stored_rows(&restored_store).await, REPLACED_ROW_COUNT + 1);
}

#[tokio::test]
async fn a_peer_commit_after_the_database_file_was_replaced_is_refused_while_a_new_handle_writes() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let replacement = sidecar_path(&backup_path, REPLACEMENT_SUFFIX);
    let app_store = open_app_sql_store(&app_dir).expect("app store opened");
    app_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");
    app_store.backup_to(backup_path.clone()).await.expect("backup taken");
    std::fs::copy(&backup_path, &replacement).expect("replacement staged");
    drop(app_store);
    let peer_store = open_peer_sql_store(&app_dir).expect("peer store opened");
    peer_store.upsert_repository(indexed_repository(BUSY_INDEX)).await.expect("peer writes");

    replace_database_file(&app_dir, &replacement);

    let refused = peer_store.upsert_repository(indexed_repository(AFTER_RELEASE_INDEX)).await;
    assert!(matches!(
        refused,
        Err(Error::Store { operation: IDENTITY_OPERATION, ref detail, .. })
            if detail.as_str() == DATABASE_REPLACED
    ));

    let restored_store = open_app_sql_store(&app_dir).expect("store opened on the new file");
    restored_store
        .upsert_repository(indexed_repository(APP_INDEX_BASE))
        .await
        .expect("restored handle writes");
    assert_eq!(stored_rows(&restored_store).await, REPLACED_ROW_COUNT + 1);
}

fn sidecar_length(path: &Path) -> u64 {
    std::fs::metadata(path).expect("wal sidecar present").len()
}

#[tokio::test]
async fn closing_a_handle_whose_database_file_was_replaced_leaves_the_new_handle_wal_intact() {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let database_path = sql_database_path(&app_dir);
    let wal_path = sidecar_path(&database_path, store::WAL_SIDECAR_SUFFIX);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let replacement = sidecar_path(&backup_path, REPLACEMENT_SUFFIX);
    let app_store = open_app_sql_store(&app_dir).expect("app store opened");
    app_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");
    drop(app_store);
    let stale_store = open_peer_sql_store(&app_dir).expect("peer store opened");
    stale_store.upsert_repository(indexed_repository(BUSY_INDEX)).await.expect("peer writes");
    assert!(wal_path.exists(), "the stale handle has no wal");
    let stale_rows = stored_rows(&stale_store).await;
    assert!(stale_rows > REPLACED_ROW_COUNT, "stale rows {stale_rows}");
    stale_store.backup_to(backup_path.clone()).await.expect("backup taken");
    std::fs::copy(&backup_path, &replacement).expect("replacement staged");

    std::fs::rename(&replacement, &database_path).expect("database file replaced");

    let fresh_store = open_app_sql_store(&app_dir).expect("store opened on the new file");
    fresh_store
        .upsert_repository(indexed_repository(AFTER_RELEASE_INDEX))
        .await
        .expect("fresh handle writes");
    let fresh_rows = stored_rows(&fresh_store).await;
    assert_eq!(fresh_rows, stale_rows + 1);
    let fresh_wal_length = sidecar_length(&wal_path);
    assert!(fresh_wal_length > 0, "the fresh handle wrote no wal frames");

    let closed = stale_store.close().await;
    assert!(
        matches!(
            closed,
            Err(Error::Store { operation: IDENTITY_OPERATION, ref detail, .. })
                if detail.as_str() == DATABASE_REPLACED
        ),
        "stale close returned {closed:?}"
    );
    drop(stale_store);

    assert_eq!(sidecar_length(&wal_path), fresh_wal_length);
    assert_eq!(stored_rows(&fresh_store).await, fresh_rows);
}

#[tokio::test]
async fn backing_up_a_handle_whose_database_file_was_replaced_is_refused_and_leaves_the_new_wal_intact()
 {
    let directory = scratch();
    let app_dir = app_data_dir(directory.path());
    let database_path = sql_database_path(&app_dir);
    let wal_path = sidecar_path(&database_path, store::WAL_SIDECAR_SUFFIX);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let refused_path = directory.path().join(BACKUP_CHILD).join(REFUSED_BACKUP_FILE_NAME);
    let replacement = sidecar_path(&backup_path, REPLACEMENT_SUFFIX);
    let app_store = open_app_sql_store(&app_dir).expect("app store opened");
    app_store.upsert_repository(indexed_repository(SEED_INDEX)).await.expect("seed written");
    drop(app_store);
    let stale_store = open_peer_sql_store(&app_dir).expect("peer store opened");
    stale_store.upsert_repository(indexed_repository(BUSY_INDEX)).await.expect("peer writes");
    assert!(wal_path.exists(), "the stale handle has no wal");
    let stale_rows = stored_rows(&stale_store).await;
    assert!(stale_rows > REPLACED_ROW_COUNT, "stale rows {stale_rows}");
    stale_store.backup_to(backup_path.clone()).await.expect("backup taken");
    std::fs::copy(&backup_path, &replacement).expect("replacement staged");
    std::fs::rename(&replacement, &database_path).expect("database file replaced");
    let fresh_store = open_app_sql_store(&app_dir).expect("store opened on the new file");
    fresh_store
        .upsert_repository(indexed_repository(AFTER_RELEASE_INDEX))
        .await
        .expect("fresh handle writes");
    let fresh_rows = stored_rows(&fresh_store).await;
    assert_eq!(fresh_rows, stale_rows + 1);
    let fresh_wal_length = sidecar_length(&wal_path);
    assert!(fresh_wal_length > 0, "the fresh handle wrote no wal frames");

    let refused = stale_store.backup_to(refused_path.clone()).await;

    assert!(
        matches!(
            refused,
            Err(Error::Store { operation: IDENTITY_OPERATION, ref detail, .. })
                if detail.as_str() == DATABASE_REPLACED
        ),
        "stale backup returned {refused:?}"
    );
    assert!(!refused_path.exists(), "a backup file was written");
    assert_eq!(sidecar_length(&wal_path), fresh_wal_length);
    assert_eq!(stored_rows(&fresh_store).await, fresh_rows);
}
