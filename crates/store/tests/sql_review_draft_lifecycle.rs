use store::{AnchorState, CommentPlacement, OutboxConflictReason, OutboxState};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, draft_comment, open_store, review_draft, scratch,
    seed_chain, seeded_id, seeded_oid,
};

const SECOND_COMMENT_SEED: &str = "e9";
const TWO_ROWS: usize = 2;
const SINGLE_ROW: usize = 1;
const ONE_ROW: i64 = 1;
const HEAD_SEED: &str = "aa";
const STALE_ANCHOR_SEED: &str = "bb";
const RELOCATED_HEAD_SEED: &str = "cc";
const SECOND_DRAFT_SEED: &str = "f7";
const DISCARDED_AT: i64 = BASE_TIMESTAMP + 1;
const SERVER_STARTED_AT: i64 = BASE_TIMESTAMP + 5_000;
const RELOCATED_START: i32 = 3;
const RELOCATED_END: i32 = 5;
const AUTOSAVE_ATTEMPTS: i64 = 3;
const MUTATED_STATE_BODY: &str = "edited while a submission was already in flight";
const ZERO_ROWS: i64 = 0;

#[tokio::test]
async fn a_state_transition_rejects_a_mismatched_current_state() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");

    let rejected = store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Sending,
            OutboxState::Sent,
            DISCARDED_AT,
        )
        .await;
    assert!(rejected.is_err());
    let unchanged = store.find_review_draft(draft.id.clone()).await.expect("draft lookup");
    assert_eq!(unchanged.map(|record| record.state), Some(OutboxState::Queued));

    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            DISCARDED_AT,
        )
        .await
        .expect("drafting to submitting");
    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Sending,
            OutboxState::Sent,
            DISCARDED_AT + 1,
        )
        .await
        .expect("submitting to submitted");

    let submitted = store.find_review_draft(draft.id.clone()).await.expect("draft lookup");
    assert_eq!(submitted.map(|record| record.state), Some(OutboxState::Sent));
}

#[tokio::test]
async fn discarding_a_draft_only_succeeds_from_drafting() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");

    store.discard_review_draft(draft.id.clone(), DISCARDED_AT).await.expect("discard");
    let discarded = store.find_review_draft(draft.id.clone()).await.expect("draft lookup");
    assert_eq!(
        discarded.map(|record| record.state),
        Some(OutboxState::Conflict(OutboxConflictReason::Discarded))
    );

    let twice = store.discard_review_draft(draft.id.clone(), DISCARDED_AT + 1).await;
    assert!(twice.is_err());

    let mut submitting = review_draft(&head, OutboxState::Queued);
    submitting.id = seeded_id(SECOND_DRAFT_SEED);
    store
        .save_review_draft(submitting.clone(), Vec::new(), None)
        .await
        .expect("submitting draft written");
    store
        .transition_review_draft_state(
            submitting.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            DISCARDED_AT + 2,
        )
        .await
        .expect("drafting to submitting");
    let in_flight = store.discard_review_draft(submitting.id.clone(), DISCARDED_AT + 3).await;
    assert!(in_flight.is_err());
    let still_submitting =
        store.find_review_draft(submitting.id.clone()).await.expect("draft lookup");
    assert_eq!(still_submitting.map(|record| record.state), Some(OutboxState::Sending));
}

#[tokio::test]
async fn relocating_a_comment_moves_its_lines_and_marks_it_fresh() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    let stale_anchor = seeded_oid(STALE_ANCHOR_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &stale_anchor);
    store
        .save_review_draft(draft.clone(), vec![comment.clone()], None)
        .await
        .expect("draft written");

    let stale = store.list_draft_comments(draft.id.clone()).await.expect("comment listing");
    assert_eq!(stale.len(), SINGLE_ROW);
    assert_eq!(stale[0].anchor_state, AnchorState::Stale);
    assert_eq!(stale[0].comment.anchor_head_oid, stale_anchor);

    let relocated_head = seeded_oid(RELOCATED_HEAD_SEED);
    let moved = store
        .relocate_draft_comment_if_current(
            draft.clone(),
            stale[0].clone(),
            CommentPlacement {
                line_start: RELOCATED_START,
                line_end: RELOCATED_END,
                anchor_head_oid: relocated_head.clone(),
                context_hash: comment.context_hash.clone(),
                updated_at: DISCARDED_AT,
            },
        )
        .await
        .expect("comment relocated");
    assert!(moved);

    let fresh = store.list_draft_comments(draft.id.clone()).await.expect("comment listing");
    assert_eq!(fresh.len(), SINGLE_ROW);
    assert_eq!(fresh[0].anchor_state, AnchorState::Fresh);
    assert_eq!(fresh[0].comment.line_start, RELOCATED_START);
    assert_eq!(fresh[0].comment.line_end, RELOCATED_END);
    assert_eq!(fresh[0].comment.anchor_head_oid, relocated_head);
    assert_ne!(fresh[0].comment.anchor_head_oid, stale_anchor);
}

#[tokio::test]
async fn a_stale_revision_save_is_refused_and_both_comments_are_kept() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    let first = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    let comments = vec![first.clone()];
    store.save_review_draft(draft.clone(), comments.clone(), None).await.expect("draft written");
    let stored = store.list_draft_comments(draft.id.clone()).await.expect("comment listing");
    let revision = store::review_draft_revision(&draft, &stored).expect("revision");

    let second = draft_comment(SECOND_COMMENT_SEED, &head);
    store
        .save_review_draft(draft.clone(), vec![first, second], Some(revision.clone()))
        .await
        .expect("second comment saved at the revision it was read at");
    let expected = store.list_draft_comments(draft.id.clone()).await.expect("comment listing");
    assert_eq!(expected.len(), TWO_ROWS);

    for stale in [Some(revision), None] {
        store
            .save_review_draft(draft.clone(), comments.clone(), stale)
            .await
            .expect_err("a save from an older read is refused");
        assert_eq!(
            store.list_draft_comments(draft.id.clone()).await.expect("comment listing"),
            expected
        );
    }

    let mut rival = draft.clone();
    rival.id = store::RecordId::generate().expect("draft id");
    store
        .save_review_draft(rival.clone(), Vec::new(), None)
        .await
        .expect_err("a second open draft for the pull request is refused");
    assert!(store.find_review_draft(rival.id).await.expect("draft read").is_none());
}

#[tokio::test]
async fn a_content_save_against_a_submitting_draft_is_refused_and_body_is_unchanged() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    let original_body = draft.body.clone();
    store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");
    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            DISCARDED_AT,
        )
        .await
        .expect("drafting to submitting");

    let mut stale_cached = draft.clone();
    stale_cached.state = OutboxState::Queued;
    stale_cached.body = MUTATED_STATE_BODY.to_string();
    stale_cached.updated_at = DISCARDED_AT + 1;
    let refused = store.save_review_draft(stale_cached.clone(), Vec::new(), None).await;
    assert!(refused.is_err());

    let stored = store
        .find_review_draft(draft.id.clone())
        .await
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, OutboxState::Sending);
    assert_eq!(stored.body, original_body);
}

#[tokio::test]
async fn an_unconfirmed_draft_refuses_content_autosave_and_keeps_its_comments() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    let original_body = draft.body.clone();
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    store
        .save_review_draft(draft.clone(), vec![comment.clone()], None)
        .await
        .expect("draft written");
    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            DISCARDED_AT,
        )
        .await
        .expect("drafting to submitting");
    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Sending,
            OutboxState::Uncertain,
            DISCARDED_AT + 1,
        )
        .await
        .expect("submitting to unconfirmed");

    for attempt in 0..AUTOSAVE_ATTEMPTS {
        let mut repeated_autosave = draft.clone();
        repeated_autosave.state = OutboxState::Queued;
        repeated_autosave.body = format!("autosave attempt {attempt}");
        repeated_autosave.updated_at = DISCARDED_AT + 2 + attempt;
        let refused = store.save_review_draft(repeated_autosave.clone(), Vec::new(), None).await;
        assert!(refused.is_err());
    }

    let expected_state = OutboxState::Uncertain;
    let stored = store
        .find_review_draft(draft.id.clone())
        .await
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, expected_state);
    assert_eq!(stored.body, original_body);
    assert_eq!(store.count_draft_comments(draft.id.clone()).await.expect("comment count"), ONE_ROW);

    let resubmit_attempt = store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            DISCARDED_AT + 10,
        )
        .await;
    assert!(resubmit_attempt.is_err());
}

#[tokio::test]
async fn an_unconfirmed_draft_can_be_reopened_to_drafting_for_a_deliberate_resubmit() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");
    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            DISCARDED_AT,
        )
        .await
        .expect("drafting to submitting");
    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Sending,
            OutboxState::Uncertain,
            DISCARDED_AT + 1,
        )
        .await
        .expect("submitting to unconfirmed");

    store
        .reopen_unconfirmed_review_draft(draft.id.clone(), DISCARDED_AT + 2)
        .await
        .expect("unconfirmed reopened to drafting");

    let stored = store
        .find_review_draft(draft.id.clone())
        .await
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, OutboxState::Queued);

    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            DISCARDED_AT + 3,
        )
        .await
        .expect("reopened draft can be resubmitted deliberately");
}

// Append is the ninth draft-content writer; without this guard a
// comment can be appended to a draft the provider already has a receipt for.
#[tokio::test]
async fn appending_a_comment_to_a_submitting_draft_is_refused() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");
    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            DISCARDED_AT,
        )
        .await
        .expect("drafting to submitting");

    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    let refused = store.append_draft_comment(comment.clone()).await;
    assert!(refused.is_err());

    assert_eq!(
        store.count_draft_comments(draft.id.clone()).await.expect("comment count"),
        ZERO_ROWS
    );
}

#[tokio::test]
async fn beginning_a_submission_records_its_start_and_a_later_attempt_replaces_it() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");
    assert_eq!(
        store
            .find_review_draft_submission_started_at(draft.id.clone())
            .await
            .expect("start lookup before submission"),
        None
    );

    store
        .begin_review_draft_submission(
            draft.id.clone(),
            draft.pull_request_id.clone(),
            DISCARDED_AT,
            Some(SERVER_STARTED_AT),
            None,
        )
        .await
        .expect("submission begun");
    store
        .transition_review_draft_state(
            draft.id.clone(),
            OutboxState::Sending,
            OutboxState::Uncertain,
            DISCARDED_AT + 1,
        )
        .await
        .expect("submitting to unconfirmed");
    assert_eq!(
        store
            .find_review_draft_submission_started_at(draft.id.clone())
            .await
            .expect("start lookup after landing"),
        Some(SERVER_STARTED_AT)
    );

    store
        .reopen_unconfirmed_review_draft(draft.id.clone(), DISCARDED_AT + 2)
        .await
        .expect("reopened");
    store
        .begin_review_draft_submission(
            draft.id.clone(),
            draft.pull_request_id.clone(),
            DISCARDED_AT + 3,
            Some(SERVER_STARTED_AT + 7),
            None,
        )
        .await
        .expect("second submission begun");
    assert_eq!(
        store
            .find_review_draft_submission_started_at(draft.id.clone())
            .await
            .expect("start lookup after second attempt"),
        Some(SERVER_STARTED_AT + 7)
    );
}

#[tokio::test]
async fn a_submission_of_a_draft_that_changed_since_it_was_seen_never_begins() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&store, &head).await;
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new(), None).await.expect("draft written");

    let refused = store
        .begin_review_draft_submission(
            draft.id.clone(),
            draft.pull_request_id.clone(),
            DISCARDED_AT,
            Some(SERVER_STARTED_AT),
            Some("an earlier revision".to_owned()),
        )
        .await;

    assert!(refused.is_err());
    let held = store.find_review_draft(draft.id.clone()).await.expect("draft read");
    assert_eq!(held.map(|held| held.state), Some(OutboxState::Queued));
}
