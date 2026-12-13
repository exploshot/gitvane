use shared_types::pull_request_issue_links::PullRequestIssueScope;

use crate::sql_support::{open_store, scratch};

const FIRST_KEY: &str = "NGG-1";
const SECOND_KEY: &str = "NGG-2";
const EXPECTED_AFTER_UNLINK: usize = 1;

fn scope(number: u64) -> PullRequestIssueScope {
    PullRequestIssueScope {
        provider_account_id: "account".to_owned(),
        remote_id: "repository".to_owned(),
        number,
    }
}

#[tokio::test]
async fn link_is_idempotent_scoped_and_removed_by_unlink() {
    let directory = scratch();
    let links = open_store(directory.path());
    links.set_pull_request_issue(scope(1), SECOND_KEY.to_owned(), true).await.expect("link second");
    links.set_pull_request_issue(scope(1), FIRST_KEY.to_owned(), true).await.expect("link first");
    let repeated =
        links.set_pull_request_issue(scope(1), FIRST_KEY.to_owned(), true).await.expect("relink");
    assert_eq!(repeated, vec![FIRST_KEY.to_owned(), SECOND_KEY.to_owned()]);
    assert!(links.list_pull_request_issues(scope(2)).await.expect("other pull request").is_empty());
    let remaining =
        links.set_pull_request_issue(scope(1), FIRST_KEY.to_owned(), false).await.expect("unlink");
    assert_eq!(remaining.len(), EXPECTED_AFTER_UNLINK);
    assert_eq!(remaining, vec![SECOND_KEY.to_owned()]);
}

#[tokio::test]
async fn reverse_links_group_pull_requests_within_one_account_and_repository() {
    let directory = scratch();
    let links = open_store(directory.path());
    let other_account = PullRequestIssueScope { provider_account_id: "other".into(), ..scope(3) };
    let other_repo = PullRequestIssueScope { remote_id: "repository-fork".into(), ..scope(4) };
    for pr in [scope(2), scope(1), other_account, other_repo] {
        links.set_pull_request_issue(pr, FIRST_KEY.into(), true).await.unwrap();
    }
    links.set_pull_request_issue(scope(2), SECOND_KEY.into(), true).await.unwrap();
    let repo = scope(1);
    let grouped =
        links.repository_issue_links(repo.provider_account_id, repo.remote_id).await.unwrap();
    assert_eq!(grouped.len(), 2);
    assert_eq!(grouped[FIRST_KEY], vec![1, 2]);
    assert_eq!(grouped[SECOND_KEY], vec![2]);
}
