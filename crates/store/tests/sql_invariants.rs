#[path = "support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use shared_errors::Error;
use store::{AnchorState, OutboxState, RecordId};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, PULL_REQUEST_ID_SEED, draft_comment, open_store,
    provider_account, provider_repository, pull_request, review_draft, scratch, seed_chain,
    seeded_id, seeded_oid,
};

const FIRST_HEAD_SEED: &str = "aa";
const SECOND_HEAD_SEED: &str = "bb";
const OVERLONG_RECORD_ID_CHARS: usize = 8_192;
const MAX_RENDERED_ERROR_CHARS: usize = 256;
const OBSERVED_AT: i64 = BASE_TIMESTAMP + 60;
const ONE_ROW: usize = 1;

#[tokio::test]
async fn review_pull_request_insert_returns_the_id_stored_by_concurrent_sync() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    store.upsert_provider_account(provider_account()).await.expect("account written");
    store.seed_provider_repository(provider_repository()).await.expect("repository written");
    let synced = pull_request(&head);
    let missing = store
        .find_pull_request_by_provider_repository_and_number(
            synced.provider_repository_id.clone(),
            synced.number,
        )
        .await
        .expect("initial review lookup");
    assert!(missing.is_none());

    store.upsert_pull_request(synced.clone()).await.expect("concurrent sync stored pull request");
    let mut fetched = synced.clone();
    fetched.id = seeded_id("f9");
    fetched.title = "older provider response".to_string();
    let resolved = store
        .insert_review_pull_request_if_missing(fetched)
        .await
        .expect("review insert resolved existing identity");

    assert_eq!(resolved, synced.id);
    let stored = store
        .find_pull_request(synced.id.clone())
        .await
        .expect("stored pull request lookup")
        .expect("synced pull request retained");
    assert_eq!(stored.title, synced.title);
    assert_eq!(
        store
            .list_pull_requests(synced.provider_repository_id.clone())
            .await
            .expect("pull request listing")
            .len(),
        1
    );
}

#[tokio::test]
async fn advancing_a_head_stales_its_anchors_and_advances_its_drafting_reviews() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &first_head).await;

    let draft = review_draft(&first_head, OutboxState::Queued);
    let comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &first_head)];
    let written =
        store.save_review_draft(draft.clone(), comments.to_vec()).await.expect("draft written");
    assert_eq!(written, ONE_ROW);

    let before = store.list_draft_comments(draft.id.clone()).await.expect("comment listing");
    assert_eq!(before.len(), ONE_ROW);
    assert_eq!(before.first().map(|stored| stored.anchor_state), Some(AnchorState::Fresh));

    let reconciliation = store
        .advance_pull_request_head(
            seeded_id(PULL_REQUEST_ID_SEED),
            second_head.clone(),
            OBSERVED_AT,
        )
        .await
        .expect("head advanced");
    assert_eq!(reconciliation.advanced_drafts, ONE_ROW);
    assert_eq!(reconciliation.staled_comments, ONE_ROW);

    let after = store.list_draft_comments(draft.id.clone()).await.expect("comment listing");
    assert_eq!(after.len(), ONE_ROW);
    assert_eq!(after.first().map(|stored| stored.anchor_state), Some(AnchorState::Stale));
    assert_eq!(
        store
            .find_review_draft(draft.id.clone())
            .await
            .expect("draft lookup")
            .map(|found| found.head_oid),
        Some(second_head.clone())
    );
    assert_eq!(
        store
            .find_pull_request(seeded_id(PULL_REQUEST_ID_SEED))
            .await
            .expect("pull request lookup")
            .map(|found| found.head_oid),
        Some(second_head)
    );
}

#[tokio::test]
async fn saving_a_review_draft_may_not_move_its_head_outside_the_reconcile_path() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &first_head).await;

    let draft = review_draft(&first_head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");

    let mut moved = draft.clone();
    moved.head_oid = second_head;
    match store.save_review_draft(moved, Vec::new()).await {
        Ok(written) => panic!("a head change was accepted, writing {written} comments"),
        Err(Error::Validation { .. }) => (),
        Err(other) => panic!("a head change produced the wrong variant: {other:?}"),
    }
    assert_eq!(
        store
            .find_review_draft(draft.id.clone())
            .await
            .expect("draft lookup")
            .map(|found| found.head_oid),
        Some(first_head)
    );
}

#[test]
fn a_rejected_value_never_reaches_the_error_text_in_full() {
    let overlong = "z".repeat(OVERLONG_RECORD_ID_CHARS);
    assert!(overlong.len() > MAX_RENDERED_ERROR_CHARS);

    let rendered = match RecordId::parse(&overlong) {
        Ok(accepted) => panic!("an overlong record id was accepted: {accepted:?}"),
        Err(error) => error.to_string(),
    };
    assert!(rendered.len() < MAX_RENDERED_ERROR_CHARS, "rendered {} chars", rendered.len());
    assert!(!rendered.contains(overlong.as_str()));
}
