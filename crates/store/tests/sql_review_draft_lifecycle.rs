mod sql_support;

use store::{AnchorState, ReviewDraftState, ReviewDraftVerdict};

use crate::sql_support::{
    draft_comment, open_in, review_draft, scratch, seed_chain, seeded_id, seeded_oid,
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, REVIEW_DRAFT_ID_SEED,
};

const SINGLE_ROW: usize = 1;
const TWO_ROWS: i64 = 2;
const HEAD_SEED: &str = "aa";
const STALE_ANCHOR_SEED: &str = "bb";
const RELOCATED_HEAD_SEED: &str = "cc";
const SECOND_COMMENT_SEED: &str = "29";
const SECOND_DRAFT_SEED: &str = "f7";
const DISCARDED_AT: i64 = BASE_TIMESTAMP + 1;
const RELOCATED_START: i32 = 3;
const RELOCATED_END: i32 = 5;

#[test]
fn a_discarded_review_draft_is_accepted_by_the_state_check() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Discarded);
    let written =
        store::save_review_draft(&mut connection, &draft, &[]).expect("discarded draft written");
    assert_eq!(written, 0);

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

    let mut submitting = review_draft(&head, ReviewDraftState::Submitting);
    submitting.id = seeded_id(SECOND_DRAFT_SEED);
    store::save_review_draft(&mut connection, &submitting, &[]).expect("submitting draft written");
    let in_flight = store::discard_review_draft(&mut connection, &submitting.id, DISCARDED_AT + 2);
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
