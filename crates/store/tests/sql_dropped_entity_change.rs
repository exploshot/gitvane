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
const FIRST_ROW_ID: i64 = 1;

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
    assert!(
        store
            .list_dropped_entity_changes(OTHER_REPOSITORY.to_string(), STACK.to_string())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_dropped_entity_changes(REPOSITORY.to_string(), OTHER_STACK.to_string())
            .await
            .unwrap()
            .is_empty()
    );
    let rows =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].dropped_text, TEXT);
    assert_eq!(rows[0].operation_id, OPERATION);
    assert_eq!(rows[0].content_sha256, format!("{:x}", Sha256::digest(TEXT.as_bytes())));
    assert_eq!(rows[0].reviewed_at_unix_ms, None);
    let id = rows[0].id;
    assert!(
        !store
            .mark_dropped_entity_change_reviewed(
                OTHER_REPOSITORY.to_string(),
                STACK.to_string(),
                id,
                REVIEWED_AT
            )
            .await
            .unwrap()
    );
    assert!(
        !store
            .mark_dropped_entity_change_reviewed(
                REPOSITORY.to_string(),
                OTHER_STACK.to_string(),
                id,
                REVIEWED_AT
            )
            .await
            .unwrap()
    );
    assert!(
        store
            .mark_dropped_entity_change_reviewed(
                REPOSITORY.to_string(),
                STACK.to_string(),
                id,
                REVIEWED_AT
            )
            .await
            .unwrap()
    );
    store.close().await.unwrap();
    let reopened = store::open_app_sql_store(directory.path()).unwrap();
    let rows = reopened
        .list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reviewed_at_unix_ms, Some(REVIEWED_AT));
}

#[tokio::test]
async fn committed_rows_wait_for_completed_journal_state() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let operation = crate::sql_support::stack_operation(
        STACK,
        REPOSITORY,
        store::StackOperationStateRecord::Running,
        Vec::new(),
    );
    store
        .write_stack(crate::sql_support::stack(
            STACK,
            REPOSITORY,
            vec![crate::sql_support::stack_node("feature", "01")],
            Vec::new(),
        ))
        .await
        .unwrap();
    store.begin_stack_operation(operation.clone()).await.unwrap();
    let mut tracked = record();
    tracked.operation_id = operation.id.as_str().to_string();
    store.insert_dropped_entity_changes(vec![tracked.clone()]).await.unwrap();
    store
        .commit_dropped_entity_changes_for_operation(
            REPOSITORY.to_string(),
            tracked.operation_id.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string())
            .await
            .unwrap()
            .len(),
        0
    );
    assert!(
        !store
            .mark_dropped_entity_change_reviewed(
                REPOSITORY.to_string(),
                STACK.to_string(),
                FIRST_ROW_ID,
                REVIEWED_AT,
            )
            .await
            .unwrap()
    );
    store
        .transition_stack_operation_state(
            operation.id.clone(),
            REPOSITORY.to_string(),
            store::StackOperationStateRecord::Completed,
            RECORDED_AT + 1,
        )
        .await
        .unwrap();
    let completed =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(completed.len(), 1);
    store
        .delete_dropped_entity_changes_for_operation(
            REPOSITORY.to_string(),
            tracked.operation_id.clone(),
        )
        .await
        .unwrap();
    let retained =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, completed[0].id);
}
