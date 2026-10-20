use diesel::prelude::*;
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
const SEED_OPERATION: &str = "INSERT INTO stack_operation (id, stack_id, repository_identity, kind, state, created_at, updated_at) VALUES (?, ?, ?, 'restack', 'running', ?, ?)";
const COMPLETE_OPERATION: &str = "UPDATE stack_operation SET state = 'completed' WHERE id = ?";
const PENDING_BRANCH_NAME: &str = "module::pending_branch";
const PENDING_OPERATION_NAME: &str = "module::pending_operation";
const FIRST_ROW_ID: i64 = 1;
const RETENTION_OVERFLOW: i64 = 1;
const OVERFLOW_BRANCH: &str = "module::overflow";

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
    let mut pending_branch = record();
    pending_branch.branch_name = SECOND_BRANCH.to_string();
    pending_branch.qualified_name = PENDING_BRANCH_NAME.to_string();
    store.insert_dropped_entity_changes(vec![pending_branch]).await.unwrap();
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
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().any(|row| row.branch_name == SECOND_BRANCH));
    let mut pending_operation = record();
    pending_operation.qualified_name = PENDING_OPERATION_NAME.to_string();
    store.insert_dropped_entity_changes(vec![pending_operation]).await.unwrap();
    store
        .delete_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    let rows =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().filter(|row| row.operation_id == OPERATION).count(), 2);
}

#[tokio::test]
async fn committed_rows_wait_for_completed_journal_state() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let mut connection = store::open_migrated(&store::sql_database_path(directory.path())).unwrap();
    diesel::sql_query(SEED_OPERATION)
        .bind::<diesel::sql_types::Text, _>(OPERATION)
        .bind::<diesel::sql_types::Text, _>(STACK)
        .bind::<diesel::sql_types::Text, _>(REPOSITORY)
        .bind::<diesel::sql_types::BigInt, _>(RECORDED_AT)
        .bind::<diesel::sql_types::BigInt, _>(RECORDED_AT)
        .execute(&mut connection)
        .unwrap();
    store.insert_dropped_entity_changes(vec![record()]).await.unwrap();
    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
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
    diesel::sql_query(COMPLETE_OPERATION)
        .bind::<diesel::sql_types::Text, _>(OPERATION)
        .execute(&mut connection)
        .unwrap();
    let completed =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(completed.len(), 1);
    store
        .delete_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    let retained =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, completed[0].id);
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

#[tokio::test]
async fn committed_dropped_entity_changes_are_retained_and_listed_within_stack_bound() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let records: Vec<NewDroppedEntityChange> = (0..=store::MAX_DROPPED_ENTITY_CHANGES_PER_STACK)
        .map(|index| {
            let mut row = record();
            row.qualified_name = format!("module::item-{index:03}");
            row.recorded_at_unix_ms = RECORDED_AT + index;
            row
        })
        .collect();
    assert!(
        records.len() as i64 >= store::MAX_DROPPED_ENTITY_CHANGES_PER_STACK + RETENTION_OVERFLOW
    );
    store.insert_dropped_entity_changes(records).await.unwrap();
    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();

    let listed =
        store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await.unwrap();
    assert!(listed.len() as i64 >= store::MAX_DROPPED_ENTITY_CHANGES_PER_STACK);
    assert_eq!(listed.len() as i64, store::MAX_DROPPED_ENTITY_CHANGES_PER_STACK);
    assert_eq!(listed[0].qualified_name, "module::item-256");
    assert_eq!(listed[listed.len() - 1].qualified_name, "module::item-001");
}

#[tokio::test]
async fn committed_dropped_entity_change_listing_rejects_rows_over_the_bound() {
    let directory = tempfile::TempDir::new().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let records: Vec<NewDroppedEntityChange> = (0..store::MAX_DROPPED_ENTITY_CHANGES_PER_STACK)
        .map(|index| {
            let mut row = record();
            row.qualified_name = format!("module::existing-{index:03}");
            row.recorded_at_unix_ms = RECORDED_AT + index;
            row
        })
        .collect();
    store.insert_dropped_entity_changes(records).await.unwrap();
    store
        .commit_dropped_entity_changes_for_operation(REPOSITORY.to_string(), OPERATION.to_string())
        .await
        .unwrap();
    store.close().await.unwrap();
    drop(store);

    let database_path = directory.path().join(store::SQL_DATABASE_FILE_NAME);
    let mut connection = diesel::SqliteConnection::establish(
        database_path.to_str().expect("database path is UTF-8"),
    )
    .expect("database connection established");
    use store::sql_schema::dropped_entity_change;
    let overflow = record();
    diesel::insert_into(dropped_entity_change::table)
        .values((
            dropped_entity_change::repository_identity.eq(&overflow.repository_identity),
            dropped_entity_change::stack_id.eq(&overflow.stack_id),
            dropped_entity_change::operation_id.eq(&overflow.operation_id),
            dropped_entity_change::branch_name.eq(OVERFLOW_BRANCH),
            dropped_entity_change::entity_kind.eq(&overflow.entity_kind),
            dropped_entity_change::qualified_name.eq("module::overflow"),
            dropped_entity_change::file_path.eq(&overflow.file_path),
            dropped_entity_change::trunk_commit_oid.eq(&overflow.trunk_commit_oid),
            dropped_entity_change::resolved_commit_oid.eq(&overflow.resolved_commit_oid),
            dropped_entity_change::content_sha256.eq(&overflow.content_sha256),
            dropped_entity_change::dropped_text.eq(&overflow.dropped_text),
            dropped_entity_change::state.eq("committed"),
            dropped_entity_change::recorded_at_unix_ms
                .eq(RECORDED_AT + store::MAX_DROPPED_ENTITY_CHANGES_PER_STACK + RETENTION_OVERFLOW),
        ))
        .execute(&mut connection)
        .expect("overflow row inserted");
    let persisted_count: i64 = dropped_entity_change::table
        .filter(dropped_entity_change::repository_identity.eq(REPOSITORY))
        .filter(dropped_entity_change::stack_id.eq(STACK))
        .filter(dropped_entity_change::state.eq("committed"))
        .count()
        .get_result(&mut connection)
        .expect("persisted dropped change count");
    assert!(persisted_count > store::MAX_DROPPED_ENTITY_CHANGES_PER_STACK);
    drop(connection);
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let result = store.list_dropped_entity_changes(REPOSITORY.to_string(), STACK.to_string()).await;
    assert!(matches!(result, Err(shared_errors::Error::Store { .. })));
}
