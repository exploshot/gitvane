use sha2::{Digest, Sha256};
use shared_types::NewDroppedEntityChange;

const REPOSITORY: &str = "directory:dropped-entity";
const OTHER_REPOSITORY: &str = "directory:other";
const STACK: &str = "stack-one";
const OPERATION: &str = "restack-one";
const OTHER_STACK: &str = "stack-two";
const TRUNK: &str = "1111111111111111111111111111111111111111";
const RESOLVED: &str = "2222222222222222222222222222222222222222";
const TEXT: &str = "fn example() { upstream(); }";
const RECORDED_AT: i64 = 1_700_000_000_000;
const REVIEWED_AT: i64 = RECORDED_AT + 1;

fn record() -> NewDroppedEntityChange {
    NewDroppedEntityChange {
        repository_identity: REPOSITORY.to_string(),
        stack_id: STACK.to_string(),
        operation_id: OPERATION.to_string(),
        branch_name: "feature".to_string(),
        entity_kind: "function_item".to_string(),
        qualified_name: "module::example".to_string(),
        file_path: "src/lib.rs".to_string(),
        trunk_commit_oid: TRUNK.to_string(),
        resolved_commit_oid: RESOLVED.to_string(),
        content_sha256: format!("{:x}", Sha256::digest(TEXT.as_bytes())),
        dropped_text: TEXT.to_string(),
        recorded_at_unix_ms: RECORDED_AT,
    }
}

#[tokio::test]
async fn committing_dropped_entity_rows_twice_preserves_one_row() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    store.insert_dropped_entity_changes(vec![record()]).await.unwrap();
    let pending =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert!(pending.is_empty());

    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    let first =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(first.len(), 1);
    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    let second =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].id, first[0].id);
}

#[tokio::test]
async fn dropped_entity_change_survives_reopen_and_review_is_scoped() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    store.insert_dropped_entity_changes(vec![record()]).await.unwrap();
    store.insert_dropped_entity_changes(vec![record()]).await.unwrap();
    let pending =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(pending.len(), 0);
    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    assert!(store
        .list_dropped_entity_changes(OTHER_REPOSITORY.to_string(), STACK.to_string())
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .list_dropped_entity_changes(REPOSITORY.to_string(), OTHER_STACK.to_string())
        .await
        .unwrap()
        .is_empty());
    let rows =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].dropped_text, TEXT);
    assert_eq!(rows[0].operation_id, OPERATION);
    assert_eq!(rows[0].content_sha256, format!("{:x}", Sha256::digest(TEXT.as_bytes())));
    assert_eq!(rows[0].reviewed_at_unix_ms, None);
    let id = rows[0].id;
    assert!(!store
        .mark_dropped_entity_change_reviewed(
            OTHER_REPOSITORY.to_string(),
            STACK.to_string(),
            id,
            REVIEWED_AT
        )
        .await
        .unwrap());
    assert!(!store
        .mark_dropped_entity_change_reviewed(
            REPOSITORY.to_string(),
            OTHER_STACK.to_string(),
            id,
            REVIEWED_AT
        )
        .await
        .unwrap());
    assert!(store
        .mark_dropped_entity_change_reviewed(
            REPOSITORY.to_string(),
            STACK.to_string(),
            id,
            REVIEWED_AT
        )
        .await
        .unwrap());
    drop(store);
    let reopened = store::open_app_sql_store(directory.path()).unwrap();
    let rows = reopened
        .list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reviewed_at_unix_ms, Some(REVIEWED_AT));
}

#[tokio::test]
async fn dropped_entity_cleanup_is_scoped_to_operation_and_branch() {
    const SECOND_OPERATION: &str = "restack-two";
    const SECOND_BRANCH: &str = "second-feature";
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let first = record();
    let mut second_branch = record();
    second_branch.branch_name = SECOND_BRANCH.to_string();
    let mut second_operation = record();
    second_operation.operation_id = SECOND_OPERATION.to_string();
    store
        .insert_dropped_entity_changes(vec![first, second_branch, second_operation])
        .await
        .unwrap();
    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    store
        .commit_dropped_entity_changes_for_operation(
            REPOSITORY.to_string(),
            SECOND_OPERATION.to_string(),
        )
        .await
        .unwrap();
    let rows =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(rows.len(), 3);
    store
        .delete_dropped_entity_changes_for_branch(
            REPOSITORY.to_string(),
            OPERATION.to_string(),
            SECOND_BRANCH.to_string(),
        )
        .await
        .unwrap();
    let rows =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.branch_name != SECOND_BRANCH));
    store
        .delete_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    let rows =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].operation_id, SECOND_OPERATION);
}

#[tokio::test]
async fn paused_restack_hides_pending_rows_until_completion_and_abort_removes_them() {
    const ABORTED_OPERATION: &str = "restack-aborted";
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let mut aborted = record();
    aborted.operation_id = ABORTED_OPERATION.to_string();
    store.insert_dropped_entity_changes(vec![record(), aborted]).await.unwrap();
    let paused =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(paused.len(), 0);
    store
        .delete_dropped_entity_changes_for_operation(
            REPOSITORY.to_string(),
            ABORTED_OPERATION.to_string(),
        )
        .await
        .unwrap();
    let after_abort =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(after_abort.len(), 0);
    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    let completed =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].operation_id, OPERATION);
}

#[tokio::test]
async fn dropped_entity_change_rejects_a_mismatched_content_hash() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let mut invalid = record();
    invalid.dropped_text.push('!');
    assert!(store.insert_dropped_entity_changes(vec![invalid]).await.is_err());
    let rows =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert!(rows.is_empty());
}
