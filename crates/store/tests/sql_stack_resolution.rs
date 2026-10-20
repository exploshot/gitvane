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

#[tokio::test]
async fn recorded_resolution_survives_reopen_and_is_scoped_by_all_merge_inputs() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    assert_eq!(
        store
            .load_stack_resolution(
                REPOSITORY_A.to_string(),
                ANCESTOR.to_string(),
                OURS.to_string(),
                THEIRS.to_string()
            )
            .await
            .unwrap(),
        None
    );
    store
        .record_stack_resolution(
            REPOSITORY_A.to_string(),
            ANCESTOR.to_string(),
            OURS.to_string(),
            THEIRS.to_string(),
            RESOLVED.to_string(),
        )
        .await
        .unwrap();
    store.close().await.unwrap();

    let reopened = store::open_app_sql_store(directory.path()).unwrap();
    assert_eq!(
        reopened
            .load_stack_resolution(
                REPOSITORY_A.to_string(),
                ANCESTOR.to_string(),
                OURS.to_string(),
                THEIRS.to_string()
            )
            .await
            .unwrap(),
        Some(RESOLVED.to_string())
    );
    let misses = [
        (REPOSITORY_B, ANCESTOR, OURS, THEIRS),
        (REPOSITORY_A, DIFFERENT_ANCESTOR, OURS, THEIRS),
        (REPOSITORY_A, ANCESTOR, DIFFERENT_OURS, THEIRS),
        (REPOSITORY_A, ANCESTOR, OURS, DIFFERENT_THEIRS),
    ];
    for (repository, ancestor, ours, theirs) in misses {
        assert_eq!(
            reopened
                .load_stack_resolution(
                    repository.to_string(),
                    ancestor.to_string(),
                    ours.to_string(),
                    theirs.to_string()
                )
                .await
                .unwrap(),
            None
        );
    }
    reopened
        .record_stack_resolution(
            REPOSITORY_A.to_string(),
            ANCESTOR.to_string(),
            OURS.to_string(),
            THEIRS.to_string(),
            REVISED.to_string(),
        )
        .await
        .unwrap();
    assert_eq!(
        reopened
            .load_stack_resolution(
                REPOSITORY_A.to_string(),
                ANCESTOR.to_string(),
                OURS.to_string(),
                THEIRS.to_string()
            )
            .await
            .unwrap(),
        Some(REVISED.to_string())
    );
}

#[tokio::test]
async fn recorded_resolution_rejects_malformed_tree_ids_on_write() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    for invalid in [SHORT_OID, NON_HEX_OID] {
        assert!(
            store
                .record_stack_resolution(
                    REPOSITORY_A.to_string(),
                    ANCESTOR.to_string(),
                    OURS.to_string(),
                    THEIRS.to_string(),
                    invalid.to_string(),
                )
                .await
                .is_err()
        );
    }
    assert_eq!(
        store
            .load_stack_resolution(
                REPOSITORY_A.to_string(),
                ANCESTOR.to_string(),
                OURS.to_string(),
                THEIRS.to_string()
            )
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn recorded_resolution_rejects_a_malformed_persisted_tree_id_on_read() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let connection =
        rusqlite::Connection::open(store::sql_database_path(directory.path())).unwrap();
    connection
        .execute(
            "INSERT INTO stack_recorded_resolution (repository_identity, ancestor_tree_oid, ours_tree_oid, theirs_tree_oid, resolved_tree_oid) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![REPOSITORY_A, ANCESTOR, OURS, THEIRS, SHORT_OID],
        )
        .unwrap();
    drop(connection);
    assert!(matches!(
        store
            .load_stack_resolution(
                REPOSITORY_A.to_string(),
                ANCESTOR.to_string(),
                OURS.to_string(),
                THEIRS.to_string(),
            )
            .await,
        Err(shared_errors::Error::Validation { .. })
    ));
}
