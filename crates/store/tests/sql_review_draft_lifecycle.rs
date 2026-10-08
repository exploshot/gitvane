use store::{AnchorState, ReviewDraftState, ReviewDraftVerdict};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, REVIEW_DRAFT_ID_SEED, draft_comment, open_in,
    review_draft, scratch, seed_chain, seeded_id, seeded_oid,
};

const SINGLE_ROW: usize = 1;
const TWO_ROWS: i64 = 2;
const ONE_ROW: i64 = 1;
const HEAD_SEED: &str = "aa";
const STALE_ANCHOR_SEED: &str = "bb";
const RELOCATED_HEAD_SEED: &str = "cc";
const SECOND_COMMENT_SEED: &str = "29";
const SECOND_DRAFT_SEED: &str = "f7";
const DISCARDED_AT: i64 = BASE_TIMESTAMP + 1;
const SERVER_STARTED_AT: i64 = BASE_TIMESTAMP + 5_000;
const RELOCATED_START: i32 = 3;
const RELOCATED_END: i32 = 5;
const AUTOSAVE_ATTEMPTS: i64 = 3;
const MUTATED_STATE_BODY: &str = "edited while a submission was already in flight";
const ZERO_ROWS: i64 = 0;

#[test]
fn a_discarded_review_draft_refuses_a_content_save() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");
    store::discard_review_draft(&mut connection, &draft.id, DISCARDED_AT).expect("discard");

    let refused = store::save_review_draft(&mut connection, &draft, &[]);
    assert!(refused.is_err());

    let stored = store::find_review_draft(&mut connection, &draft.id).expect("draft lookup");
    assert_eq!(stored.map(|record| record.state), Some(ReviewDraftState::Discarded));
}

#[test]
fn a_state_transition_rejects_a_mismatched_current_state() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");

    let rejected = store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Submitted,
        DISCARDED_AT,
    );
    assert!(rejected.is_err());
    let unchanged = store::find_review_draft(&mut connection, &draft.id).expect("draft lookup");
    assert_eq!(unchanged.map(|record| record.state), Some(ReviewDraftState::Drafting));

    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Submitted,
        DISCARDED_AT + 1,
    )
    .expect("submitting to submitted");

    let submitted = store::find_review_draft(&mut connection, &draft.id).expect("draft lookup");
    assert_eq!(submitted.map(|record| record.state), Some(ReviewDraftState::Submitted));
}

#[test]
fn discarding_a_draft_only_succeeds_from_drafting() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");

    store::discard_review_draft(&mut connection, &draft.id, DISCARDED_AT).expect("discard");
    let discarded = store::find_review_draft(&mut connection, &draft.id).expect("draft lookup");
    assert_eq!(discarded.map(|record| record.state), Some(ReviewDraftState::Discarded));

    let twice = store::discard_review_draft(&mut connection, &draft.id, DISCARDED_AT + 1);
    assert!(twice.is_err());

    let mut submitting = review_draft(&head, ReviewDraftState::Drafting);
    submitting.id = seeded_id(SECOND_DRAFT_SEED);
    store::save_review_draft(&mut connection, &submitting, &[]).expect("submitting draft written");
    store::transition_review_draft_state(
        &mut connection,
        &submitting.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT + 2,
    )
    .expect("drafting to submitting");
    let in_flight = store::discard_review_draft(&mut connection, &submitting.id, DISCARDED_AT + 3);
    assert!(in_flight.is_err());
    let still_submitting =
        store::find_review_draft(&mut connection, &submitting.id).expect("draft lookup");
    assert_eq!(still_submitting.map(|record| record.state), Some(ReviewDraftState::Submitting));
}

#[test]
fn a_draft_comment_can_be_deleted_by_identifier() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let first = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    let second = draft_comment(SECOND_COMMENT_SEED, &head);
    store::save_review_draft(&mut connection, &draft, &[first.clone(), second])
        .expect("draft written");
    assert_eq!(
        store::count_draft_comments(&mut connection, &draft.id).expect("comment count"),
        TWO_ROWS
    );

    let deleted = store::delete_draft_comment(&mut connection, &first.id).expect("comment deleted");
    assert!(deleted);
    assert_eq!(
        store::count_draft_comments(&mut connection, &draft.id).expect("comment count"),
        TWO_ROWS - 1
    );

    let again = store::delete_draft_comment(&mut connection, &first.id).expect("comment deleted");
    assert!(!again);
    assert_eq!(
        store::count_draft_comments(&mut connection, &draft.id).expect("comment count"),
        TWO_ROWS - 1
    );
}

#[test]
fn relocating_a_comment_moves_its_lines_and_marks_it_fresh() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    let stale_anchor = seeded_oid(STALE_ANCHOR_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &stale_anchor);
    store::save_review_draft(&mut connection, &draft, std::slice::from_ref(&comment))
        .expect("draft written");

    let stale = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(stale.len(), SINGLE_ROW);
    assert_eq!(stale[0].anchor_state, AnchorState::Stale);
    assert_eq!(stale[0].comment.anchor_head_oid, stale_anchor);

    let relocated_head = seeded_oid(RELOCATED_HEAD_SEED);
    let moved = store::relocate_draft_comment(
        &mut connection,
        &comment.id,
        RELOCATED_START,
        RELOCATED_END,
        &relocated_head,
        DISCARDED_AT,
    )
    .expect("comment relocated");
    assert!(moved);

    let fresh = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(fresh.len(), SINGLE_ROW);
    assert_eq!(fresh[0].anchor_state, AnchorState::Fresh);
    assert_eq!(fresh[0].comment.line_start, RELOCATED_START);
    assert_eq!(fresh[0].comment.line_end, RELOCATED_END);
    assert_eq!(fresh[0].comment.anchor_head_oid, relocated_head);
    assert_ne!(fresh[0].comment.anchor_head_oid, stale_anchor);
}

#[test]
fn a_review_draft_keeps_its_verdict_and_body_through_a_state_transition() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let mut draft = review_draft(&head, ReviewDraftState::Drafting);
    draft.verdict = ReviewDraftVerdict::ChangesRequested;
    draft.body = "please tighten the bound".to_string();
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");

    store::transition_review_draft_state(
        &mut connection,
        &seeded_id(REVIEW_DRAFT_ID_SEED),
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");

    let stored = store::find_review_draft(&mut connection, &seeded_id(REVIEW_DRAFT_ID_SEED))
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, ReviewDraftState::Submitting);
    assert_eq!(stored.verdict, ReviewDraftVerdict::ChangesRequested);
    assert_eq!(stored.body, "please tighten the bound");
}

#[test]
fn a_content_save_against_a_submitting_draft_is_refused_and_body_is_unchanged() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let original_body = draft.body.clone();
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");

    let mut stale_cached = draft.clone();
    stale_cached.state = ReviewDraftState::Drafting;
    stale_cached.body = MUTATED_STATE_BODY.to_string();
    stale_cached.updated_at = DISCARDED_AT + 1;
    let refused = store::save_review_draft(&mut connection, &stale_cached, &[]);
    assert!(refused.is_err());

    let stored = store::find_review_draft(&mut connection, &draft.id)
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, ReviewDraftState::Submitting);
    assert_eq!(stored.body, original_body);
}

#[test]
fn an_unconfirmed_draft_refuses_content_autosave_and_keeps_its_comments() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let original_body = draft.body.clone();
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    store::save_review_draft(&mut connection, &draft, std::slice::from_ref(&comment))
        .expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Unconfirmed,
        DISCARDED_AT + 1,
    )
    .expect("submitting to unconfirmed");

    for attempt in 0..AUTOSAVE_ATTEMPTS {
        let mut repeated_autosave = draft.clone();
        repeated_autosave.state = ReviewDraftState::Drafting;
        repeated_autosave.body = format!("autosave attempt {attempt}");
        repeated_autosave.updated_at = DISCARDED_AT + 2 + attempt;
        let refused = store::save_review_draft(&mut connection, &repeated_autosave, &[]);
        assert!(refused.is_err());
    }

    let expected_state = ReviewDraftState::Unconfirmed;
    let stored = store::find_review_draft(&mut connection, &draft.id)
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, expected_state);
    assert_eq!(stored.body, original_body);
    assert_eq!(
        store::count_draft_comments(&mut connection, &draft.id).expect("comment count"),
        ONE_ROW
    );

    let resubmit_attempt = store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT + 10,
    );
    assert!(resubmit_attempt.is_err());
}

#[test]
fn a_create_carrying_a_non_drafting_state_stores_drafting() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Submitted);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");

    let stored = store::find_review_draft(&mut connection, &draft.id)
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, ReviewDraftState::Drafting);
}

#[test]
fn an_unconfirmed_draft_can_be_confirmed_as_submitted() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Unconfirmed,
        DISCARDED_AT + 1,
    )
    .expect("submitting to unconfirmed");

    store::confirm_review_draft_submission(&mut connection, &draft.id, DISCARDED_AT + 2)
        .expect("unconfirmed confirmed as submitted");

    let stored = store::find_review_draft(&mut connection, &draft.id)
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, ReviewDraftState::Submitted);
}

#[test]
fn an_unconfirmed_draft_can_be_reopened_to_drafting_for_a_deliberate_resubmit() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Unconfirmed,
        DISCARDED_AT + 1,
    )
    .expect("submitting to unconfirmed");

    store::reopen_unconfirmed_review_draft(&mut connection, &draft.id, DISCARDED_AT + 2)
        .expect("unconfirmed reopened to drafting");

    let stored = store::find_review_draft(&mut connection, &draft.id)
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, ReviewDraftState::Drafting);

    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT + 3,
    )
    .expect("reopened draft can be resubmitted deliberately");
}

#[test]
fn confirming_or_reopening_a_draft_that_is_not_unconfirmed_is_refused() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");

    let confirm_attempt =
        store::confirm_review_draft_submission(&mut connection, &draft.id, DISCARDED_AT);
    assert!(confirm_attempt.is_err());

    let reopen_attempt =
        store::reopen_unconfirmed_review_draft(&mut connection, &draft.id, DISCARDED_AT);
    assert!(reopen_attempt.is_err());

    let stored = store::find_review_draft(&mut connection, &draft.id)
        .expect("draft lookup")
        .expect("draft present");
    assert_eq!(stored.state, ReviewDraftState::Drafting);
}

#[test]
fn deleting_a_comment_on_a_submitting_draft_is_refused() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    store::save_review_draft(&mut connection, &draft, std::slice::from_ref(&comment))
        .expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");

    let refused = store::delete_draft_comment(&mut connection, &comment.id);
    assert!(refused.is_err());
    assert_eq!(
        store::count_draft_comments(&mut connection, &draft.id).expect("comment count"),
        ONE_ROW
    );
}

#[test]
fn relocating_a_comment_on_a_submitting_draft_is_refused() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    let stale_anchor = seeded_oid(STALE_ANCHOR_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &stale_anchor);
    store::save_review_draft(&mut connection, &draft, std::slice::from_ref(&comment))
        .expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");

    let relocated_head = seeded_oid(RELOCATED_HEAD_SEED);
    let refused = store::relocate_draft_comment(
        &mut connection,
        &comment.id,
        RELOCATED_START,
        RELOCATED_END,
        &relocated_head,
        DISCARDED_AT + 1,
    );
    assert!(refused.is_err());

    let stored = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(stored.len(), SINGLE_ROW);
    assert_eq!(stored[0].anchor_state, AnchorState::Stale);
    assert_eq!(stored[0].comment.anchor_head_oid, stale_anchor);
}

#[test]
fn conditional_relocation_refuses_a_submitting_draft() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    let stale_anchor = seeded_oid(STALE_ANCHOR_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &stale_anchor);
    store::save_review_draft(&mut connection, &draft, std::slice::from_ref(&comment))
        .expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");
    let current_draft = store::find_review_draft(&mut connection, &draft.id)
        .expect("draft lookup")
        .expect("draft exists");
    let comments = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(comments.len(), SINGLE_ROW);

    let relocated_head = seeded_oid(RELOCATED_HEAD_SEED);
    let refused = store::relocate_draft_comment_if_current(
        &mut connection,
        &current_draft,
        &comments[0],
        RELOCATED_START,
        RELOCATED_END,
        &relocated_head,
        DISCARDED_AT + 1,
    );
    assert!(refused.is_err());
    let stored = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(stored.len(), SINGLE_ROW);
    assert_eq!(stored[0].anchor_state, AnchorState::Stale);
    assert_eq!(stored[0].comment.anchor_head_oid, stale_anchor);
}

// NGG-343: append is the ninth draft-content writer; without this guard a
// comment can be appended to a draft the provider already has a receipt for.
#[test]
fn appending_a_comment_to_a_submitting_draft_is_refused() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        DISCARDED_AT,
    )
    .expect("drafting to submitting");

    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    let refused = store::append_draft_comment(&mut connection, &comment);
    assert!(refused.is_err());

    assert_eq!(
        store::count_draft_comments(&mut connection, &draft.id).expect("comment count"),
        ZERO_ROWS
    );
}

#[test]
fn an_unconfirmed_draft_can_be_discarded_and_a_submitted_one_cannot() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let stuck = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &stuck, &[]).expect("draft written");
    for (expected, next, at) in [
        (ReviewDraftState::Drafting, ReviewDraftState::Submitting, DISCARDED_AT),
        (ReviewDraftState::Submitting, ReviewDraftState::Unconfirmed, DISCARDED_AT + 1),
    ] {
        store::transition_review_draft_state(&mut connection, &stuck.id, expected, next, at)
            .expect("transition");
    }
    store::discard_review_draft(&mut connection, &stuck.id, DISCARDED_AT + 2)
        .expect("unconfirmed discarded");
    let discarded = store::find_review_draft(&mut connection, &stuck.id).expect("draft lookup");
    assert_eq!(discarded.map(|record| record.state), Some(ReviewDraftState::Discarded));

    let mut landed = review_draft(&head, ReviewDraftState::Drafting);
    landed.id = seeded_id(SECOND_DRAFT_SEED);
    store::save_review_draft(&mut connection, &landed, &[]).expect("second draft written");
    for (expected, next) in [
        (ReviewDraftState::Drafting, ReviewDraftState::Submitting),
        (ReviewDraftState::Submitting, ReviewDraftState::Submitted),
    ] {
        store::transition_review_draft_state(
            &mut connection,
            &landed.id,
            expected,
            next,
            DISCARDED_AT + 3,
        )
        .expect("transition");
    }
    assert!(store::discard_review_draft(&mut connection, &landed.id, DISCARDED_AT + 4).is_err());
    let kept = store::find_review_draft(&mut connection, &landed.id).expect("draft lookup");
    assert_eq!(kept.map(|record| record.state), Some(ReviewDraftState::Submitted));
}

#[test]
fn beginning_a_submission_records_its_start_and_a_later_attempt_replaces_it() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");
    assert_eq!(
        store::find_review_draft_submission_started_at(&mut connection, &draft.id)
            .expect("start lookup before submission"),
        None
    );

    store::begin_review_draft_submission(
        &mut connection,
        &draft.id,
        &draft.pull_request_id,
        DISCARDED_AT,
        Some(SERVER_STARTED_AT),
    )
    .expect("submission begun");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Unconfirmed,
        DISCARDED_AT + 1,
    )
    .expect("submitting to unconfirmed");
    assert_eq!(
        store::find_review_draft_submission_started_at(&mut connection, &draft.id)
            .expect("start lookup after landing"),
        Some(SERVER_STARTED_AT)
    );

    store::reopen_unconfirmed_review_draft(&mut connection, &draft.id, DISCARDED_AT + 2)
        .expect("reopened");
    store::begin_review_draft_submission(
        &mut connection,
        &draft.id,
        &draft.pull_request_id,
        DISCARDED_AT + 3,
        Some(SERVER_STARTED_AT + 7),
    )
    .expect("second submission begun");
    assert_eq!(
        store::find_review_draft_submission_started_at(&mut connection, &draft.id)
            .expect("start lookup after second attempt"),
        Some(SERVER_STARTED_AT + 7)
    );
}

#[test]
fn a_missing_draft_row_is_not_found_while_a_null_start_is_none() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");
    assert_eq!(
        store::find_review_draft_submission_started_at(&mut connection, &draft.id)
            .expect("null start is a present row"),
        None
    );
    let missing = seeded_id(SECOND_DRAFT_SEED);
    assert_ne!(missing, draft.id);
    let error = store::find_review_draft_submission_started_at(&mut connection, &missing)
        .expect_err("a missing row is not a null start");
    assert!(matches!(error, shared_errors::Error::RecordNotFound { .. }), "{error:?}");
}
