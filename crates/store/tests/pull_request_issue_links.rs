use crate::sql_support::{open_store, scratch};
use shared_types::pull_request_issue_links::PullRequestIssueScope;

const FIRST_KEY: &str = "PROJ-1";
const SECOND_KEY: &str = "PROJ-2";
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
