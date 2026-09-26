use sha2::{Digest, Sha256};
use shared_types::NewDroppedEntityChange;

const REPOSITORY: &str = "directory:dropped-entity";
const OTHER_REPOSITORY: &str = "directory:other";
const STACK: &str = "stack-one";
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
