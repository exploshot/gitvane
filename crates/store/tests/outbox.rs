use shared_errors::Error;
use shared_types::outbox::OutboxConflictReason;
use shared_types::outbox::{OutboxEnqueue, OutboxOperation, OutboxState};
use shared_types::provider::{
    ProviderIssueCommentRequest, ProviderMergeMethod, ProviderPullRequestAction,
    ProviderPullRequestActionRequest, ProviderReplyRequest, ProviderRepository,
    ProviderResolveThreadRequest, ProviderReviewAction, ProviderReviewSubmit,
};

use crate::sql_support::{
    BASE_TIMESTAMP, PULL_REQUEST_ID_SEED, open_store, review_draft, scratch, seed_chain, seeded_id,
    seeded_oid,
};

const HEAD_SEED: &str = "aa";
const OTHER_PULL_REQUEST_SEED: &str = "99";
const ENQUEUED_COUNT: usize = 5;

fn repository() -> ProviderRepository {
    ProviderRepository {
        connection_id: "connection".to_owned(),
        remote_id: "1".to_owned(),
        full_path: "exploshot/ngg".to_owned(),
        web_url: "https://example.test/exploshot/ngg".to_owned(),
        can_write: true,
    }
}

fn enqueue_of(key: &str, head: &str, operation: OutboxOperation) -> OutboxEnqueue {
    OutboxEnqueue { idempotency_key: key.to_owned(), expected_head: head.to_owned(), operation }
}

fn comment(key: &str, head: &str) -> OutboxEnqueue {
    enqueue_of(
        key,
        head,
        OutboxOperation::Comment(ProviderIssueCommentRequest {
            repository: repository(),
            number: 22,
            body: key.to_owned(),
        }),
    )
}

async fn move_to(store: &store::SqlStore, pull_request: &str, key: &str, path: &[OutboxState]) {
    for pair in path.windows(2) {
        store
            .transition_outbox(
                pull_request.to_owned(),
                key.to_owned(),
                pair[0],
                pair[1],
                BASE_TIMESTAMP,
            )
            .await
            .expect("transition");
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
            BASE_TIMESTAMP,
        )
        .await
        .expect("transition");
    assert_eq!(sending.state, OutboxState::Sending);
    let stale = store
        .transition_outbox(
            pull_request,
            "move".to_owned(),
            OutboxState::Queued,
            OutboxState::Sent,
            BASE_TIMESTAMP,
        )
        .await;
    assert!(matches!(
        stale,
        Err(Error::OutboxStateMismatch { ref idempotency_key, .. }) if idempotency_key == "move"
    ));
}

#[tokio::test]
async fn a_transition_outside_the_table_is_refused_typed() {
    let directory = scratch();
    let store = open_store(directory.path());
    let pull_request = seeded_id(PULL_REQUEST_ID_SEED).as_str().to_owned();
    store
        .enqueue_outbox(pull_request.clone(), comment("skip", "head"), BASE_TIMESTAMP)
        .await
        .expect("enqueued");

    let refused = store
        .transition_outbox(
            pull_request,
            "skip".to_owned(),
            OutboxState::Queued,
            OutboxState::Sent,
            BASE_TIMESTAMP,
        )
        .await;
    assert!(matches!(refused, Err(Error::OutboxTransitionRefused { .. })));
}

fn all_states() -> Vec<OutboxState> {
    vec![
        OutboxState::Queued,
        OutboxState::Sending,
        OutboxState::Uncertain,
        OutboxState::Sent,
        OutboxState::Conflict(OutboxConflictReason::HeadMoved),
        OutboxState::Conflict(OutboxConflictReason::Rejected),
        OutboxState::Conflict(OutboxConflictReason::Discarded),
    ]
}

#[test]
fn the_transition_table_has_no_exit_from_finished_states() {
    let states = all_states();
    let finished: Vec<OutboxState> =
        states.iter().copied().filter(|state| state.is_finished()).collect();
    assert!(!finished.is_empty() && finished.len() < states.len());
    for from in &finished {
        for to in &states {
            assert!(!from.can_transition_to(*to));
        }
    }
}

#[test]
fn an_uncertain_operation_cannot_resend_without_reconciling() {
    assert!(!OutboxState::Uncertain.can_transition_to(OutboxState::Sending));
}

#[tokio::test]
async fn every_operation_kind_round_trips_through_the_store() {
    let directory = scratch();
    let store = open_store(directory.path());
    let pull_request = seeded_id(PULL_REQUEST_ID_SEED).as_str().to_owned();
    let operations = vec![
        comment("comment", "head").operation,
        OutboxOperation::Reply(ProviderReplyRequest {
            repository: repository(),
            number: 22,
            thread_id: "thread".to_owned(),
            root_comment_id: "root".to_owned(),
            body: "reply".to_owned(),
            expected_head: "head".to_owned(),
        }),
        OutboxOperation::ResolveThread(ProviderResolveThreadRequest {
            repository: repository(),
            number: 22,
            thread_id: "thread".to_owned(),
            resolved: true,
        }),
        OutboxOperation::Review(ProviderReviewSubmit {
            repository: repository(),
            number: 22,
            expected_head: "head".to_owned(),
            action: ProviderReviewAction::Approve,
            body: "ship".to_owned(),
        }),
        OutboxOperation::PullRequestAction(ProviderPullRequestActionRequest {
            repository: repository(),
            number: 22,
            expected_head: "head".to_owned(),
            action: ProviderPullRequestAction::Merge { method: ProviderMergeMethod::Squash },
        }),
        OutboxOperation::PullRequestAction(ProviderPullRequestActionRequest {
            repository: repository(),
            number: 22,
            expected_head: "head".to_owned(),
            action: ProviderPullRequestAction::SetLabels { labels: vec!["bug".to_owned()] },
        }),
    ];
    for (index, operation) in operations.iter().enumerate() {
        store
            .enqueue_outbox(
                pull_request.clone(),
                enqueue_of(&format!("op-{index}"), "head", operation.clone()),
                BASE_TIMESTAMP,
            )
            .await
            .expect("enqueued");
    }

    let listed = store.list_outbox(pull_request).await.expect("listed");
    assert_eq!(listed.len(), operations.len());
    for (entry, operation) in listed.iter().zip(&operations) {
        assert_eq!(
            serde_json::to_value(&entry.operation).expect("encoded"),
            serde_json::to_value(operation).expect("encoded")
        );
    }
}

#[tokio::test]
async fn finished_operations_leave_the_outbox_and_keep_their_key_reserved() {
    let directory = scratch();
    let store = open_store(directory.path());
    let pull_request = seeded_id(PULL_REQUEST_ID_SEED).as_str().to_owned();
    for key in ["first", "second"] {
        store
            .enqueue_outbox(pull_request.clone(), comment(key, "head"), BASE_TIMESTAMP)
            .await
            .expect("enqueued");
    }
    move_to(
        &store,
        &pull_request,
        "second",
        &[OutboxState::Queued, OutboxState::Sending, OutboxState::Sent],
    )
    .await;
    move_to(
        &store,
        &pull_request,
        "first",
        &[
            OutboxState::Queued,
            OutboxState::Conflict(OutboxConflictReason::Rejected),
            OutboxState::Conflict(OutboxConflictReason::Discarded),
        ],
    )
    .await;
    assert!(store.list_outbox(pull_request.clone()).await.expect("listed").is_empty());

    store
        .enqueue_outbox(pull_request.clone(), comment("third", "head"), BASE_TIMESTAMP)
        .await
        .expect("enqueued");
    let reused =
        store.enqueue_outbox(pull_request.clone(), comment("second", "head"), BASE_TIMESTAMP).await;
    assert!(matches!(reused, Err(Error::OutboxIdempotencyKeyAlreadySent { .. })));
    let listed = store.list_outbox(pull_request).await.expect("listed");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].idempotency_key, "third");
}

#[tokio::test]
async fn an_embedded_head_that_disagrees_with_the_entry_head_is_refused() {
    let directory = scratch();
    let store = open_store(directory.path());
    let pull_request = seeded_id(PULL_REQUEST_ID_SEED).as_str().to_owned();
    let review = enqueue_of(
        "review",
        "other-head",
        OutboxOperation::Review(ProviderReviewSubmit {
            repository: repository(),
            number: 22,
            expected_head: "head".to_owned(),
            action: ProviderReviewAction::Comment,
            body: "note".to_owned(),
        }),
    );
    let refused = store.enqueue_outbox(pull_request.clone(), review, BASE_TIMESTAMP).await;
    assert!(matches!(refused, Err(Error::Validation { .. })));
    assert!(store.list_outbox(pull_request).await.expect("listed").is_empty());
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

#[tokio::test]
async fn a_listed_legacy_draft_transitions_and_its_id_cannot_be_enqueued() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");
    let pull_request = draft.pull_request_id.as_str().to_owned();
    let draft_key = draft.id.as_str().to_owned();

    let collision = store
        .enqueue_outbox(pull_request.clone(), comment(&draft_key, head.as_str()), BASE_TIMESTAMP)
        .await;
    assert!(matches!(collision, Err(Error::OutboxDuplicateIdempotencyKey { .. })));

    let moved = store
        .transition_outbox(
            pull_request.clone(),
            draft_key,
            OutboxState::Queued,
            OutboxState::Conflict(OutboxConflictReason::Discarded),
            BASE_TIMESTAMP,
        )
        .await
        .expect("legacy transition");
    assert_eq!(moved.state, OutboxState::Conflict(OutboxConflictReason::Discarded));
    let listed = store.list_outbox(pull_request).await.expect("listed");
    assert!(listed.is_empty());
}
