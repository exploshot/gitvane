use std::sync::Arc;
use std::time::{Duration, Instant};

use store::{
    LocalDirectoryPath, RepositoryRecord, SQL_WRITER_BATCH_JOB_LIMIT, SqlStore, WorktreePresence,
    WorktreeRecord,
};

use crate::sql_support::{BASE_TIMESTAMP, REPOSITORY_ID_SEED, repository, scratch, seeded_id};

const APP_DATA_CHILD: &str = "gitvane";
const LANE_HOLD: Duration = Duration::from_millis(1_500);
const READ_LATENCY_BOUND: Duration = Duration::from_millis(400);
const HOLD_START_SETTLE: Duration = Duration::from_millis(150);
const ENQUEUE_SETTLE: Duration = Duration::from_millis(60);
const FIRST_BATCH_HOLD: Duration = Duration::from_millis(400);
const SECOND_BATCH_HOLD: Duration = Duration::from_millis(60);
const INTERACTIVE_HOLD: Duration = Duration::from_millis(10);
const SEEDED_ROWS: usize = 1;
const MINIMUM_ROUND_TRIPS: u64 = 3;
const BATCH_HOLD: Duration = Duration::from_millis(800);
const CONCURRENT_WRITERS: usize = 8;
const WRITES_PER_WRITER: usize = 12;
const BATCH_INDEX_BASE: usize = 0x100;
const FIRST_GOOD_INDEX: usize = 0x10;
const REJECTED_INDEX: usize = 0x11;
const LAST_GOOD_INDEX: usize = 0x12;
const MIXED_BATCH_JOBS: u64 = 3;
const ORPHAN_REPOSITORY_SEED: &str = "ee";
const QUEUED_MAINTENANCE_JOBS: usize = 6;

async fn seeded_store(directory: &std::path::Path) -> Arc<SqlStore> {
    let store = store::open_app_sql_store(&directory.join(APP_DATA_CHILD)).expect("store opened");
    store.upsert_repository(repository()).await.expect("repository seeded");
    Arc::new(store)
}

#[tokio::test]
async fn a_read_is_served_while_the_interactive_lane_is_held() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(LANE_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;

    let started = Instant::now();
    let rows = store.list_repositories().await.expect("read served");
    let elapsed = started.elapsed();

    assert_eq!(rows.len(), SEEDED_ROWS);
    assert!(elapsed < READ_LATENCY_BOUND, "read took {elapsed:?}");
    assert!(!holder.is_finished());
    holder.await.expect("holder joined").expect("hold completed");
    assert!(store.dispatched_round_trips() >= MINIMUM_ROUND_TRIPS);
}

#[tokio::test]
async fn a_read_is_served_while_a_maintenance_job_runs() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_maintenance_lane(LANE_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;

    let started = Instant::now();
    let rows = store.list_repositories().await.expect("read served");
    let elapsed = started.elapsed();

    assert_eq!(rows.len(), SEEDED_ROWS);
    assert!(elapsed < READ_LATENCY_BOUND, "read took {elapsed:?}");
    assert!(!holder.is_finished());
    holder.await.expect("holder joined").expect("hold completed");
    assert!(store.dispatched_round_trips() >= MINIMUM_ROUND_TRIPS);
}

#[tokio::test]
async fn an_interactive_write_is_served_between_two_maintenance_batches() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let first_batch = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_maintenance_lane(FIRST_BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let second_batch = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_maintenance_lane(SECOND_BATCH_HOLD).await })
    };
    tokio::time::sleep(ENQUEUE_SETTLE).await;
    let interactive = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(INTERACTIVE_HOLD).await })
    };

    let first = first_batch.await.expect("first joined").expect("first batch completed");
    let second = second_batch.await.expect("second joined").expect("second batch completed");
    let interactive = interactive.await.expect("interactive joined").expect("write completed");

    assert!(first < interactive, "interactive write ran before the first batch finished");
    assert!(interactive < second, "interactive write waited behind the second batch");
}

fn batch_repository(index: usize) -> RepositoryRecord {
    let seed = format!("{index:04x}");
    RepositoryRecord {
        id: seeded_id(&seed),
        canonical_git_dir: LocalDirectoryPath::parse(&format!("/workspace/batch/{seed}/.git"))
            .expect("canonical git dir"),
        display_name: format!("batch-{seed}"),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: None,
    }
}

fn orphan_worktree(index: usize) -> WorktreeRecord {
    let seed = format!("{index:04x}");
    WorktreeRecord {
        id: seeded_id(&seed),
        repository_id: seeded_id(ORPHAN_REPOSITORY_SEED),
        last_known_path: LocalDirectoryPath::parse(&format!("/workspace/orphan/{seed}"))
            .expect("worktree path"),
        last_seen_at: BASE_TIMESTAMP,
        presence: WorktreePresence::Present,
    }
}

async fn wait_for_dispatched(store: &SqlStore, expected: u64) {
    while store.dispatched_round_trips() < expected {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn concurrent_writers_commit_in_grouped_transactions() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let commits_before = store.writer_batches_run();
    let dispatched_before = store.dispatched_round_trips();

    let mut writes = tokio::task::JoinSet::new();
    for writer in 0..CONCURRENT_WRITERS {
        for write in 0..WRITES_PER_WRITER {
            let store = Arc::clone(&store);
            let index = BATCH_INDEX_BASE + writer * WRITES_PER_WRITER + write;
            writes.spawn(async move { store.upsert_repository(batch_repository(index)).await });
        }
    }
    let total_writes = CONCURRENT_WRITERS * WRITES_PER_WRITER;
    wait_for_dispatched(&store, dispatched_before + total_writes as u64).await;
    holder.await.expect("holder joined").expect("hold completed");
    let mut completed = 0;
    while let Some(joined) = writes.join_next().await {
        joined.expect("write joined").expect("write committed");
        completed += 1;
    }

    let held_job_commits = 1;
    let grouped_commits = store.writer_batches_run() - commits_before - held_job_commits;
    let limit = u64::try_from(SQL_WRITER_BATCH_JOB_LIMIT).expect("batch limit fits");
    assert_eq!(completed, total_writes);
    assert!(grouped_commits >= 1);
    assert!(
        grouped_commits <= (total_writes as u64).div_ceil(limit),
        "{total_writes} writes took {grouped_commits} commits with limit {limit}"
    );
    let stored = store.list_repositories().await.expect("repositories listed");
    assert_eq!(stored.len(), SEEDED_ROWS + total_writes);
}

#[tokio::test]
async fn a_failing_job_rolls_back_only_itself_within_its_batch() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let commits_before = store.writer_batches_run();
    let dispatched_before = store.dispatched_round_trips();

    let first = {
        let store = Arc::clone(&store);
        tokio::spawn(
            async move { store.upsert_repository(batch_repository(FIRST_GOOD_INDEX)).await },
        )
    };
    let rejected = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.upsert_worktree(orphan_worktree(REJECTED_INDEX)).await })
    };
    let last = {
        let store = Arc::clone(&store);
        tokio::spawn(
            async move { store.upsert_repository(batch_repository(LAST_GOOD_INDEX)).await },
        )
    };
    wait_for_dispatched(&store, dispatched_before + MIXED_BATCH_JOBS).await;
    holder.await.expect("holder joined").expect("hold completed");

    first.await.expect("first joined").expect("first committed");
    let rejection = rejected.await.expect("rejected joined").expect_err("orphan worktree rejected");
    last.await.expect("last joined").expect("last committed");

    assert!(matches!(rejection, shared_errors::Error::Store { .. }), "{rejection:?}");
    let held_job_commits = 1;
    assert_eq!(store.writer_batches_run() - commits_before - held_job_commits, 1);
    let stored = store.list_repositories().await.expect("repositories listed");
    assert_eq!(stored.len(), SEEDED_ROWS + 2);
    let worktrees =
        store.list_worktrees(seeded_id(REPOSITORY_ID_SEED)).await.expect("worktrees listed");
    assert!(worktrees.is_empty());
}

#[tokio::test]
async fn an_interactive_job_is_not_batched_behind_queued_maintenance_jobs() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_maintenance_lane(BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let dispatched_before = store.dispatched_round_trips();

    let mut maintenance = Vec::new();
    for _ in 0..QUEUED_MAINTENANCE_JOBS {
        let store = Arc::clone(&store);
        maintenance
            .push(tokio::spawn(async move { store.hold_maintenance_lane(INTERACTIVE_HOLD).await }));
    }
    wait_for_dispatched(&store, dispatched_before + QUEUED_MAINTENANCE_JOBS as u64).await;
    let interactive = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(INTERACTIVE_HOLD).await })
    };
    wait_for_dispatched(&store, dispatched_before + QUEUED_MAINTENANCE_JOBS as u64 + 1).await;

    holder.await.expect("holder joined").expect("hold completed");
    let interactive = interactive.await.expect("interactive joined").expect("write completed");
    let mut maintenance_sequences = Vec::new();
    for job in maintenance {
        maintenance_sequences.push(job.await.expect("maintenance joined").expect("job completed"));
    }

    assert_eq!(maintenance_sequences.len(), QUEUED_MAINTENANCE_JOBS);
    assert!(
        maintenance_sequences.iter().all(|sequence| interactive < *sequence),
        "interactive job {interactive} ran behind {maintenance_sequences:?}"
    );
}
