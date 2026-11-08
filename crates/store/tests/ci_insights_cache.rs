use redb::ReadableDatabase;
use redb::ReadableTableMetadata;
use shared_types::CiCheckAttempt;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PRE_CI_SCHEMA_VERSION: u32 = 14;
const BRANCH_CACHE_SCHEMA_VERSION: u32 = 15;
const PREVIOUS_CI_SCHEMA_VERSION: u32 = 16;
const LEGACY_CI_SCHEMA_VERSION: u32 = 17;
const LEGACY_CI_RETENTION_KIND: u8 = 2;
const LEGACY_REPOSITORY_DIGEST: [u8; 32] = [7; 32];
const LEGACY_CACHE_KEY: &[u8] = b"ci-entry";
const LEGACY_CACHE_VALUE: &[u8] = b"ci-value";
const FIRST_PR: u64 = 7;
const REUSED_BRANCH_PR: u64 = 8;

fn attempt(id: &str, conclusion: &str, completed: i64) -> CiCheckAttempt {
    CiCheckAttempt {
        id: id.to_owned(),
        name: "build".to_owned(),
        head_oid: HEAD.to_owned(),
        conclusion: Some(conclusion.to_owned()),
        started_at_seconds: Some(completed - 10),
        completed_at_seconds: Some(completed),
    }
}

#[test]
fn version_seventeen_ci_cache_migrates_without_misreading_the_shared_retention_kind() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let database = redb::Database::create(&path).expect("database");
    let write = database.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("metadata")
        .insert(store::SCHEMA_VERSION_KEY, LEGACY_CI_SCHEMA_VERSION)
        .expect("version");
    write
        .open_table(store::CI_INSIGHTS_CACHE_TABLE)
        .expect("CI cache")
        .insert(LEGACY_CACHE_KEY, LEGACY_CACHE_VALUE)
        .expect("entry");
    let mut index_key = LEGACY_REPOSITORY_DIGEST.to_vec();
    index_key.push(LEGACY_CI_RETENTION_KIND);
    index_key.extend_from_slice(LEGACY_CACHE_KEY);
    let entry_bytes =
        (LEGACY_CACHE_KEY.len() + LEGACY_CACHE_VALUE.len() + index_key.len() + size_of::<u64>())
            as u64;
    write
        .open_table(store::CACHE_ENTRY_BYTES_TABLE)
        .expect("index")
        .insert(index_key.as_slice(), entry_bytes)
        .expect("indexed entry");
    {
        let mut totals = write.open_table(store::CACHE_TOTAL_BYTES_TABLE).expect("totals");
        totals.insert(LEGACY_REPOSITORY_DIGEST.as_slice(), entry_bytes).expect("repository total");
        totals.insert(&[][..], entry_bytes).expect("global total");
    }
    write.commit().expect("commit");
    drop(database);

    let database = store::open_or_create(&path).expect("migrate");
    let read = database.begin_read().expect("read");
    assert_eq!(
        read.open_table(store::CI_INSIGHTS_CACHE_TABLE).expect("CI table").len().expect("CI rows"),
        0
    );
    assert_eq!(
        read.open_table(store::CACHE_ENTRY_BYTES_TABLE).expect("index").len().expect("index rows"),
        0
    );
    read.open_table(store::OWNERSHIP_GAPS_CACHE_TABLE).expect("ownership table");
}

#[test]
fn merges_reruns_and_keeps_repository_branches_isolated() {
    let database = store::open_in_memory().expect("cache");
    let first = vec![attempt("failed", "failure", 20)];
    let second = vec![attempt("passed", "success", 40)];
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "main",
        FIRST_PR,
        &[HEAD.to_owned()],
        &first,
    )
    .expect("first");
    store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "main",
        FIRST_PR,
        &[HEAD.to_owned()],
        &second,
    )
    .expect("second");
    let main =
        store::get_ci_check_attempts(&database, "repository-a", "main", FIRST_PR).expect("main");
    assert_eq!(main.len(), 2);
    assert_eq!(main[0].id, "failed");
    assert_eq!(main[1].id, "passed");
    let other = store::get_ci_check_attempts(&database, "repository-a", "feature", FIRST_PR)
        .expect("other");
    assert_eq!(other.len(), 0);
    let other =
        store::get_ci_check_attempts(&database, "repository-b", "main", FIRST_PR).expect("other");
    assert_eq!(other.len(), 0);
}

#[test]
fn reused_branch_does_not_merge_prior_pull_request_checks() {
    let database = store::open_in_memory().expect("cache");
    let previous = vec![attempt("old-failure", "failure", 20)];
    let current = vec![attempt("new-success", "success", 40)];
    assert_eq!(previous.len(), 1);
    assert_eq!(current.len(), 1);
    store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "feature",
        FIRST_PR,
        &[HEAD.to_owned()],
        &previous,
    )
    .expect("previous PR");
    let current_history = store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "feature",
        REUSED_BRANCH_PR,
        &[HEAD.to_owned()],
        &current,
    )
    .expect("current PR");
    assert_eq!(current_history, current);
    let previous_history =
        store::get_ci_check_attempts(&database, "repository-a", "feature", FIRST_PR)
            .expect("previous history");
    assert_eq!(previous_history, previous);
}

#[test]
fn version_fifteen_cache_migration_discards_old_ci_scope_and_preserves_graph_cache() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let database = store::open_or_create(&path).expect("cache");
    let graph_key = store::commit_graph_cache_key("repository-a", &[]);
    store::put_commit_graph(&database, &graph_key, &[]).expect("graph cache");
    let previous = vec![attempt("old-failure", "failure", 20)];
    assert_eq!(previous.len(), 1);
    store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "feature",
        FIRST_PR,
        &[HEAD.to_owned()],
        &previous,
    )
    .expect("old CI cache");
    let write = database.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, BRANCH_CACHE_SCHEMA_VERSION)
        .expect("version");
    write.commit().expect("commit");
    drop(database);

    let database = store::open_or_create(&path).expect("migrate");
    let read = database.begin_read().expect("read");
    let ci = read.open_table(store::CI_INSIGHTS_CACHE_TABLE).expect("CI cache");
    let graph = read.open_table(store::COMMIT_GRAPH_CACHE_TABLE).expect("graph cache");
    let index = read.open_table(store::CACHE_ENTRY_BYTES_TABLE).expect("retention index");
    assert_eq!(ci.len().expect("CI rows"), 0);
    assert_eq!(graph.len().expect("graph rows"), 1);
    assert_eq!(index.len().expect("retention rows"), 1);
    drop(index);
    drop(graph);
    drop(ci);
    drop(read);
    assert!(store::get_commit_graph(&database, &graph_key).expect("graph read").is_some());
    let rebuilt = store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "feature",
        REUSED_BRANCH_PR,
        &[HEAD.to_owned()],
        &previous,
    )
    .expect("rebuilt CI cache");
    assert_eq!(rebuilt, previous);
}

#[test]
fn version_sixteen_cache_migration_keeps_branch_health_and_rebuilds_ci() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let database = store::open_or_create(&path).expect("cache");
    store::put_branch_health_cache(&database, "/repo", "tip", &[(1, 2)]).expect("branch cache");
    let previous = vec![attempt("old-failure", "failure", 20)];
    assert_eq!(previous.len(), 1);
    store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "feature",
        FIRST_PR,
        &[HEAD.to_owned()],
        &previous,
    )
    .expect("CI cache");
    let write = database.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, PREVIOUS_CI_SCHEMA_VERSION)
        .expect("version");
    write.commit().expect("commit");
    drop(database);

    let database = store::open_or_create(&path).expect("migrate");
    let read = database.begin_read().expect("read");
    let version = read
        .open_table(store::META_TABLE)
        .expect("meta")
        .get(store::SCHEMA_VERSION_KEY)
        .expect("get version")
        .expect("version row")
        .value();
    assert_eq!(version, store::SCHEMA_VERSION);
    drop(read);
    assert_eq!(
        store::get_branch_health_cache(&database, "/repo", "tip").expect("branch cache"),
        Some(vec![(1, 2)])
    );
    assert!(
        store::get_ci_check_attempts(&database, "repository-a", "feature", FIRST_PR)
            .expect("CI cache")
            .is_empty()
    );
}

#[test]
fn version_fourteen_cache_migrates_without_losing_other_tables() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let database = redb::Database::create(&path).expect("database");
    let write = database.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, PRE_CI_SCHEMA_VERSION)
        .expect("version");
    write
        .open_table(store::APP_SETTINGS_TABLE)
        .expect("settings")
        .insert("sentinel", b"kept".as_slice())
        .expect("sentinel");
    write.commit().expect("commit");
    drop(database);
    let database = store::open_or_create(&path).expect("migrate");
    let read = database.begin_read().expect("read");
    let settings = read.open_table(store::APP_SETTINGS_TABLE).expect("settings");
    assert_eq!(settings.get("sentinel").expect("get").expect("row").value(), b"kept");
    let table = read.open_table(store::CI_INSIGHTS_CACHE_TABLE).expect("CI table");
    assert_eq!(table.len().expect("table size"), 0);
}
