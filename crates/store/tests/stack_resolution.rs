use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, RecordKey, STACK_RECORDED_RESOLUTIONS, WriteSet,
};
use store::{
    durable_engine_path, load_stack_resolution, open_app_sql_store, record_stack_resolution,
    sql_database_path,
};

const REPOSITORY_A: &str = "directory:resolution-a";
const REPOSITORY_B: &str = "directory:resolution-b";
const ANCESTOR: &str = "1111111111111111111111111111111111111111";
const OURS: &str = "2222222222222222222222222222222222222222";
const THEIRS: &str = "3333333333333333333333333333333333333333";
const DIFFERENT_OURS: &str = "4444444444444444444444444444444444444444";
const RESOLVED: &str = "5555555555555555555555555555555555555555";
const REVISED: &str = "6666666666666666666666666666666666666666";
const DIFFERENT_ANCESTOR: &str = "7777777777777777777777777777777777777777";
const DIFFERENT_THEIRS: &str = "8888888888888888888888888888888888888888";
const SHORT_OID: &str = "abcd";
const NON_HEX_OID: &str = "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz";

fn load(
    store: &store::SqlStore,
    repository: &str,
    ancestor: &str,
    ours: &str,
    theirs: &str,
) -> Option<String> {
    load_stack_resolution(store, repository, ancestor, ours, theirs).unwrap()
}

#[test]
fn recorded_resolution_survives_reopen_and_is_scoped_by_all_merge_inputs() {
    let directory = tempfile::TempDir::new().unwrap();
    let sql = open_app_sql_store(directory.path()).unwrap();
    assert_eq!(load(&sql, REPOSITORY_A, ANCESTOR, OURS, THEIRS), None);
    record_stack_resolution(&sql, REPOSITORY_A, ANCESTOR, OURS, THEIRS, RESOLVED).unwrap();
    drop(sql);

    let reopened = open_app_sql_store(directory.path()).unwrap();
    assert_eq!(load(&reopened, REPOSITORY_A, ANCESTOR, OURS, THEIRS), Some(RESOLVED.to_owned()));
    let misses = [
        (REPOSITORY_B, ANCESTOR, OURS, THEIRS),
        (REPOSITORY_A, DIFFERENT_ANCESTOR, OURS, THEIRS),
        (REPOSITORY_A, ANCESTOR, DIFFERENT_OURS, THEIRS),
        (REPOSITORY_A, ANCESTOR, OURS, DIFFERENT_THEIRS),
    ];
    for (repository, ancestor, ours, theirs) in misses {
        assert_eq!(load(&reopened, repository, ancestor, ours, theirs), None);
    }
    record_stack_resolution(&reopened, REPOSITORY_A, ANCESTOR, OURS, THEIRS, REVISED).unwrap();
    assert_eq!(load(&reopened, REPOSITORY_A, ANCESTOR, OURS, THEIRS), Some(REVISED.to_owned()));
}

#[test]
fn recorded_resolution_rejects_malformed_tree_ids_on_write() {
    let directory = tempfile::TempDir::new().unwrap();
    let sql = open_app_sql_store(directory.path()).unwrap();
    for invalid in [SHORT_OID, NON_HEX_OID] {
        assert!(
            record_stack_resolution(&sql, REPOSITORY_A, ANCESTOR, OURS, THEIRS, invalid).is_err()
        );
    }
    assert_eq!(load(&sql, REPOSITORY_A, ANCESTOR, OURS, THEIRS), None);
}

#[test]
fn recorded_resolution_rejects_a_malformed_persisted_tree_id_on_read() {
    let directory = tempfile::TempDir::new().unwrap();
    drop(open_app_sql_store(directory.path()).unwrap());
    let engine = Engine::open(
        &durable_engine_path(&sql_database_path(directory.path())),
        DEFAULT_COMMIT_LIMITS,
    )
    .unwrap();
    let key = RecordKey::new().text(REPOSITORY_A).text(ANCESTOR).text(OURS).text(THEIRS);
    let mut writes = WriteSet::new();
    writes.put(&STACK_RECORDED_RESOLUTIONS, &key, &SHORT_OID.to_owned()).unwrap();
    engine.submit(writes).unwrap().wait().unwrap();
    engine.close().unwrap();

    let sql = open_app_sql_store(directory.path()).unwrap();
    assert!(matches!(
        load_stack_resolution(&sql, REPOSITORY_A, ANCESTOR, OURS, THEIRS),
        Err(shared_errors::Error::Validation { .. })
    ));
}
