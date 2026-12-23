use shared_errors::{AgentBusRejection, Error};
use store::OutboxState;

use crate::sql_support::{
    BASE_TIMESTAMP, pull_request, review_draft, seed_chain, seeded_id, seeded_oid,
};

const APP_DATA_CHILD: &str = "gitvane";
const HEAD_SEED: &str = "aa";
const SUBMITTING_AT: i64 = BASE_TIMESTAMP + 1;
#[tokio::test]
async fn a_draft_found_submitting_at_store_open_is_swept_to_unconfirmed() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);

    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");
    seed_chain(&sql_store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    sql_store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");
    sql_store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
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
    assert_eq!(recovered.state, OutboxState::Uncertain);

    let confirm_attempt =
        reopened.confirm_review_draft_submission(draft.id, SUBMITTING_AT + 1).await;
    assert!(confirm_attempt.is_ok());
}

#[tokio::test]
async fn gui_startup_waits_for_peer_submission_receipt() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);
    let owner = store::open_app_sql_store(&app_data_dir).expect("owner store opened");
    seed_chain(&owner, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    owner.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");
    owner.close().await.expect("owner closed");

    let peer = store::open_peer_sql_store(&app_data_dir).expect("peer store opened");
    let (_, _, submission_guard) = peer
        .begin_review_draft_submission(
            draft.id.clone(),
            draft.pull_request_id.clone(),
            SUBMITTING_AT,
            None,
            None,
        )
        .await
        .expect("peer submission started");

    let reopened = store::open_app_sql_store(&app_data_dir).expect("owner store reopened");
    let submitting = reopened
        .find_review_draft(draft.id.clone())
        .await
        .expect("submitting draft lookup")
        .expect("submitting draft present");
    assert_eq!(submitting.state, OutboxState::Sending);

    peer.transition_review_draft_state(
        draft.id.clone(),
        OutboxState::Sending,
        OutboxState::Sent,
        SUBMITTING_AT + 1,
    )
    .await
    .expect("peer recorded provider receipt");
    drop(submission_guard);
    let submitted = reopened
        .find_review_draft(draft.id)
        .await
        .expect("submitted draft lookup")
        .expect("submitted draft present");
    assert_eq!(submitted.state, OutboxState::Sent);

    peer.close().await.expect("peer closed");
    reopened.close().await.expect("owner closed");
}

#[tokio::test]
async fn peer_recovery_targets_one_interrupted_draft_only_when_the_gui_owner_is_gone() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);

    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");
    seed_chain(&sql_store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    let mut second = pull_request(&head);
    second.id = seeded_id("f6");
    second.remote_pull_request_id = "pr-23".to_string();
    second.number = 23;
    sql_store.upsert_pull_request(second.clone()).await.expect("second pull request written");
    let mut other = review_draft(&head, OutboxState::Queued);
    other.id = seeded_id("f7");
    other.pull_request_id = second.id;
    sql_store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");
    sql_store
        .save_review_draft(other.clone(), Vec::new(), None)
        .await
        .expect("other draft written");
    sql_store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            SUBMITTING_AT,
        )
        .await
        .expect("drafting to submitting");
    sql_store
        .transition_review_draft_state(
            other.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            SUBMITTING_AT,
        )
        .await
        .expect("other drafting to submitting");

    let peer = store::open_peer_sql_store(&app_data_dir).expect("peer store opened");
    let observed = peer
        .find_review_draft(draft.id.clone())
        .await
        .expect("draft lookup")
        .expect("draft present for the peer");
    assert_eq!(observed.state, OutboxState::Sending);
    let busy =
        peer.recover_interrupted_review_draft_submission(draft.id.clone(), SUBMITTING_AT + 1).await;
    assert!(matches!(busy, Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })));
    sql_store.close().await.expect("owner store closed");
    peer.recover_interrupted_review_draft_submission(draft.id.clone(), SUBMITTING_AT + 2)
        .await
        .expect("targeted recovery");
    let recovered = peer
        .find_review_draft(draft.id)
        .await
        .expect("recovered draft lookup")
        .expect("recovered draft present");
    assert_eq!(recovered.state, OutboxState::Uncertain);
    let untouched = peer
        .find_review_draft(other.id)
        .await
        .expect("other draft lookup")
        .expect("other draft present");
    assert_eq!(untouched.state, OutboxState::Sending);
    peer.close().await.expect("peer closed");
}
