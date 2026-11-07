use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use shared_types::agent_runtime::AgentRunId;
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};
use store::{
    LocalDirectoryPath, RepositoryRecord, SQL_WRITER_BATCH_BYTE_LIMIT, SQL_WRITER_BATCH_JOB_LIMIT,
    SqlStore, WorktreePresence, WorktreeRecord, record_conflict_agent_run,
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
const PREEMPTED_GROUP_JOBS: usize = 6;
const PREEMPTED_JOB_HOLD: Duration = Duration::from_millis(120);
const GROUP_START_SETTLE: Duration = Duration::from_millis(30);
const OUTPUT_FRAMES: usize = 12;
const OUTPUT_FRAMES_PER_GROUP: usize = 4;
const OUTPUT_FRAME_FILL: u8 = 0x5a;
const LARGE_WRITES: usize = 12;
const LARGE_WRITES_PER_GROUP: usize = 4;
const LARGE_INDEX_BASE: usize = 0x300;
const CONFLICT_REPOSITORY: &str = "/fixture/conflict-repository";
const CONFLICT_OPERATION: &str = "operation-large";
const CONFLICT_BRANCH: &str = "feature/large";
const CONFLICT_PATH: &str = "src/large.rs";
const CONFLICT_STACK: &str = "stack-large";
const CONFLICT_BLOB_OID_FILL: &str = "a";
const CONFLICT_BLOB_OID_LENGTH: usize = 40;
const CONFLICT_BLOB_MODE: u32 = 0o100644;
const CONFLICT_BLOB_FILL: u8 = 0;
const JSON_BYTES_PER_FILL_BYTE: usize = 2;
const CONFLICT_RUN_SEED: u8 = 0x40;
const LATENCY_SAMPLES: usize = 64;
const LATENCY_INDEX_BASE: usize = 0x400;
const PERCENTILE_RANK: usize = 99;
const PERCENT: usize = 100;
const P99_REGRESSION_FACTOR: u32 = 4;
const P99_REGRESSION_ALLOWANCE: Duration = Duration::from_millis(250);
const STREAM_PRODUCERS: usize = 4;
const STREAM_FRAME_BYTES: usize = 64 * 1024;
const STREAM_POLL: Duration = Duration::from_millis(5);
const STREAM_WARMUP_BOUND: Duration = Duration::from_secs(30);
const DISPATCH_BOUND: Duration = Duration::from_secs(30);
const _: () = assert!(OUTPUT_FRAMES < SQL_WRITER_BATCH_JOB_LIMIT);
const _: () = assert!(GROUP_START_SETTLE.as_millis() < PREEMPTED_JOB_HOLD.as_millis());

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
    tokio::time::timeout(DISPATCH_BOUND, async {
        while store.dispatched_round_trips() < expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("writes dispatched");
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
    let transactions_before = store.writer_lock_acquisitions();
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

    let transactions = store.writer_lock_acquisitions() - transactions_before;
    let limit = u64::try_from(SQL_WRITER_BATCH_JOB_LIMIT).expect("batch limit fits");
    assert_eq!(completed, total_writes);
    let ceiling = (total_writes as u64).div_ceil(limit);
    assert!(transactions >= 1);
    assert!(
        transactions <= ceiling,
        "{total_writes} writes took {transactions} transactions, ceiling {ceiling}"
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
    let groups_before = store.grouped_writer_transactions();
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
    assert_eq!(store.grouped_writer_transactions() - groups_before, 1);
    let stored = store.list_repositories().await.expect("repositories listed");
    assert_eq!(stored.len(), SEEDED_ROWS + 2);
    let worktrees =
        store.list_worktrees(seeded_id(REPOSITORY_ID_SEED)).await.expect("worktrees listed");
    assert!(worktrees.is_empty());
}

#[tokio::test]
async fn an_interactive_job_preempts_a_running_maintenance_group() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_maintenance_lane(BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let dispatched_before = store.dispatched_round_trips();

    let mut maintenance = Vec::new();
    for _ in 0..PREEMPTED_GROUP_JOBS {
        let store = Arc::clone(&store);
        maintenance.push(tokio::spawn(async move {
            store.hold_maintenance_lane(PREEMPTED_JOB_HOLD).await
        }));
    }
    wait_for_dispatched(&store, dispatched_before + PREEMPTED_GROUP_JOBS as u64).await;
    let groups_before = store.grouped_writer_transactions();
    holder.await.expect("holder joined").expect("hold completed");
    tokio::time::sleep(GROUP_START_SETTLE).await;
    let interactive =
        store.hold_interactive_lane(INTERACTIVE_HOLD).await.expect("interactive completed");
    let mut maintenance_sequences = Vec::new();
    for job in maintenance {
        maintenance_sequences.push(job.await.expect("maintenance joined").expect("job completed"));
    }

    assert_eq!(maintenance_sequences.len(), PREEMPTED_GROUP_JOBS);
    let first = maintenance_sequences.iter().min().copied().expect("first maintenance job");
    let last = maintenance_sequences.iter().max().copied().expect("last maintenance job");
    assert!(first < interactive, "interactive {interactive} ran before the group started");
    assert!(
        interactive < last,
        "interactive {interactive} waited behind the whole group {maintenance_sequences:?}"
    );
    assert!(store.grouped_writer_transactions() > groups_before);
}

#[tokio::test]
async fn a_group_closes_when_its_payload_byte_budget_is_reached() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let groups_before = store.grouped_writer_transactions();
    let dispatched_before = store.dispatched_round_trips();

    let frame_bytes = SQL_WRITER_BATCH_BYTE_LIMIT / OUTPUT_FRAMES_PER_GROUP;
    let mut frames = tokio::task::JoinSet::new();
    for _ in 0..OUTPUT_FRAMES {
        let store = Arc::clone(&store);
        frames.spawn(async move {
            store.write_output_frame_probe(vec![OUTPUT_FRAME_FILL; frame_bytes]).await
        });
    }
    wait_for_dispatched(&store, dispatched_before + OUTPUT_FRAMES as u64).await;
    holder.await.expect("holder joined").expect("hold completed");
    let mut completed = 0;
    while let Some(joined) = frames.join_next().await {
        joined.expect("frame joined").expect("frame committed");
        completed += 1;
    }

    let total_bytes = frame_bytes * OUTPUT_FRAMES;
    let expected_groups =
        u64::try_from(total_bytes.div_ceil(SQL_WRITER_BATCH_BYTE_LIMIT)).expect("groups fit");
    assert_eq!(completed, OUTPUT_FRAMES);
    assert!(expected_groups > 1, "{total_bytes} bytes fit one group");
    assert_eq!(store.grouped_writer_transactions() - groups_before, expected_groups);
}

#[tokio::test]
async fn a_group_of_large_non_durable_writes_closes_on_the_byte_budget() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let transactions_before = store.writer_lock_acquisitions();
    let dispatched_before = store.dispatched_round_trips();

    let display_name_bytes = SQL_WRITER_BATCH_BYTE_LIMIT / LARGE_WRITES_PER_GROUP;
    let mut writes = tokio::task::JoinSet::new();
    for index in 0..LARGE_WRITES {
        let store = Arc::clone(&store);
        let mut record = batch_repository(LARGE_INDEX_BASE + index);
        record.display_name = "x".repeat(display_name_bytes);
        writes.spawn(async move { store.upsert_repository(record).await });
    }
    wait_for_dispatched(&store, dispatched_before + LARGE_WRITES as u64).await;
    holder.await.expect("holder joined").expect("hold completed");
    let mut completed = 0;
    while let Some(joined) = writes.join_next().await {
        joined.expect("write joined").expect("write committed");
        completed += 1;
    }

    let transactions = store.writer_lock_acquisitions() - transactions_before;
    let transactions_if_job_count_closed = LARGE_WRITES.div_ceil(SQL_WRITER_BATCH_JOB_LIMIT) as u64;
    assert_eq!(completed, LARGE_WRITES);
    assert!(
        transactions > transactions_if_job_count_closed,
        "{LARGE_WRITES} writes of {display_name_bytes} bytes fit {transactions} transactions"
    );
    assert_eq!(transactions, LARGE_WRITES.div_ceil(LARGE_WRITES_PER_GROUP - 1) as u64);
}

fn large_conflict_bundle(content_bytes: usize) -> ConflictAgentBundle {
    ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new(CONFLICT_STACK.to_owned()),
            operation_id: StackOperationId::new(CONFLICT_OPERATION.to_owned()),
            branch_name: CONFLICT_BRANCH.to_owned(),
        },
        vec![ConflictAgentPath {
            path: CONFLICT_PATH.to_owned(),
            stages: ConflictAgentStages {
                ancestor: None,
                ours: Some(ConflictBlob {
                    oid: CONFLICT_BLOB_OID_FILL.repeat(CONFLICT_BLOB_OID_LENGTH),
                    mode: CONFLICT_BLOB_MODE,
                    content: vec![CONFLICT_BLOB_FILL; content_bytes],
                }),
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle")
}

#[tokio::test]
async fn a_group_of_large_conflict_agent_drafts_closes_on_the_byte_budget() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let record_budget = SQL_WRITER_BATCH_BYTE_LIMIT / LARGE_WRITES_PER_GROUP;
    let bundle = large_conflict_bundle(record_budget / JSON_BYTES_PER_FILL_BYTE);
    let bundle_json_bytes = serde_json::to_string(&bundle).expect("bundle encoded").len();
    assert!(bundle_json_bytes >= record_budget, "{bundle_json_bytes} bytes under {record_budget}");
    assert!(bundle_json_bytes < SQL_WRITER_BATCH_BYTE_LIMIT, "{bundle_json_bytes} bytes");
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let transactions_before = store.writer_lock_acquisitions();
    let dispatched_before = store.dispatched_round_trips();

    let mut writes = tokio::task::JoinSet::new();
    for index in 0..LARGE_WRITES {
        let store = Arc::clone(&store);
        let bundle = bundle.clone();
        let run_id = AgentRunId::from_bytes([CONFLICT_RUN_SEED + index as u8; 16]);
        writes.spawn(async move {
            record_conflict_agent_run(&store, CONFLICT_REPOSITORY.to_owned(), run_id, bundle).await
        });
    }
    wait_for_dispatched(&store, dispatched_before + LARGE_WRITES as u64).await;
    holder.await.expect("holder joined").expect("hold completed");
    let mut completed = 0;
    while let Some(joined) = writes.join_next().await {
        joined.expect("draft joined").expect("draft committed");
        completed += 1;
    }

    let transactions = store.writer_lock_acquisitions() - transactions_before;
    let transactions_if_job_count_closed = LARGE_WRITES.div_ceil(SQL_WRITER_BATCH_JOB_LIMIT) as u64;
    assert_eq!(completed, LARGE_WRITES);
    assert!(
        transactions > transactions_if_job_count_closed,
        "{LARGE_WRITES} drafts of {bundle_json_bytes} bytes fit {transactions} transactions"
    );
    assert!(transactions >= LARGE_WRITES.div_ceil(LARGE_WRITES_PER_GROUP) as u64);
}

fn p99(mut samples: Vec<Duration>) -> Duration {
    samples.sort_unstable();
    let rank = (samples.len() * PERCENTILE_RANK).div_ceil(PERCENT) - 1;
    samples[rank]
}

async fn interactive_latencies(store: &SqlStore, first_index: usize) -> Vec<Duration> {
    let mut samples = Vec::with_capacity(LATENCY_SAMPLES);
    for offset in 0..LATENCY_SAMPLES {
        let started = Instant::now();
        store
            .upsert_repository(batch_repository(first_index + offset))
            .await
            .expect("interactive write committed");
        samples.push(started.elapsed());
    }
    samples
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interactive_p99_does_not_regress_under_a_concurrent_output_frame_stream() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let baseline = interactive_latencies(&store, LATENCY_INDEX_BASE).await;

    let stop = Arc::new(AtomicBool::new(false));
    let streamed = Arc::new(AtomicUsize::new(0));
    let mut producers = tokio::task::JoinSet::new();
    for _ in 0..STREAM_PRODUCERS {
        let store = Arc::clone(&store);
        let stop = Arc::clone(&stop);
        let streamed = Arc::clone(&streamed);
        producers.spawn(async move {
            while !stop.load(Ordering::SeqCst) {
                store.write_output_frame_probe(vec![OUTPUT_FRAME_FILL; STREAM_FRAME_BYTES]).await?;
                streamed.fetch_add(1, Ordering::SeqCst);
            }
            Ok::<(), shared_errors::Error>(())
        });
    }
    tokio::time::timeout(STREAM_WARMUP_BOUND, async {
        while streamed.load(Ordering::SeqCst) < STREAM_PRODUCERS {
            tokio::time::sleep(STREAM_POLL).await;
        }
    })
    .await
    .expect("output frame stream warmed up");
    let streamed_before = streamed.load(Ordering::SeqCst);
    let loaded = interactive_latencies(&store, LATENCY_INDEX_BASE + LATENCY_SAMPLES).await;
    let streamed_during = streamed.load(Ordering::SeqCst) - streamed_before;
    stop.store(true, Ordering::SeqCst);
    let mut stopped = 0;
    while let Some(joined) = producers.join_next().await {
        joined.expect("producer joined").expect("stream committed");
        stopped += 1;
    }

    assert_eq!(baseline.len(), LATENCY_SAMPLES);
    assert_eq!(loaded.len(), LATENCY_SAMPLES);
    assert_eq!(stopped, STREAM_PRODUCERS);
    assert!(streamed_during > 0, "no output frame streamed during the loaded window");
    let baseline_p99 = p99(baseline);
    let bound = baseline_p99 * P99_REGRESSION_FACTOR + P99_REGRESSION_ALLOWANCE;
    let loaded_p99 = p99(loaded);
    assert!(
        loaded_p99 <= bound,
        "loaded p99 {loaded_p99:?} exceeds {bound:?} from baseline p99 {baseline_p99:?}"
    );
    let stored = store.list_repositories().await.expect("repositories listed");
    assert_eq!(stored.len(), SEEDED_ROWS + 2 * LATENCY_SAMPLES);
}
