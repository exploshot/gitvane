use redb::ReadableDatabase;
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
const NEIGHBOUR_NAMESPACE_COUNT: u64 = store::COMMIT_INDEX_MAX_NAMESPACES - 1;
const NEIGHBOUR_NAMESPACE_BYTES: u64 = store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES;
const GROWING_NAMESPACE_BYTES: u64 = store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES
    + (store::COMMIT_INDEX_MAX_BYTES - store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES) / 2;
const OVER_CAP_NAMESPACE_BYTES: u64 =
    store::COMMIT_INDEX_MAX_BYTES + store::COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES;
const OVER_CAP_SEED_NODES: usize = 4;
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
const BULK_REPOSITORY: &str = "bulk";
const BULK_CHUNKS: usize = 5;
const BULK_CHUNK_NODES: usize = 10_000;
const REPLACEMENT_SNAPSHOT: &str = "replacement";
const SNAPSHOT: &str = "snapshot";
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
    let database = store::StoreHandle::from(
        redb::Database::create(directory.path().join("cache.redb")).expect("database"),
    );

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
}

#[test]
fn compacting_a_drained_cache_shrinks_the_file_and_keeps_its_content() {
    let root = tempfile::tempdir().expect("directory");
    let instance = store::CacheInstance::daemon().expect("instance");
    let (database, _) = store::open_cache_store(root.path(), &instance).expect("open");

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

    let path = cache_file_path(root.path());
    let before = std::fs::metadata(&path).expect("metadata").len();
    assert!(
        before >= store::CACHE_COMPACTION_FLOOR_BYTES,
        "the fixture must exceed the compaction floor"
    );

    let outcome = store::compact_cache_store(root.path(), &instance, &database);
    assert_eq!(outcome.expect("compact"), store::CacheCompaction::Compacted);
    begin_commit_index(&database, FINISHED_REPOSITORIES[0], SNAPSHOT).expect("write afterwards");
    store::seal_cache_store(&database).expect("seal");
    assert!(!root.path().join("compacted-cache.redb").exists());
    drop(database);

    let (database, _) = store::open_cache_store(root.path(), &instance).expect("reopen");
    let kept = store::get_commit_index_status(&database, FINISHED_REPOSITORIES[0]);
    assert!(kept.expect("status").is_some(), "a write after the compaction must reach the file");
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
