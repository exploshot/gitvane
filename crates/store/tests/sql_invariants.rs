use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_errors::Error;
use store::{
    AnchorState, MAX_DRAFT_COMMENTS_PER_DRAFT, RecordId, RepositoryProviderLinkOutcome,
    ReviewDraftState,
};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, PULL_REQUEST_ID_SEED, REVIEW_DRAFT_ID_SEED,
    draft_comment, open_in, provider_account, provider_repository, pull_request, repository,
    review_draft, saved_pr_view, scratch, seed_chain, seeded_id, seeded_oid,
};

const FIRST_HEAD_SEED: &str = "aa";
const SECOND_HEAD_SEED: &str = "bb";
const SECOND_COMMENT_SEED: &str = "29";
const BROKEN_VIEW_SEED: &str = "3a";
const ALIEN_DATABASE_FILE: &str = "foreign.sqlite3";
const ALIEN_TABLE_STATEMENT: &str =
    "CREATE TABLE alien_ledger (id TEXT PRIMARY KEY NOT NULL) STRICT;";
const UNPARSEABLE_FILTER_JSON: &str = "{ this is not a saved view filter";
const BROKEN_VIEW_NAME: &str = "broken view";
const OVERLONG_RECORD_ID_CHARS: usize = 8_192;
const MAX_RENDERED_ERROR_CHARS: usize = 256;
const SECOND_COMMENT_LINE_START: i32 = 40;
const SECOND_COMMENT_LINE_END: i32 = 44;
const OBSERVED_AT: i64 = BASE_TIMESTAMP + 60;
const NO_ROWS: i64 = 0;
const NO_DRAFTS: usize = 0;
const NO_STALED_COMMENTS: usize = 0;
const ONE_ROW: usize = 1;
const TWO_ROWS: usize = 2;
const BROKEN_VIEW_SORT_ORDER: i32 = 1;
const RECORD_ID_HEX_WIDTH: usize = 32;
const NEGATIVE_LINK_TIMESTAMP: i64 = -1;

fn indexed_id(index: usize) -> RecordId {
    RecordId::parse(&format!("{index:0width$x}", index = index, width = RECORD_ID_HEX_WIDTH))
        .expect("indexed record id")
}

#[test]
fn review_pull_request_insert_returns_the_id_stored_by_concurrent_sync() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    store::upsert_provider_account(&mut connection, &provider_account()).expect("account written");
    store::upsert_provider_repository(&mut connection, &provider_repository())
        .expect("repository written");
    let synced = pull_request(&head);
    let missing = store::find_pull_request_by_provider_repository_and_number(
        &mut connection,
        &synced.provider_repository_id,
        synced.number,
    )
    .expect("initial review lookup");
    assert!(missing.is_none());

    store::upsert_pull_request(&mut connection, &synced)
        .expect("concurrent sync stored pull request");
    let mut fetched = synced.clone();
    fetched.id = seeded_id("f9");
    fetched.title = "older provider response".to_string();
    let resolved = store::insert_review_pull_request_if_missing(&mut connection, &fetched)
        .expect("review insert resolved existing identity");

    assert_eq!(resolved, synced.id);
    let stored = store::find_pull_request(&mut connection, &synced.id)
        .expect("stored pull request lookup")
        .expect("synced pull request retained");
    assert_eq!(stored.title, synced.title);
    assert_eq!(
        store::list_pull_requests(&mut connection, &synced.provider_repository_id)
            .expect("pull request listing")
            .len(),
        1
    );
}

#[test]
fn a_draft_comment_naming_an_absent_draft_is_refused_by_the_foreign_key() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);

    assert_eq!(
        store::find_review_draft(&mut connection, &seeded_id(REVIEW_DRAFT_ID_SEED))
            .expect("draft lookup"),
        None
    );

    let orphan = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    match store::append_draft_comment(&mut connection, &orphan) {
        Ok(state) => panic!("orphan comment was accepted with anchor state {state:?}"),
        Err(Error::Store { .. }) => (),
        Err(other) => panic!("orphan comment produced the wrong variant: {other:?}"),
    }
    assert_eq!(
        store::count_draft_comments(&mut connection, &seeded_id(REVIEW_DRAFT_ID_SEED))
            .expect("comment count"),
        NO_ROWS
    );
}

#[test]
fn advancing_a_head_stales_its_anchors_and_advances_its_drafting_reviews() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);

    let draft = review_draft(&first_head, ReviewDraftState::Drafting);
    let comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &first_head)];
    let written =
        store::save_review_draft(&mut connection, &draft, &comments).expect("draft written");
    assert_eq!(written, ONE_ROW);

    let before = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(before.len(), ONE_ROW);
    assert_eq!(before.first().map(|stored| stored.anchor_state), Some(AnchorState::Fresh));

    let reconciliation = store::advance_pull_request_head(
        &mut connection,
        &seeded_id(PULL_REQUEST_ID_SEED),
        &second_head,
        OBSERVED_AT,
    )
    .expect("head advanced");
    assert_eq!(reconciliation.advanced_drafts, ONE_ROW);
    assert_eq!(reconciliation.staled_comments, ONE_ROW);

    let after = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(after.len(), ONE_ROW);
    assert_eq!(after.first().map(|stored| stored.anchor_state), Some(AnchorState::Stale));
    assert_eq!(
        store::find_review_draft(&mut connection, &draft.id)
            .expect("draft lookup")
            .map(|found| found.head_oid),
        Some(second_head.clone())
    );
    assert_eq!(
        store::find_pull_request(&mut connection, &seeded_id(PULL_REQUEST_ID_SEED))
            .expect("pull request lookup")
            .map(|found| found.head_oid),
        Some(second_head)
    );
}

#[test]
fn a_submitted_review_draft_is_not_advanced_by_a_head_reconciliation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);

    let draft = review_draft(&first_head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        BASE_TIMESTAMP + 1,
    )
    .expect("drafting to submitting");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Submitted,
        BASE_TIMESTAMP + 2,
    )
    .expect("submitting to submitted");

    let reconciliation = store::advance_pull_request_head(
        &mut connection,
        &seeded_id(PULL_REQUEST_ID_SEED),
        &second_head,
        OBSERVED_AT,
    )
    .expect("head advanced");
    assert_eq!(reconciliation.advanced_drafts, NO_DRAFTS);
    assert_eq!(
        store::find_review_draft(&mut connection, &draft.id)
            .expect("draft lookup")
            .map(|found| found.head_oid),
        Some(first_head)
    );
}

// NGG-343: the comment stale sweep must mirror the sibling head-advance
// filter (Drafting only), or a Submitted draft's record of what was sent
// mutates after the fact.
#[test]
fn a_submitted_review_drafts_comments_are_not_staled_by_a_head_reconciliation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);

    let draft = review_draft(&first_head, ReviewDraftState::Drafting);
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &first_head);
    store::save_review_draft(&mut connection, &draft, std::slice::from_ref(&comment))
        .expect("draft written");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        BASE_TIMESTAMP + 1,
    )
    .expect("drafting to submitting");
    store::transition_review_draft_state(
        &mut connection,
        &draft.id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Submitted,
        BASE_TIMESTAMP + 2,
    )
    .expect("submitting to submitted");

    let before = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(before.len(), ONE_ROW);
    assert_eq!(before[0].anchor_state, AnchorState::Fresh);

    let reconciliation = store::advance_pull_request_head(
        &mut connection,
        &seeded_id(PULL_REQUEST_ID_SEED),
        &second_head,
        OBSERVED_AT,
    )
    .expect("head advanced");
    assert_eq!(reconciliation.staled_comments, NO_STALED_COMMENTS);

    let after = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(after.len(), ONE_ROW);
    assert_eq!(after[0].anchor_state, AnchorState::Fresh);
    assert_eq!(after[0].comment.anchor_head_oid, first_head);
    assert_eq!(after[0].comment.updated_at, before[0].comment.updated_at);
}

#[test]
fn saving_a_review_draft_may_not_move_its_head_outside_the_reconcile_path() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);

    let draft = review_draft(&first_head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).expect("draft written");

    let mut moved = draft.clone();
    moved.head_oid = second_head;
    match store::save_review_draft(&mut connection, &moved, &[]) {
        Ok(written) => panic!("a head change was accepted, writing {written} comments"),
        Err(Error::Validation { .. }) => (),
        Err(other) => panic!("a head change produced the wrong variant: {other:?}"),
    }
    assert_eq!(
        store::find_review_draft(&mut connection, &draft.id)
            .expect("draft lookup")
            .map(|found| found.head_oid),
        Some(first_head)
    );
}

#[test]
fn anchor_state_is_derived_from_the_draft_head_and_never_supplied() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);

    let draft = review_draft(&first_head, ReviewDraftState::Drafting);
    let mut trailing = draft_comment(SECOND_COMMENT_SEED, &second_head);
    trailing.line_start = SECOND_COMMENT_LINE_START;
    trailing.line_end = SECOND_COMMENT_LINE_END;
    let comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &first_head), trailing];

    let written =
        store::save_review_draft(&mut connection, &draft, &comments).expect("draft written");
    assert_eq!(written, TWO_ROWS);

    let stored = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(stored.len(), TWO_ROWS);
    let states: Vec<AnchorState> = stored.iter().map(|entry| entry.anchor_state).collect();
    assert_eq!(states, vec![AnchorState::Fresh, AnchorState::Stale]);
}

#[test]
fn the_comment_ceiling_is_enforced_inside_the_writing_transaction() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);

    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let over_ceiling =
        usize::try_from(MAX_DRAFT_COMMENTS_PER_DRAFT).expect("ceiling fits usize") + ONE_ROW;
    let comments: Vec<_> = (0..over_ceiling)
        .map(|index| {
            let mut comment = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
            comment.id = indexed_id(index);
            comment
        })
        .collect();
    assert_eq!(comments.len(), over_ceiling);
    assert!(
        i64::try_from(comments.len()).expect("comment count fits i64")
            > MAX_DRAFT_COMMENTS_PER_DRAFT
    );

    match store::save_review_draft(&mut connection, &draft, &comments) {
        Ok(written) => panic!("the ceiling was not enforced; {written} comments were written"),
        Err(Error::Validation { .. }) => (),
        Err(other) => panic!("the ceiling produced the wrong variant: {other:?}"),
    }

    assert_eq!(
        store::count_draft_comments(&mut connection, &draft.id).expect("comment count"),
        NO_ROWS
    );
    assert_eq!(store::find_review_draft(&mut connection, &draft.id).expect("draft lookup"), None);
}

#[test]
fn a_populated_database_without_a_migration_table_is_refused() {
    let directory = scratch();
    let path = directory.path().join(ALIEN_DATABASE_FILE);
    let rendered = path.to_str().expect("database path is utf-8").to_string();
    let mut alien = SqliteConnection::establish(&rendered).expect("alien database");
    alien.batch_execute(ALIEN_TABLE_STATEMENT).expect("alien table created");
    drop(alien);

    match store::open_migrated(&path) {
        Ok(_) => panic!("a foreign database was adopted instead of refused"),
        Err(Error::Store { .. }) => (),
        Err(other) => panic!("a foreign database produced the wrong variant: {other:?}"),
    }
}

#[test]
fn a_saved_view_with_an_unparseable_filter_is_isolated_and_counted() {
    use store::sql_schema::saved_pr_view::dsl as saved_pr_view_dsl;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let sound = saved_pr_view(None);
    store::upsert_saved_pr_view(&mut connection, &sound).expect("saved view written");

    let broken_id = seeded_id(BROKEN_VIEW_SEED);
    let inserted = diesel::insert_into(saved_pr_view_dsl::saved_pr_view)
        .values((
            saved_pr_view_dsl::id.eq(broken_id.as_str()),
            saved_pr_view_dsl::name.eq(BROKEN_VIEW_NAME),
            saved_pr_view_dsl::validated_filter_json.eq(UNPARSEABLE_FILTER_JSON),
            saved_pr_view_dsl::sort_order.eq(BROKEN_VIEW_SORT_ORDER),
            saved_pr_view_dsl::updated_at.eq(BASE_TIMESTAMP),
        ))
        .execute(&mut connection)
        .expect("broken row written");
    assert_eq!(inserted, ONE_ROW);

    let loaded = store::load_saved_pr_views(&mut connection).expect("saved view listing");
    assert_eq!(loaded.views.len(), ONE_ROW);
    assert_eq!(loaded.views.first(), Some(&sound));
    assert_eq!(loaded.rejected.len(), ONE_ROW);
    assert_eq!(
        loaded.rejected.first().map(|failure| failure.id.as_str()),
        Some(broken_id.as_str())
    );
    assert!(store::find_saved_pr_view(&mut connection, &broken_id).is_err());
}

#[test]
fn a_repository_is_reachable_by_its_canonical_git_dir() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let record = repository();
    store::upsert_repository(&mut connection, &record).expect("repository written");

    assert_eq!(
        store::find_repository_by_canonical_git_dir(&mut connection, &record.canonical_git_dir)
            .expect("repository lookup"),
        Some(record)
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

// see NGG-344: the updated_at guard on RepositoryProviderLinkRecord.
#[test]
fn a_repository_provider_link_with_a_negative_updated_at_is_refused() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let local = repository();
    let remote = provider_repository();
    store::upsert_provider_account(&mut connection, &provider_account())
        .expect("provider account written");

    match store::persist_repository_provider_link(
        &mut connection,
        &local,
        &remote,
        NEGATIVE_LINK_TIMESTAMP,
    ) {
        Ok(accepted) => panic!("a negative link timestamp was accepted: {accepted:?}"),
        Err(Error::Validation { reason }) => {
            assert!(
                reason.contains(&NEGATIVE_LINK_TIMESTAMP.to_string()),
                "the refusal must name the rejected timestamp, got: {reason}"
            );
        }
        Err(other) => panic!("a negative link timestamp produced the wrong variant: {other:?}"),
    }

    assert_eq!(
        store::find_repository_provider_link_by_provider_repository(&mut connection, &remote.id)
            .expect("link lookup"),
        None,
        "a refused link must leave no row behind"
    );
    assert_eq!(
        store::find_repository(&mut connection, &local.id).expect("repository lookup"),
        None,
        "a refused link must roll back the repository written in the same transaction"
    );

    let accepted =
        store::persist_repository_provider_link(&mut connection, &local, &remote, BASE_TIMESTAMP)
            .expect("a non-negative link timestamp is accepted");
    assert!(
        matches!(accepted, RepositoryProviderLinkOutcome::Linked(_)),
        "the guard must reject only the negative timestamp, got {accepted:?}"
    );
}
