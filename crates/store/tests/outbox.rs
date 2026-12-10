use shared_errors::Error;
use shared_types::outbox::{OutboxEnqueue, OutboxOperation, OutboxState};
use shared_types::provider::{ProviderIssueCommentRequest, ProviderRepository};

use crate::sql_support::{
    BASE_TIMESTAMP, PULL_REQUEST_ID_SEED, open_store, review_draft, scratch, seed_chain, seeded_id,
    seeded_oid,
};

const HEAD_SEED: &str = "aa";
const OTHER_PULL_REQUEST_SEED: &str = "99";
const ENQUEUED_COUNT: usize = 5;

fn comment(key: &str, head: &str) -> OutboxEnqueue {
    OutboxEnqueue {
        idempotency_key: key.to_owned(),
        expected_head: head.to_owned(),
        operation: OutboxOperation::Comment(ProviderIssueCommentRequest {
            repository: ProviderRepository {
                connection_id: "connection".to_owned(),
                remote_id: "1".to_owned(),
                full_path: "exploshot/ngg".to_owned(),
                web_url: "https://example.test/exploshot/ngg".to_owned(),
                can_write: true,
            },
            number: 22,
            body: key.to_owned(),
        }),
    }
}

#[tokio::test]
async fn enqueue_order_is_preserved_per_pull_request() {
    let directory = scratch();
    let store = open_store(directory.path());
    let pull_request = seeded_id(PULL_REQUEST_ID_SEED).as_str().to_owned();
    let other = seeded_id(OTHER_PULL_REQUEST_SEED).as_str().to_owned();
    let keys: Vec<String> = (0..ENQUEUED_COUNT).map(|index| format!("key-{index}")).collect();
    for key in &keys {
        store
            .enqueue_outbox(pull_request.clone(), comment(key, "head"), BASE_TIMESTAMP)
            .await
            .expect("enqueued");
    }
    store
        .enqueue_outbox(other.clone(), comment("elsewhere", "head"), BASE_TIMESTAMP)
        .await
        .expect("enqueued");

    let listed: Vec<String> = store
        .list_outbox(other.clone())
        .await
        .expect("listed")
        .into_iter()
        .map(|entry| entry.idempotency_key)
        .collect();
    assert_eq!(listed, vec!["elsewhere".to_owned()]);
    let entries = store.list_outbox(pull_request).await.expect("listed");
    assert_eq!(entries.len(), ENQUEUED_COUNT);
    let ordered: Vec<String> = entries.iter().map(|entry| entry.idempotency_key.clone()).collect();
    assert_eq!(ordered, keys);
    assert!(entries.iter().all(|entry| entry.state == OutboxState::Queued));
}

#[tokio::test]
async fn a_duplicate_idempotency_key_is_rejected_typed() {
    let directory = scratch();
    let store = open_store(directory.path());
    let pull_request = seeded_id(PULL_REQUEST_ID_SEED).as_str().to_owned();
    store
        .enqueue_outbox(pull_request.clone(), comment("once", "head"), BASE_TIMESTAMP)
        .await
        .expect("enqueued");

    let refused =
        store.enqueue_outbox(pull_request.clone(), comment("once", "head"), BASE_TIMESTAMP).await;
    assert!(
        matches!(refused, Err(Error::OutboxDuplicateIdempotencyKey { ref idempotency_key }) if idempotency_key == "once")
    );
    assert_eq!(store.list_outbox(pull_request).await.expect("listed").len(), 1);
}

#[tokio::test]
async fn a_transition_moves_a_queued_operation_and_refuses_a_stale_expectation() {
    let directory = scratch();
    let store = open_store(directory.path());
    let pull_request = seeded_id(PULL_REQUEST_ID_SEED).as_str().to_owned();
    store
        .enqueue_outbox(pull_request.clone(), comment("move", "head"), BASE_TIMESTAMP)
        .await
        .expect("enqueued");

    let sending = store
        .transition_outbox(
            pull_request.clone(),
            "move".to_owned(),
            OutboxState::Queued,
            OutboxState::Sending,
        )
        .await
        .expect("transition");
    assert_eq!(sending.state, OutboxState::Sending);
    let stale = store
        .transition_outbox(pull_request, "move".to_owned(), OutboxState::Queued, OutboxState::Sent)
        .await;
    assert!(stale.is_err());
}

#[tokio::test]
async fn existing_review_drafts_load_as_queued_operations() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");

    let entries =
        store.list_outbox(draft.pull_request_id.as_str().to_owned()).await.expect("listed");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].state, OutboxState::Queued);
    assert!(
        matches!(&entries[0].operation, OutboxOperation::ReviewDraft { review_draft_id } if review_draft_id == draft.id.as_str())
    );
    assert_eq!(entries[0].expected_head, head.as_str());
}
