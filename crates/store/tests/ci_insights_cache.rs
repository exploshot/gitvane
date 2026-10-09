use redb::{ReadableTable, ReadableTableMetadata};
use shared_types::CiCheckAttempt;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PRE_CI_SCHEMA_VERSION: u32 = 14;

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
fn merges_reruns_and_keeps_repository_branches_isolated() {
    let database = store::open_in_memory().expect("cache");
    let first = vec![attempt("failed", "failure", 20)];
    let second = vec![attempt("passed", "success", 40)];
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    store::merge_ci_check_attempts(&database, "repository-a", "main", &first).expect("first");
    store::merge_ci_check_attempts(&database, "repository-a", "main", &second).expect("second");
    let main = store::get_ci_check_attempts(&database, "repository-a", "main").expect("main");
    assert_eq!(main.len(), 2);
    assert_eq!(main[0].id, "failed");
    assert_eq!(main[1].id, "passed");
    let other = store::get_ci_check_attempts(&database, "repository-a", "feature").expect("other");
    assert_eq!(other.len(), 0);
    let other = store::get_ci_check_attempts(&database, "repository-b", "main").expect("other");
    assert_eq!(other.len(), 0);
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
