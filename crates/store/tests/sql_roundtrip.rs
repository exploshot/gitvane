use store::{ReviewDraftState, StoredProviderKind};

use crate::sql_support::{
    DRAFT_COMMENT_ID_SEED, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
    PULL_REQUEST_ID_SEED, REPOSITORY_ID_SEED, REVIEW_DRAFT_ID_SEED, SAVED_VIEW_ID_SEED,
    WORKTREE_ID_SEED, draft_comment, open_in, provider_account, provider_repository, pull_request,
    repository, review_draft, saved_pr_view, scratch, seed_chain, seeded_id, seeded_oid, worktree,
};

const SINGLE_ROW: usize = 1;
const TWO_ROWS: usize = 2;
const TWO_STORED_COMMENTS: i64 = 2;
const HEAD_SEED: &str = "aa";
const SECOND_COMMENT_SEED: &str = "29";

#[test]
fn a_repository_round_trips_by_identifier_and_by_git_dir() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let record = repository();

    store::upsert_repository(&mut connection, &record).expect("repository written");

    let listed = store::list_repositories(&mut connection).expect("repository listing");
    assert_eq!(listed.len(), SINGLE_ROW);
    assert_eq!(listed.first(), Some(&record));

    let found = store::find_repository(&mut connection, &seeded_id(REPOSITORY_ID_SEED))
        .expect("repository lookup");
    assert_eq!(found, Some(record.clone()));

    let by_git_dir =
        store::find_repository_by_canonical_git_dir(&mut connection, &record.canonical_git_dir)
            .expect("repository lookup by git dir");
    assert_eq!(by_git_dir, Some(record));
}

#[test]
fn a_worktree_round_trips_under_its_repository() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    store::upsert_repository(&mut connection, &repository()).expect("repository written");
    let record = worktree();

    store::upsert_worktree(&mut connection, &record).expect("worktree written");

    let listed = store::list_worktrees(&mut connection, &seeded_id(REPOSITORY_ID_SEED))
        .expect("worktree listing");
    assert_eq!(listed.len(), SINGLE_ROW);
    assert_eq!(listed.first(), Some(&record));
    assert_eq!(
        store::find_worktree(&mut connection, &seeded_id(WORKTREE_ID_SEED))
            .expect("worktree lookup"),
        Some(record)
    );
}

#[test]
fn a_provider_account_round_trips_by_identifier_and_natural_key() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let record = provider_account();

    store::upsert_provider_account(&mut connection, &record).expect("account written");

    let listed = store::list_provider_accounts(&mut connection).expect("account listing");
    assert_eq!(listed.len(), SINGLE_ROW);
    assert_eq!(
        store::find_provider_account(&mut connection, &seeded_id(PROVIDER_ACCOUNT_ID_SEED))
            .expect("account lookup"),
        Some(record.clone())
    );
    assert_eq!(
        store::find_provider_account_by_natural_key(
            &mut connection,
            StoredProviderKind::GitHub,
            &record.host,
            &record.origin,
            &record.remote_account_id,
        )
        .expect("account natural key lookup"),
        Some(record)
    );
}

#[test]
fn a_provider_repository_round_trips_under_its_account() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    store::upsert_provider_account(&mut connection, &provider_account()).expect("account written");
    let record = provider_repository();

    store::upsert_provider_repository(&mut connection, &record)
        .expect("provider repository written");

    let listed =
        store::list_provider_repositories(&mut connection, &seeded_id(PROVIDER_ACCOUNT_ID_SEED))
            .expect("provider repository listing");
    assert!(!listed.has_more, "a single row cannot overflow the page");
    assert_eq!(listed.repositories.len(), SINGLE_ROW);
    assert_eq!(
        store::find_provider_repository(&mut connection, &seeded_id(PROVIDER_REPOSITORY_ID_SEED))
            .expect("provider repository lookup"),
        Some(record)
    );
}

#[test]
fn a_pull_request_round_trips_under_its_provider_repository() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);

    let listed =
        store::list_pull_requests(&mut connection, &seeded_id(PROVIDER_REPOSITORY_ID_SEED))
            .expect("pull request listing");
    assert_eq!(listed.len(), SINGLE_ROW);
    assert_eq!(listed.first(), Some(&pull_request(&head)));
    assert_eq!(
        store::find_pull_request(&mut connection, &seeded_id(PULL_REQUEST_ID_SEED))
            .expect("pull request lookup"),
        Some(pull_request(&head))
    );
}

#[test]
fn a_review_draft_round_trips_with_its_comments() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HEAD_SEED);
    seed_chain(&mut connection, &head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    let comments =
        [draft_comment(DRAFT_COMMENT_ID_SEED, &head), draft_comment(SECOND_COMMENT_SEED, &head)];

    let written =
        store::save_review_draft(&mut connection, &draft, &comments).expect("draft written");
    assert_eq!(written, TWO_ROWS);

    assert_eq!(
        store::find_review_draft(&mut connection, &seeded_id(REVIEW_DRAFT_ID_SEED))
            .expect("draft lookup"),
        Some(draft.clone())
    );
    let by_pull_request =
        store::list_review_drafts_for_pull_request(&mut connection, &draft.pull_request_id)
            .expect("draft listing");
    assert_eq!(by_pull_request.len(), SINGLE_ROW);
    let by_state = store::list_review_drafts_by_state(&mut connection, ReviewDraftState::Drafting)
        .expect("draft listing by state");
    assert_eq!(by_state.len(), SINGLE_ROW);

    let stored = store::list_draft_comments(&mut connection, &draft.id).expect("comment listing");
    assert_eq!(stored.len(), TWO_ROWS);
    assert_eq!(
        store::count_draft_comments(&mut connection, &draft.id).expect("comment count"),
        TWO_STORED_COMMENTS
    );
}

#[test]
fn a_saved_pull_request_view_round_trips_through_validated_json() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let record = saved_pr_view(None);

    store::upsert_saved_pr_view(&mut connection, &record).expect("saved view written");

    let loaded = store::load_saved_pr_views(&mut connection).expect("saved view listing");
    assert!(loaded.rejected.is_empty());
    assert_eq!(loaded.views.len(), SINGLE_ROW);
    assert_eq!(loaded.views.first(), Some(&record));
    assert_eq!(
        store::find_saved_pr_view(&mut connection, &seeded_id(SAVED_VIEW_ID_SEED))
            .expect("saved view lookup"),
        Some(record)
    );
}
