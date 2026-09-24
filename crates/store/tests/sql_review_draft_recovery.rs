mod sql_support;

use store::{CommitOid, ReviewDraftState};

use crate::sql_support::{
    provider_account, provider_repository, pull_request, repository, review_draft, seeded_oid,
    worktree, BASE_TIMESTAMP,
};

const APP_DATA_CHILD: &str = "gitvane";
const HEAD_SEED: &str = "aa";
const SUBMITTING_AT: i64 = BASE_TIMESTAMP + 1;

async fn seed_chain_async(sql_store: &store::SqlStore, head: &CommitOid) {
    sql_store.upsert_repository(repository()).await.expect("repository written");
    sql_store.upsert_worktree(worktree()).await.expect("worktree written");
    sql_store.upsert_provider_account(provider_account()).await.expect("account written");
    sql_store
        .upsert_provider_repository(provider_repository())
        .await
        .expect("provider repository written");
    sql_store.upsert_pull_request(pull_request(head)).await.expect("pull request written");
}

#[tokio::test]
async fn a_draft_found_submitting_at_store_open_is_swept_to_unconfirmed() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);

    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");
    seed_chain_async(&sql_store, &head).await;
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    sql_store.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");
    sql_store
        .transition_review_draft_state(
            draft.id.clone(),
            ReviewDraftState::Drafting,
            ReviewDraftState::Submitting,
            SUBMITTING_AT,
        )
        .await
        .expect("drafting to submitting");
    sql_store.close().await.expect("store closed");

    let reopened = store::open_app_sql_store(&app_data_dir).expect("sql store reopened");
    let recovered = reopened
        .find_review_draft(draft.id.clone())
        .await
        .expect("draft lookup")
        .expect("draft present after reopen");
    assert_eq!(recovered.state, ReviewDraftState::Unconfirmed);

    let confirm_attempt =
        reopened.confirm_review_draft_submission(draft.id, SUBMITTING_AT + 1).await;
    assert!(confirm_attempt.is_ok());
}

#[tokio::test]
async fn a_peer_open_leaves_a_submitting_draft_untouched() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);

    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");
    seed_chain_async(&sql_store, &head).await;
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    sql_store.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");
    sql_store
        .transition_review_draft_state(
            draft.id.clone(),
            ReviewDraftState::Drafting,
            ReviewDraftState::Submitting,
            SUBMITTING_AT,
        )
        .await
        .expect("drafting to submitting");

    let peer = store::open_peer_sql_store(&app_data_dir).expect("peer store opened");
    let observed = peer
        .find_review_draft(draft.id.clone())
        .await
        .expect("draft lookup")
        .expect("draft present for the peer");
    assert_eq!(observed.state, ReviewDraftState::Submitting);
    peer.close().await.expect("peer closed");
    sql_store.close().await.expect("store closed");
}
