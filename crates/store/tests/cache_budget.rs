use redb::{ReadableTable, ReadableTableMetadata, TableDefinition};
use sha2::{Digest, Sha256};
use shared_types::{CommitNode, Signature};
use store::{
    begin_commit_index, cleanup_commit_index_batch, finish_commit_index, get_commit_index_status,
};

fn append_indexed_commits(
    db: &store::StoreHandle,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    nodes: &[CommitNode],
) -> shared_errors::Result<shared_types::CommitIndexStatus> {
    let layouts = nodes
        .iter()
        .enumerate()
        .map(|(offset, node)| shared_types::GraphLayoutRow {
            sha: node.sha.clone(),
            row: start as usize + offset,
            lane: 0,
            edges: Vec::new(),
        })
        .collect::<Vec<_>>();
    store::append_indexed_commits(db, repo_id, snapshot, start, nodes, &layouts, &[])
}

const INDEX_BYTES_TABLE: TableDefinition<&[u8], u64> =
    TableDefinition::new("commit_index_bytes_v3");
const INDEX_META_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_repo_index_meta_v3");

const NEAR_BUDGET_BYTES: u64 = store::COMMIT_INDEX_MAX_BYTES;
const FINISHED_REPOSITORIES: [&str; 3] = ["alpha", "gamma", "epsilon"];
const IN_FLIGHT_REPOSITORY: &str = "beta";
const INCOMING_REPOSITORY: &str = "delta";
const SMALL_NAMESPACE_BYTES: u64 = 80 * 1024 * 1024;
const SMALL_NAMESPACE_COUNT: u64 = store::COMMIT_INDEX_MAX_NAMESPACES;
const ROTATION_PASSES: u64 = 2;
const PESSIMISTIC_INDEX_COMMITS: u64 = 200_000;
const PESSIMISTIC_INDEX_BYTES_PER_COMMIT: u64 = 1_000;

const _: () = assert!(
    store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
        == store::COMMIT_INDEX_MAX_NAMESPACES * store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES
);
const _: () =
    assert!(store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES <= store::COMMIT_INDEX_MAX_BYTES);
const _: () = assert!(
    store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES
        >= PESSIMISTIC_INDEX_COMMITS * PESSIMISTIC_INDEX_BYTES_PER_COMMIT
);
const _: () = assert!(
    SMALL_NAMESPACE_COUNT * SMALL_NAMESPACE_BYTES < store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
);
const _: () = assert!(
    (FINISHED_REPOSITORIES.len() as u64 + 1) * NEAR_BUDGET_BYTES
        > store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
);
const GROWING_REPOSITORY: &str = "growing";
const NEIGHBOUR_NAMESPACE_COUNT: u64 = store::COMMIT_INDEX_MAX_NAMESPACES - 1;
const NEIGHBOUR_NAMESPACE_BYTES: u64 = store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES;
const GROWING_NAMESPACE_BYTES: u64 = store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES
    + (store::COMMIT_INDEX_MAX_BYTES - store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES) / 2;
const OVER_CAP_REPOSITORY: &str = "over-cap";
const OVER_CAP_NAMESPACE_BYTES: u64 =
    store::COMMIT_INDEX_MAX_BYTES + store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES;
const OVER_CAP_SEED_NODES: usize = 4;
const RECOVERY_SNAPSHOT: &str = "recovery";

const _: () = assert!(NEIGHBOUR_NAMESPACE_COUNT > 1);
const _: () = assert!(GROWING_NAMESPACE_BYTES > store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES);
const _: () = assert!(GROWING_NAMESPACE_BYTES < store::COMMIT_INDEX_MAX_BYTES);
const _: () = assert!(
    NEIGHBOUR_NAMESPACE_COUNT * NEIGHBOUR_NAMESPACE_BYTES + GROWING_NAMESPACE_BYTES
        > store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
);
const _: () = assert!(
    (NEIGHBOUR_NAMESPACE_COUNT - 1) * NEIGHBOUR_NAMESPACE_BYTES + GROWING_NAMESPACE_BYTES
        <= store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
);
const _: () = assert!(OVER_CAP_NAMESPACE_BYTES > store::COMMIT_INDEX_MAX_BYTES);
const _: () = assert!(OVER_CAP_SEED_NODES > 1);
const CYCLE_COUNT: usize = 24;
const CYCLE_NODES: usize = 16;
const BULK_REPOSITORY: &str = "bulk";
const BULK_CHUNKS: usize = 5;
const BULK_CHUNK_NODES: usize = 10_000;
const REPLACEMENT_SNAPSHOT: &str = "replacement";
const SNAPSHOT: &str = "snapshot";
const DURABLE_VIEW_KEY: &str = "durable-worktree";
const DURABLE_VIEW_PAYLOAD: &[u8] = b"worktree view state must outlive cache eviction";
const DURABLE_SETTINGS_PAYLOAD: &[u8] = b"app settings must outlive cache eviction";
const CACHE_FILE_PREFIX: &str = "cache-";
const CACHE_FILE_SUFFIX: &str = ".redb";

fn node(index: usize) -> CommitNode {
    let author = Signature {
        name: "Author".into(),
        email: "author@example.test".into(),
        timestamp: index as i64,
        offset_minutes: 0,
    };
    CommitNode {
        sha: format!("{index:040x}"),
        parents: Vec::new(),
        author: author.clone(),
        committer: author,
        summary: format!("commit {index}"),
        body: None,
    }
}

fn seed_namespace_bytes(database: &redb::Database, repo_id: &str, used: u64) {
    let digest = Sha256::digest(repo_id.as_bytes());
    let write = database.begin_write().expect("write");
    {
        let mut budgets = write.open_table(INDEX_BYTES_TABLE).expect("byte budget table");
        budgets.insert(&digest[..], used).expect("seed byte budget");
    }
    write.commit().expect("commit byte budget fixture");
}

fn total_index_bytes(database: &redb::Database) -> u64 {
    let read = database.begin_read().expect("read");
    let budgets = read.open_table(INDEX_BYTES_TABLE).expect("byte budget table");
    let mut total = 0;
    for record in budgets.iter().expect("iterate byte budgets") {
        let (_, used) = record.expect("byte budget record");
        total += used.value();
    }
    total
}

fn namespace_count(database: &redb::Database) -> u64 {
    let read = database.begin_read().expect("read");
    read.open_table(INDEX_META_TABLE).expect("namespace table").len().expect("namespace count")
}

fn write_durable_rows(database: &redb::Database) {
    let write = database.begin_write().expect("write");
    {
        write
            .open_table(store::APP_SETTINGS_TABLE)
            .expect("app settings table")
            .insert(store::APP_SETTINGS_CURRENT_KEY, DURABLE_SETTINGS_PAYLOAD)
            .expect("insert app settings");
        write
            .open_table(store::WORKTREE_VIEW_STATE_TABLE)
            .expect("view state table")
            .insert(DURABLE_VIEW_KEY, DURABLE_VIEW_PAYLOAD)
            .expect("insert view state");
    }
    write.commit().expect("commit durable fixture");
}

fn assert_durable_rows_intact(database: &redb::Database) {
    let read = database.begin_read().expect("read");
    assert_eq!(
        read.open_table(store::APP_SETTINGS_TABLE)
            .expect("app settings table")
            .get(store::APP_SETTINGS_CURRENT_KEY)
            .expect("read app settings")
            .expect("durable app settings survive cache eviction")
            .value(),
        DURABLE_SETTINGS_PAYLOAD
    );
    assert_eq!(
        read.open_table(store::WORKTREE_VIEW_STATE_TABLE)
            .expect("view state table")
            .get(DURABLE_VIEW_KEY)
            .expect("read view state")
            .expect("durable view state survives cache eviction")
            .value(),
        DURABLE_VIEW_PAYLOAD
    );
}

fn measured_file_bytes(outcome: &store::CacheCompaction) -> u64 {
    match outcome {
        store::CacheCompaction::NotAttempted => {
            panic!("the gui opener must measure an existing cache file")
        }
        store::CacheCompaction::BelowFloor { file_bytes }
        | store::CacheCompaction::WithinRatio { file_bytes, .. }
        | store::CacheCompaction::Reclaimed { file_bytes, .. }
        | store::CacheCompaction::Exhausted { file_bytes, .. } => *file_bytes,
        store::CacheCompaction::Failed { detail, .. } => {
            panic!("compaction must not fail on a fresh cache: {detail}")
        }
    }
}

fn cache_file_path(directory: &std::path::Path) -> std::path::PathBuf {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(directory).expect("read cache directory") {
        let entry = entry.expect("cache directory entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(CACHE_FILE_PREFIX) && name.ends_with(CACHE_FILE_SUFFIX) {
            found.push(entry.path());
        }
    }
    let [path] = found.as_slice() else {
        panic!("expected exactly one cache file, found {}", found.len());
    };
    path.clone()
}

#[test]
fn aggregate_pressure_evicts_finished_indexes_first_and_holds_the_byte_budget() {
    let directory = tempfile::tempdir().expect("directory");
    let database = redb::Database::create(directory.path().join("cache.redb")).expect("database");
    write_durable_rows(&database);

    for repo in FINISHED_REPOSITORIES {
        begin_commit_index(&database, repo, SNAPSHOT).expect("begin finished namespace");
        append_indexed_commits(&database, repo, SNAPSHOT, 0, &[node(1)]).expect("append");
        finish_commit_index(&database, repo, SNAPSHOT).expect("finish");
    }
    begin_commit_index(&database, IN_FLIGHT_REPOSITORY, SNAPSHOT).expect("begin in-flight");
    append_indexed_commits(&database, IN_FLIGHT_REPOSITORY, SNAPSHOT, 0, &[node(2)])
        .expect("append in-flight");

    let mut seeded = 0_u64;
    for repo in FINISHED_REPOSITORIES.iter().chain(std::iter::once(&IN_FLIGHT_REPOSITORY)) {
        seed_namespace_bytes(&database, repo, NEAR_BUDGET_BYTES);
        seeded += 1;
    }
    assert!(seeded > 1, "the fixture must hold more than one reclaimable namespace");
    assert_eq!(namespace_count(&database), seeded);
    assert!(
        total_index_bytes(&database) > store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES,
        "the fixture must start over the aggregate byte budget"
    );

    begin_commit_index(&database, INCOMING_REPOSITORY, SNAPSHOT).expect("begin under pressure");

    let reclaimed_finished = FINISHED_REPOSITORIES
        .iter()
        .filter(|repo| get_commit_index_status(&database, repo).expect("status").is_none())
        .count() as u64;
    assert!(reclaimed_finished > 0, "aggregate pressure must reclaim at least one finished index");
    assert!(
        reclaimed_finished < FINISHED_REPOSITORIES.len() as u64,
        "eviction must stop once the projection fits the aggregate budget"
    );
    assert!(
        get_commit_index_status(&database, IN_FLIGHT_REPOSITORY).expect("status").is_some(),
        "a finished index must be reclaimed before an in-flight one"
    );
    let reserved = total_index_bytes(&database);
    assert!(reserved <= store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES);
    assert!(
        reserved + store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES
            <= store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES,
        "eviction must leave room for the incoming namespace to reach its working size"
    );
    assert_durable_rows_intact(&database);
}

#[test]
fn eight_small_namespaces_rotate_without_eviction_while_under_the_aggregate_budget() {
    let directory = tempfile::tempdir().expect("directory");
    let database = redb::Database::create(directory.path().join("cache.redb")).expect("database");
    write_durable_rows(&database);

    let repositories: Vec<String> =
        (0..SMALL_NAMESPACE_COUNT).map(|index| format!("small-{index}")).collect();
    let mut opened = 0_u64;
    for repo in &repositories {
        begin_commit_index(&database, repo, SNAPSHOT).expect("begin small namespace");
        append_indexed_commits(&database, repo, SNAPSHOT, 0, &[node(0)]).expect("append small");
        finish_commit_index(&database, repo, SNAPSHOT).expect("finish small");
        seed_namespace_bytes(&database, repo, SMALL_NAMESPACE_BYTES);
        opened += 1;
        assert_eq!(
            namespace_count(&database),
            opened,
            "opening a small namespace under budget must not evict a neighbour"
        );
    }
    assert_eq!(opened, store::COMMIT_INDEX_MAX_NAMESPACES);
    let seeded_total = total_index_bytes(&database);
    assert_eq!(seeded_total, opened * SMALL_NAMESPACE_BYTES);
    assert!(
        seeded_total < store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES,
        "the fixture must stay under the aggregate budget for the rotation to prove anything"
    );

    let mut rotations = 0_u64;
    for _ in 0..ROTATION_PASSES {
        for repo in &repositories {
            begin_commit_index(&database, repo, SNAPSHOT).expect("reopen small namespace");
            rotations += 1;
            assert_eq!(
                namespace_count(&database),
                opened,
                "reopening a namespace under budget must not evict a neighbour"
            );
        }
    }
    assert!(rotations > opened, "the rotation must revisit every namespace at least twice");
    let mut retained = 0_u64;
    for repo in &repositories {
        assert!(
            get_commit_index_status(&database, repo).expect("status").is_some(),
            "no namespace may be evicted while the aggregate stays under budget"
        );
        retained += 1;
    }
    assert_eq!(retained, opened);
    assert_eq!(total_index_bytes(&database), seeded_total);
    assert_durable_rows_intact(&database);
}

#[test]
fn an_append_past_the_working_set_evicts_neighbours_instead_of_refusing() {
    let directory = tempfile::tempdir().expect("directory");
    let database = redb::Database::create(directory.path().join("cache.redb")).expect("database");
    write_durable_rows(&database);

    let neighbours: Vec<String> =
        (0..NEIGHBOUR_NAMESPACE_COUNT).map(|index| format!("neighbour-{index}")).collect();
    let mut seeded_neighbours = 0_u64;
    for repo in &neighbours {
        begin_commit_index(&database, repo, SNAPSHOT).expect("begin neighbour");
        append_indexed_commits(&database, repo, SNAPSHOT, 0, &[node(0)]).expect("append neighbour");
        finish_commit_index(&database, repo, SNAPSHOT).expect("finish neighbour");
        seed_namespace_bytes(&database, repo, NEIGHBOUR_NAMESPACE_BYTES);
        seeded_neighbours += 1;
    }
    assert_eq!(seeded_neighbours, NEIGHBOUR_NAMESPACE_COUNT);
    assert!(seeded_neighbours > 1, "the fixture must offer more than one eviction candidate");

    begin_commit_index(&database, GROWING_REPOSITORY, SNAPSHOT).expect("begin growing");
    let seeded = append_indexed_commits(&database, GROWING_REPOSITORY, SNAPSHOT, 0, &[node(1)])
        .expect("seed the growing namespace")
        .indexed_count;
    assert_eq!(seeded, 1);
    assert_eq!(namespace_count(&database), store::COMMIT_INDEX_MAX_NAMESPACES);
    seed_namespace_bytes(&database, GROWING_REPOSITORY, GROWING_NAMESPACE_BYTES);
    let pressured = total_index_bytes(&database);
    assert!(
        pressured > store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES,
        "the fixture must start over the aggregate byte budget, saw {pressured}"
    );

    let grown = append_indexed_commits(&database, GROWING_REPOSITORY, SNAPSHOT, 1, &[node(2)])
        .expect("an append over the aggregate budget must evict rather than refuse")
        .indexed_count;
    assert_eq!(grown, 2);

    let surviving_neighbours = neighbours
        .iter()
        .filter(|repo| get_commit_index_status(&database, repo.as_str()).expect("status").is_some())
        .count() as u64;
    assert!(
        surviving_neighbours < NEIGHBOUR_NAMESPACE_COUNT,
        "the append must reclaim at least one neighbour"
    );
    assert!(surviving_neighbours > 0, "eviction must stop once the append fits the budget");
    let growing = get_commit_index_status(&database, GROWING_REPOSITORY)
        .expect("status")
        .expect("the appending namespace must never be its own eviction victim");
    assert_eq!(growing.indexed_count, 2);
    let settled = total_index_bytes(&database);
    assert!(
        settled <= store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES,
        "the aggregate must hold after the append, saw {settled}"
    );
    assert_durable_rows_intact(&database);
}

#[test]
fn beginning_over_the_namespace_cap_reclaims_the_namespace_instead_of_wedging_it() {
    let directory = tempfile::tempdir().expect("directory");
    let database = redb::Database::create(directory.path().join("cache.redb")).expect("database");
    write_durable_rows(&database);

    begin_commit_index(&database, OVER_CAP_REPOSITORY, SNAPSHOT).expect("begin over-cap");
    let mut charged_rows = 0_u64;
    for index in 0..OVER_CAP_SEED_NODES {
        charged_rows = append_indexed_commits(
            &database,
            OVER_CAP_REPOSITORY,
            SNAPSHOT,
            charged_rows,
            &[node(index)],
        )
        .expect("append over-cap")
        .indexed_count;
    }
    finish_commit_index(&database, OVER_CAP_REPOSITORY, SNAPSHOT).expect("finish over-cap");
    assert_eq!(charged_rows as usize, OVER_CAP_SEED_NODES);
    assert!(charged_rows > 1, "the fixture must leave more than one row to reclaim");
    seed_namespace_bytes(&database, OVER_CAP_REPOSITORY, OVER_CAP_NAMESPACE_BYTES);
    assert_eq!(namespace_count(&database), 1);
    let charged = total_index_bytes(&database);
    assert!(
        charged > store::COMMIT_INDEX_MAX_BYTES,
        "the fixture must start over the per-namespace cap, saw {charged}"
    );

    let status = begin_commit_index(&database, OVER_CAP_REPOSITORY, RECOVERY_SNAPSHOT)
        .expect("an over-cap namespace must be reclaimable");
    assert_eq!(status.indexed_count, 0);
    let reset = total_index_bytes(&database);
    assert_eq!(reset, 0, "the reclaimed namespace must restart from an empty charge");
    let recovered =
        append_indexed_commits(&database, OVER_CAP_REPOSITORY, RECOVERY_SNAPSHOT, 0, &[node(0)])
            .expect("appending after reclamation must succeed")
            .indexed_count;
    assert_eq!(recovered, 1);
    assert!(total_index_bytes(&database) > 0, "the recovered namespace must charge its rows");
    assert_durable_rows_intact(&database);
}

#[test]
fn repeated_index_cycles_stay_bounded_in_namespaces_and_bytes() {
    let directory = tempfile::tempdir().expect("directory");
    let database = redb::Database::create(directory.path().join("cache.redb")).expect("database");
    write_durable_rows(&database);

    let mut namespaces_created = 0_u64;
    let mut nodes_indexed = 0_u64;
    for cycle in 0..CYCLE_COUNT {
        let repo = format!("repo-{cycle}");
        begin_commit_index(&database, &repo, SNAPSHOT).expect("begin cycle");
        namespaces_created += 1;
        let batch: Vec<_> =
            (0..CYCLE_NODES).map(|index| node(cycle * CYCLE_NODES + index)).collect();
        nodes_indexed += append_indexed_commits(&database, &repo, SNAPSHOT, 0, &batch)
            .expect("append cycle")
            .indexed_count;
        finish_commit_index(&database, &repo, SNAPSHOT).expect("finish cycle");
        assert!(
            namespace_count(&database) <= store::COMMIT_INDEX_MAX_NAMESPACES,
            "namespace population must never exceed the ceiling"
        );
        assert!(
            total_index_bytes(&database) <= store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES,
            "charged bytes must never exceed the aggregate budget"
        );
    }

    assert!(
        namespaces_created > store::COMMIT_INDEX_MAX_NAMESPACES,
        "the cycle count must exceed the namespace ceiling for the bound to be exercised"
    );
    assert!(nodes_indexed > namespaces_created, "each cycle must have indexed real rows");
    assert_eq!(namespace_count(&database), store::COMMIT_INDEX_MAX_NAMESPACES);
    assert_durable_rows_intact(&database);
}

#[test]
fn the_gui_opener_returns_the_compaction_outcome_measured_after_the_schema_writes() {
    let root = tempfile::tempdir().expect("directory");
    let source = root.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(root.path()).expect("sql store");
    store::initialize_fresh_durable_state(&sql, &source).expect("fresh durable state");
    drop(store::open_or_create(&source).expect("legacy cache file"));

    let (database, adopted) =
        store::open_gui_cache_store_report(root.path(), &sql).expect("adopt legacy cache");
    let adopted_bytes = measured_file_bytes(&adopted);
    assert!(adopted_bytes > 0, "the measured size must follow the schema writes");
    drop(database);

    let (database, reopened) =
        store::open_gui_cache_store_report(root.path(), &sql).expect("reopen adopted cache");
    let reopened_bytes = measured_file_bytes(&reopened);
    assert!(reopened_bytes >= adopted_bytes, "{adopted_bytes} then {reopened_bytes}");
    drop(database);
}

#[test]
fn reopening_a_drained_cache_compacts_the_file_and_leaves_durable_rows_alone() {
    let root = tempfile::tempdir().expect("directory");
    let instance = store::CacheInstance::daemon().expect("instance");
    let (database, first) = store::open_cache_store(root.path(), &instance).expect("open");
    assert_eq!(first.compaction, store::CacheCompaction::NotAttempted);
    write_durable_rows(&database);

    begin_commit_index(&database, BULK_REPOSITORY, SNAPSHOT).expect("begin bulk");
    let mut indexed = 0_u64;
    for chunk in 0..BULK_CHUNKS {
        let batch: Vec<_> =
            (0..BULK_CHUNK_NODES).map(|index| node(chunk * BULK_CHUNK_NODES + index)).collect();
        indexed = append_indexed_commits(&database, BULK_REPOSITORY, SNAPSHOT, indexed, &batch)
            .expect("append bulk")
            .indexed_count;
    }
    finish_commit_index(&database, BULK_REPOSITORY, SNAPSHOT).expect("finish bulk");
    assert_eq!(indexed as usize, BULK_CHUNKS * BULK_CHUNK_NODES);

    begin_commit_index(&database, BULK_REPOSITORY, REPLACEMENT_SNAPSHOT).expect("replace bulk");
    append_indexed_commits(&database, BULK_REPOSITORY, REPLACEMENT_SNAPSHOT, 0, &[node(0)])
        .expect("append replacement");
    finish_commit_index(&database, BULK_REPOSITORY, REPLACEMENT_SNAPSHOT)
        .expect("finish replacement");
    let mut drained_batches = 0_u64;
    while cleanup_commit_index_batch(&database, BULK_REPOSITORY, REPLACEMENT_SNAPSHOT)
        .expect("drain stale rows")
    {
        drained_batches += 1;
    }
    assert!(drained_batches > 0, "the fixture must have left stale rows to reclaim");
    drop(database);

    let path = cache_file_path(root.path());
    let before = std::fs::metadata(&path).expect("metadata").len();
    assert!(
        before >= store::CACHE_COMPACTION_FLOOR_BYTES,
        "the fixture must exceed the compaction floor"
    );

    let (database, second) = store::open_cache_store(root.path(), &instance).expect("reopen");
    assert!(
        matches!(second.compaction, store::CacheCompaction::Reclaimed { .. }),
        "a drained cache must be compacted on open, saw {:?}",
        second.compaction
    );
    assert_durable_rows_intact(&database);
    let read = database.begin_read().expect("read");
    assert_eq!(
        read.open_table(store::META_TABLE)
            .expect("meta table")
            .get(store::SCHEMA_VERSION_KEY)
            .expect("read schema version")
            .expect("schema version survives compaction")
            .value(),
        store::SCHEMA_VERSION
    );
    drop(read);
    drop(database);

    let after = std::fs::metadata(&path).expect("metadata").len();
    assert!(
        after < before,
        "compaction must return free pages to the filesystem, {before} to {after}"
    );
}
