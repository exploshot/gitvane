mod sql_support;

use shared_errors::Error;
use store::{
    LocalDirectoryPath, RecordId, PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_PER_HOST_LIMIT,
    RECORD_ID_LENGTH, REPOSITORY_LIST_LIMIT, WORKTREE_LIST_LIMIT,
};

use crate::sql_support::{open_in, provider_account, repository, scratch, worktree};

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
    store::upsert_provider_account(&mut connection, &record).expect("overflow account written");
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
