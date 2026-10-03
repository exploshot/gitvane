use diesel::prelude::*;
use shared_errors::Error;
use store::{
    LocalDirectoryPath, PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_PER_HOST_LIMIT,
    RECORD_ID_LENGTH, REPOSITORY_LIST_LIMIT, REVIEW_DRAFT_LIST_LIMIT, RecordId, ReviewDraftState,
    WORKTREE_LIST_LIMIT,
};

use crate::sql_support::{
    open_in, provider_account, repository, review_draft, scratch, seed_chain, seeded_oid, worktree,
};

const DRAFT_HEAD_SEED: &str = "ab";

fn record_id(index: i64) -> RecordId {
    RecordId::parse(&format!("{index:0width$x}", width = RECORD_ID_LENGTH)).expect("record id")
}

fn assert_limit_error<T>(result: shared_errors::Result<Vec<T>>, operation: &str, limit: i64) {
    assert!(matches!(
        result,
        Err(Error::Store { operation: actual, detail, .. })
            if actual == operation && detail == format!("list exceeds {limit} records")
    ));
}

#[test]
fn repository_list_reports_the_first_record_beyond_its_limit() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut record = repository();

    for index in 0..REPOSITORY_LIST_LIMIT {
        record.id = record_id(index);
        record.canonical_git_dir =
            LocalDirectoryPath::parse(&format!("/workspace/repo-{index}/.git"))
                .expect("git directory");
        store::upsert_repository(&mut connection, &record).expect("repository written");
    }
    assert_eq!(
        store::list_repositories(&mut connection).expect("full repository list").len(),
        usize::try_from(REPOSITORY_LIST_LIMIT).expect("repository limit")
    );

    record.id = record_id(REPOSITORY_LIST_LIMIT);
    record.canonical_git_dir =
        LocalDirectoryPath::parse("/workspace/overflow/.git").expect("overflow git directory");
    store::upsert_repository(&mut connection, &record).expect("overflow repository written");
    assert_eq!(
        store::find_repository(&mut connection, &record.id).expect("repository found"),
        Some(record)
    );
    assert_limit_error(
        store::list_repositories(&mut connection),
        "repository_list",
        REPOSITORY_LIST_LIMIT,
    );
}

#[test]
fn worktree_list_reports_the_first_record_beyond_its_limit() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let repository = repository();
    store::upsert_repository(&mut connection, &repository).expect("repository written");
    let mut record = worktree();

    for index in 0..WORKTREE_LIST_LIMIT {
        record.id = record_id(index);
        record.last_known_path = LocalDirectoryPath::parse(&format!("/workspace/worktree-{index}"))
            .expect("worktree path");
        store::upsert_worktree(&mut connection, &record).expect("worktree written");
    }
    assert_eq!(
        store::list_worktrees(&mut connection, &repository.id).expect("full worktree list").len(),
        usize::try_from(WORKTREE_LIST_LIMIT).expect("worktree limit")
    );

    record.id = record_id(WORKTREE_LIST_LIMIT);
    record.last_known_path =
        LocalDirectoryPath::parse("/workspace/overflow").expect("overflow worktree path");
    store::upsert_worktree(&mut connection, &record).expect("overflow worktree written");
    assert_eq!(
        store::find_worktree(&mut connection, &record.id).expect("worktree found"),
        Some(record)
    );
    assert_limit_error(
        store::list_worktrees(&mut connection, &repository.id),
        "worktree_list",
        WORKTREE_LIST_LIMIT,
    );
}

#[test]
fn provider_account_lists_report_the_first_record_beyond_their_limits() {
    use store::sql_schema::provider_account::dsl;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut record = provider_account();
    assert_eq!(PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_PER_HOST_LIMIT);

    for index in 0..PROVIDER_ACCOUNT_LIST_LIMIT {
        record.id = record_id(index);
        record.remote_account_id = format!("remote-{index}");
        store::upsert_provider_account(&mut connection, &record).expect("account written");
    }
    assert_eq!(
        store::list_provider_accounts(&mut connection).expect("full account list").len(),
        usize::try_from(PROVIDER_ACCOUNT_LIST_LIMIT).expect("account limit")
    );
    assert_eq!(
        store::find_provider_accounts_by_host(&mut connection, &record.host)
            .expect("full host account list")
            .len(),
        usize::try_from(PROVIDER_ACCOUNT_PER_HOST_LIMIT).expect("host account limit")
    );

    record.id = record_id(PROVIDER_ACCOUNT_LIST_LIMIT);
    record.remote_account_id = "overflow".to_string();
    let error = store::upsert_provider_account(&mut connection, &record)
        .expect_err("public upsert refuses the overflow account");
    assert!(matches!(
        error,
        Error::Store {
            operation: "provider_account_upsert",
            table,
            detail,
        } if table == store::PROVIDER_ACCOUNT_TABLE
            && detail == "provider account count exceeds configured limit"
    ));
    let legacy = record.clone();
    diesel::insert_into(dsl::provider_account)
        .values((
            dsl::id.eq(legacy.id),
            dsl::provider_kind.eq(legacy.provider_kind),
            dsl::deployment.eq(legacy.deployment),
            dsl::host.eq(legacy.host),
            dsl::origin.eq(legacy.origin),
            dsl::remote_account_id.eq(legacy.remote_account_id),
            dsl::credential_reference.eq(legacy.credential_reference),
            dsl::login.eq(legacy.login),
        ))
        .execute(&mut connection)
        .expect("legacy overflow account inserted");
    assert_eq!(
        store::find_provider_account(&mut connection, &record.id).expect("account found"),
        Some(record.clone())
    );
    assert_limit_error(
        store::list_provider_accounts(&mut connection),
        "provider_account_list",
        PROVIDER_ACCOUNT_LIST_LIMIT,
    );
    assert_limit_error(
        store::find_provider_accounts_by_host(&mut connection, &record.host),
        "provider_account_find",
        PROVIDER_ACCOUNT_PER_HOST_LIMIT,
    );
}

#[test]
fn review_draft_lists_report_the_first_record_beyond_their_limit() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(DRAFT_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let mut record = review_draft(&head, ReviewDraftState::Drafting);
    let mut inserted = 0usize;

    for index in 0..REVIEW_DRAFT_LIST_LIMIT {
        record.id = record_id(index);
        store::save_review_draft(&mut connection, &record, &[]).expect("draft written");
        inserted += 1;
    }
    assert!(inserted > 0);
    assert_eq!(inserted, usize::try_from(REVIEW_DRAFT_LIST_LIMIT).expect("draft limit"));
    assert_eq!(
        store::list_review_drafts_for_pull_request(&mut connection, &record.pull_request_id)
            .expect("full pull request draft list")
            .len(),
        inserted
    );
    assert_eq!(
        store::list_review_drafts_by_state(&mut connection, ReviewDraftState::Drafting)
            .expect("full state draft list")
            .len(),
        inserted
    );

    record.id = record_id(REVIEW_DRAFT_LIST_LIMIT);
    store::save_review_draft(&mut connection, &record, &[]).expect("overflow draft written");
    assert_eq!(
        store::find_review_draft(&mut connection, &record.id).expect("draft found"),
        Some(record.clone())
    );
    assert_limit_error(
        store::list_review_drafts_for_pull_request(&mut connection, &record.pull_request_id),
        "review_draft_list",
        REVIEW_DRAFT_LIST_LIMIT,
    );
    assert_limit_error(
        store::list_review_drafts_by_state(&mut connection, ReviewDraftState::Drafting),
        "review_draft_list",
        REVIEW_DRAFT_LIST_LIMIT,
    );
}
