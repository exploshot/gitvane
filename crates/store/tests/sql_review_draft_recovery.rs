use shared_errors::{AgentBusRejection, Error};
use std::time::Duration;
use store::{CommitOid, ReviewDraftState};

use crate::sql_support::{
    BASE_TIMESTAMP, provider_account, provider_repository, pull_request, repository, review_draft,
    seeded_id, seeded_oid, worktree,
};

const APP_DATA_CHILD: &str = "gitvane";
const HEAD_SEED: &str = "aa";
const SUBMITTING_AT: i64 = BASE_TIMESTAMP + 1;
const OTHER_DRAFT_SEED: &str = "f7";
const RECOVERY_WAIT: Duration = Duration::from_secs(2);
const RECOVERY_POLL: Duration = Duration::from_millis(10);
const BUSY_RECOVERY_WAIT: Duration = Duration::from_secs(8);
const SQLITE_BEGIN_WRITING: &str = "BEGIN IMMEDIATE;";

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
async fn gui_startup_waits_for_peer_submission_receipt() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);
    let owner = store::open_app_sql_store(&app_data_dir).expect("owner store opened");
    seed_chain_async(&owner, &head).await;
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    owner.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");
    owner.close().await.expect("owner closed");

    let peer = store::open_peer_sql_store(&app_data_dir).expect("peer store opened");
    let (_, _, submission_guard) = peer
        .begin_review_draft_submission(
            draft.id.clone(),
            draft.pull_request_id.clone(),
            SUBMITTING_AT,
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
    assert_eq!(submitting.state, ReviewDraftState::Submitting);

    peer.transition_review_draft_state(
        draft.id.clone(),
        ReviewDraftState::Submitting,
        ReviewDraftState::Submitted,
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
    assert_eq!(submitted.state, ReviewDraftState::Submitted);

    peer.close().await.expect("peer closed");
    reopened.close().await.expect("owner closed");
}

#[tokio::test]
async fn peer_recovery_targets_one_interrupted_draft_only_when_the_gui_owner_is_gone() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);

    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");
    seed_chain_async(&sql_store, &head).await;
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let mut other = review_draft(&head, ReviewDraftState::Drafting);
    other.id = seeded_id("f7");
    sql_store.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");
    sql_store.save_review_draft(other.clone(), Vec::new()).await.expect("other draft written");
    sql_store
        .transition_review_draft_state(
            draft.id.clone(),
            ReviewDraftState::Drafting,
            ReviewDraftState::Submitting,
            SUBMITTING_AT,
        )
        .await
        .expect("drafting to submitting");
    sql_store
        .transition_review_draft_state(
            other.id.clone(),
            ReviewDraftState::Drafting,
            ReviewDraftState::Submitting,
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
    assert_eq!(observed.state, ReviewDraftState::Submitting);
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
    assert_eq!(recovered.state, ReviewDraftState::Unconfirmed);
    let untouched = peer
        .find_review_draft(other.id)
        .await
        .expect("other draft lookup")
        .expect("other draft present");
    assert_eq!(untouched.state, ReviewDraftState::Submitting);
    peer.close().await.expect("peer closed");
}

#[tokio::test]
async fn gui_owner_recovers_selected_interrupted_draft_while_peer_remains_blocked() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);
    let owner = store::open_app_sql_store(&app_data_dir).expect("owner store opened");
    seed_chain_async(&owner, &head).await;
    let selected = review_draft(&head, ReviewDraftState::Drafting);
    let mut other = review_draft(&head, ReviewDraftState::Drafting);
    other.id = seeded_id("f7");
    owner.save_review_draft(selected.clone(), Vec::new()).await.expect("selected draft written");
    owner.save_review_draft(other.clone(), Vec::new()).await.expect("other draft written");
    for id in [selected.id.clone(), other.id.clone()] {
        owner
            .transition_review_draft_state(
                id,
                ReviewDraftState::Drafting,
                ReviewDraftState::Submitting,
                SUBMITTING_AT,
            )
            .await
            .expect("draft entered submitting");
    }

    let peer = store::open_peer_sql_store(&app_data_dir).expect("peer store opened");
    owner
        .recover_interrupted_review_draft_submission(selected.id.clone(), SUBMITTING_AT + 1)
        .await
        .expect("owner recovered selected draft");
    let selected_state = owner.find_review_draft(selected.id).await.expect("selected lookup");
    assert_eq!(selected_state.expect("selected exists").state, ReviewDraftState::Unconfirmed);
    let other_state = owner.find_review_draft(other.id.clone()).await.expect("other lookup");
    assert_eq!(other_state.expect("other exists").state, ReviewDraftState::Submitting);
    let peer_attempt =
        peer.recover_interrupted_review_draft_submission(other.id, SUBMITTING_AT + 2).await;
    assert!(matches!(
        peer_attempt,
        Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })
    ));
    peer.close().await.expect("peer closed");
    owner.close().await.expect("owner closed");
}

#[tokio::test]
async fn gui_recovery_waits_for_peer_submission_receipt() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);
    let owner = store::open_app_sql_store(&app_data_dir).expect("owner store opened");
    seed_chain_async(&owner, &head).await;
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    owner.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");
    let peer = store::open_peer_sql_store(&app_data_dir).expect("peer store opened");

    let (_, _, submission_guard) = peer
        .begin_review_draft_submission(
            draft.id.clone(),
            draft.pull_request_id.clone(),
            SUBMITTING_AT,
            None,
        )
        .await
        .expect("peer submission started");
    let recovery = owner
        .recover_interrupted_review_draft_submission(draft.id.clone(), SUBMITTING_AT + 1)
        .await;
    assert!(matches!(recovery, Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })));

    peer.transition_review_draft_state(
        draft.id.clone(),
        ReviewDraftState::Submitting,
        ReviewDraftState::Submitted,
        SUBMITTING_AT + 2,
    )
    .await
    .expect("peer recorded provider receipt");
    drop(submission_guard);
    let recorded = owner
        .find_review_draft(draft.id)
        .await
        .expect("confirmed draft lookup")
        .expect("confirmed draft present");
    assert_eq!(recorded.state, ReviewDraftState::Submitted);
    peer.close().await.expect("peer closed");
    owner.close().await.expect("owner closed");
}

#[tokio::test]
async fn cancelled_submission_releases_its_lock_for_recovery() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);
    let owner = store::open_app_sql_store(&app_data_dir).expect("owner store opened");
    seed_chain_async(&owner, &head).await;
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    owner.save_review_draft(draft.clone(), Vec::new()).await.expect("draft written");
    let (_, _, submission_guard) = owner
        .begin_review_draft_submission(
            draft.id.clone(),
            draft.pull_request_id.clone(),
            SUBMITTING_AT,
            None,
        )
        .await
        .expect("submission started");
    let (started, ready) = tokio::sync::oneshot::channel();
    let submission = tokio::spawn(async move {
        let _submission_guard = submission_guard;
        started.send(()).expect("submission task signaled");
        std::future::pending::<()>().await;
    });
    ready.await.expect("submission task started");
    let busy = owner
        .recover_interrupted_review_draft_submission(draft.id.clone(), SUBMITTING_AT + 1)
        .await;
    assert!(matches!(busy, Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })));

    submission.abort();
    assert!(submission.await.expect_err("submission cancelled").is_cancelled());
    owner
        .recover_interrupted_review_draft_submission(draft.id.clone(), SUBMITTING_AT + 2)
        .await
        .expect("cancelled submission recovered");
    let recovered =
        owner.find_review_draft(draft.id).await.expect("draft lookup").expect("draft present");
    assert_eq!(recovered.state, ReviewDraftState::Unconfirmed);
    owner.close().await.expect("owner closed");
}

#[tokio::test]
async fn gui_startup_recovers_abandoned_draft_after_unrelated_peer_submission_finishes() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);
    let owner = store::open_app_sql_store(&app_data_dir).expect("owner store opened");
    seed_chain_async(&owner, &head).await;
    let abandoned = review_draft(&head, ReviewDraftState::Drafting);
    let mut active = review_draft(&head, ReviewDraftState::Drafting);
    active.id = seeded_id(OTHER_DRAFT_SEED);
    owner.save_review_draft(abandoned.clone(), Vec::new()).await.expect("abandoned draft written");
    owner.save_review_draft(active.clone(), Vec::new()).await.expect("active draft written");
    owner
        .transition_review_draft_state(
            abandoned.id.clone(),
            ReviewDraftState::Drafting,
            ReviewDraftState::Submitting,
            SUBMITTING_AT,
        )
        .await
        .expect("abandoned draft entered submitting");
    owner.close().await.expect("owner closed");

    let peer = store::open_peer_sql_store(&app_data_dir).expect("peer store opened");
    let (_, _, submission_guard) = peer
        .begin_review_draft_submission(
            active.id.clone(),
            active.pull_request_id.clone(),
            SUBMITTING_AT,
            None,
        )
        .await
        .expect("peer submission started");
    let reopened = store::open_app_sql_store(&app_data_dir).expect("owner store reopened");
    let before = reopened
        .find_review_draft(abandoned.id.clone())
        .await
        .expect("abandoned draft lookup")
        .expect("abandoned draft present");
    assert_eq!(before.state, ReviewDraftState::Submitting);
    peer.transition_review_draft_state(
        active.id.clone(),
        ReviewDraftState::Submitting,
        ReviewDraftState::Submitted,
        SUBMITTING_AT + 1,
    )
    .await
    .expect("peer recorded provider receipt");
    drop(submission_guard);
    tokio::time::timeout(RECOVERY_WAIT, async {
        loop {
            let draft = reopened
                .find_review_draft(abandoned.id.clone())
                .await
                .expect("abandoned draft lookup")
                .expect("abandoned draft present");
            if draft.state == ReviewDraftState::Unconfirmed {
                break;
            }
            tokio::time::sleep(RECOVERY_POLL).await;
        }
    })
    .await
    .expect("deferred recovery completed");
    let submitted = reopened
        .find_review_draft(active.id)
        .await
        .expect("active draft lookup")
        .expect("active draft present");
    assert_eq!(submitted.state, ReviewDraftState::Submitted);
    peer.close().await.expect("peer closed");
    reopened.close().await.expect("owner closed");
}

#[tokio::test]
async fn deferred_recovery_failure_preserves_store_access_and_retries() {
    let directory = tempfile::TempDir::new().expect("temporary directory");
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let head = seeded_oid(HEAD_SEED);
    let owner = store::open_app_sql_store(&app_data_dir).expect("owner store opened");
    seed_chain_async(&owner, &head).await;
    let abandoned = review_draft(&head, ReviewDraftState::Drafting);
    let mut active = review_draft(&head, ReviewDraftState::Drafting);
    active.id = seeded_id(OTHER_DRAFT_SEED);
    owner.save_review_draft(abandoned.clone(), Vec::new()).await.expect("abandoned draft written");
    owner.save_review_draft(active.clone(), Vec::new()).await.expect("active draft written");
    owner
        .transition_review_draft_state(
            abandoned.id.clone(),
            ReviewDraftState::Drafting,
            ReviewDraftState::Submitting,
            SUBMITTING_AT,
        )
        .await
        .expect("abandoned draft entered submitting");
    owner.close().await.expect("owner closed");

    let peer = store::open_peer_sql_store(&app_data_dir).expect("peer store opened");
    let (_, _, submission_guard) = peer
        .begin_review_draft_submission(
            active.id.clone(),
            active.pull_request_id.clone(),
            SUBMITTING_AT,
            None,
        )
        .await
        .expect("peer submission started");
    let reopened = store::open_app_sql_store(&app_data_dir).expect("owner store reopened");
    assert!(matches!(reopened.review_draft_recovery_status(), Ok(false)));
    let writer = rusqlite::Connection::open(store::sql_database_path(&app_data_dir))
        .expect("external writer opened");
    writer.execute_batch(SQLITE_BEGIN_WRITING).expect("external writer began transaction");
    drop(submission_guard);

    tokio::time::timeout(BUSY_RECOVERY_WAIT, async {
        loop {
            match reopened.review_draft_recovery_status() {
                Ok(false) => {}
                Err(Error::StoreBusy { .. }) => break,
                other => panic!("unexpected recovery status while writer is held: {other:?}"),
            }
            tokio::time::sleep(RECOVERY_POLL).await;
        }
    })
    .await
    .expect("deferred recovery reported a typed failure");
    let repositories = reopened.list_repositories().await.expect("unrelated read after failure");
    assert_eq!(repositories.len(), 1);
    drop(writer);
    reopened.upsert_repository(repository()).await.expect("unrelated write after failure");
    assert_eq!(reopened.list_repositories().await.expect("unrelated read after write").len(), 1);

    tokio::time::timeout(RECOVERY_WAIT, async {
        loop {
            if matches!(reopened.review_draft_recovery_status(), Ok(true)) {
                break;
            }
            tokio::time::sleep(RECOVERY_POLL).await;
        }
    })
    .await
    .expect("deferred recovery retried successfully");
    let recovered = reopened
        .find_review_draft(abandoned.id)
        .await
        .expect("recovered draft lookup")
        .expect("recovered draft present");
    assert_eq!(recovered.state, ReviewDraftState::Unconfirmed);
    peer.close().await.expect("peer closed");
    reopened.close().await.expect("owner closed");
}
