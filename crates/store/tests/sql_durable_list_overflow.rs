use shared_errors::Error;
use store::{
    LocalDirectoryPath, PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_PER_HOST_LIMIT,
    RECORD_ID_LENGTH, REPOSITORY_LIST_LIMIT, REVIEW_DRAFT_LIST_LIMIT, RecordId, ReviewDraftState,
    WORKTREE_LIST_LIMIT,
};

use crate::sql_support::{
    open_store, provider_account, repository, review_draft, scratch, seed_chain, seeded_oid,
    worktree,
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

#[tokio::test]
async fn repository_list_reports_the_first_record_beyond_its_limit() {
    let directory = scratch();
    let store = open_store(directory.path());
    let mut record = repository();

    for index in 0..REPOSITORY_LIST_LIMIT {
        record.id = record_id(index);
        record.canonical_git_dir =
            LocalDirectoryPath::parse(&format!("/workspace/repo-{index}/.git"))
                .expect("git directory");
        store.upsert_repository(record.clone()).await.expect("repository written");
    }
    assert_eq!(
        store.list_repositories().await.expect("full repository list").len(),
        usize::try_from(REPOSITORY_LIST_LIMIT).expect("repository limit")
    );

    record.id = record_id(REPOSITORY_LIST_LIMIT);
    record.canonical_git_dir =
        LocalDirectoryPath::parse("/workspace/overflow/.git").expect("overflow git directory");
    store.upsert_repository(record.clone()).await.expect("overflow repository written");
    assert_eq!(
        store.find_repository(record.id.clone()).await.expect("repository found"),
        Some(record)
    );
    assert_limit_error(store.list_repositories().await, "repository_list", REPOSITORY_LIST_LIMIT);
}

#[tokio::test]
async fn worktree_list_reports_the_first_record_beyond_its_limit() {
    let directory = scratch();
    let store = open_store(directory.path());
    let repository = repository();
    store.upsert_repository(repository.clone()).await.expect("repository written");
    let mut record = worktree();

    for index in 0..WORKTREE_LIST_LIMIT {
        record.id = record_id(index);
        record.last_known_path = LocalDirectoryPath::parse(&format!("/workspace/worktree-{index}"))
            .expect("worktree path");
        store.upsert_worktree(record.clone()).await.expect("worktree written");
    }
    assert_eq!(
        store.list_worktrees(repository.id.clone()).await.expect("full worktree list").len(),
        usize::try_from(WORKTREE_LIST_LIMIT).expect("worktree limit")
    );

    record.id = record_id(WORKTREE_LIST_LIMIT);
    record.last_known_path =
        LocalDirectoryPath::parse("/workspace/overflow").expect("overflow worktree path");
    store.upsert_worktree(record.clone()).await.expect("overflow worktree written");
    assert_eq!(store.find_worktree(record.id.clone()).await.expect("worktree found"), Some(record));
    assert_limit_error(
        store.list_worktrees(repository.id.clone()).await,
        "worktree_list",
        WORKTREE_LIST_LIMIT,
    );
}

#[tokio::test]
async fn provider_account_upsert_refuses_the_first_record_beyond_the_limit() {
    let directory = scratch();
    let store = open_store(directory.path());
    let mut record = provider_account();
    assert_eq!(PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_PER_HOST_LIMIT);

    for index in 0..PROVIDER_ACCOUNT_LIST_LIMIT {
        record.id = record_id(index);
        record.remote_account_id = format!("remote-{index}");
        store.upsert_provider_account(record.clone()).await.expect("account written");
    }
    assert_eq!(
        store.list_provider_accounts().await.expect("full account list").len(),
        usize::try_from(PROVIDER_ACCOUNT_LIST_LIMIT).expect("account limit")
    );
    assert_eq!(
        store
            .find_provider_accounts_by_host(record.host.clone())
            .await
            .expect("full host account list")
            .len(),
        usize::try_from(PROVIDER_ACCOUNT_PER_HOST_LIMIT).expect("host account limit")
    );

    record.id = record_id(PROVIDER_ACCOUNT_LIST_LIMIT);
    record.remote_account_id = "overflow".to_string();
    let error = store
        .upsert_provider_account(record.clone())
        .await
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
}

#[tokio::test]
async fn review_draft_lists_report_the_first_record_beyond_their_limit() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(DRAFT_HEAD_SEED);
    seed_chain(&store, &head).await;
    let mut record = review_draft(&head, ReviewDraftState::Drafting);
    let mut inserted = 0usize;

    for index in 0..REVIEW_DRAFT_LIST_LIMIT {
        record.id = record_id(index);
        store.save_review_draft(record.clone(), Vec::new()).await.expect("draft written");
        inserted += 1;
    }
    assert!(inserted > 0);
    assert_eq!(inserted, usize::try_from(REVIEW_DRAFT_LIST_LIMIT).expect("draft limit"));
    assert_eq!(
        store
            .list_review_drafts_for_pull_request(record.pull_request_id.clone())
            .await
            .expect("full pull request draft list")
            .len(),
        inserted
    );
    assert_eq!(
        store
            .list_review_drafts_by_state(ReviewDraftState::Drafting)
            .await
            .expect("full state draft list")
            .len(),
        inserted
    );

    record.id = record_id(REVIEW_DRAFT_LIST_LIMIT);
    store.save_review_draft(record.clone(), Vec::new()).await.expect("overflow draft written");
    assert_eq!(
        store.find_review_draft(record.id.clone()).await.expect("draft found"),
        Some(record.clone())
    );
    assert_limit_error(
        store.list_review_drafts_for_pull_request(record.pull_request_id.clone()).await,
        "review_draft_list",
        REVIEW_DRAFT_LIST_LIMIT,
    );
    assert_limit_error(
        store.list_review_drafts_by_state(ReviewDraftState::Drafting).await,
        "review_draft_list",
        REVIEW_DRAFT_LIST_LIMIT,
    );
}
