use providers::contract::{
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::{
        InboxRepositoryRef, MAX_INBOX_CURSOR_BYTES, PullRequestInboxCursor, PullRequestInboxItem,
        PullRequestInboxPage,
    },
    sync::{FullDatabaseId, MAX_PULL_REQUESTS_PER_PAGE, PullRequestSyncItem, PullRequestSyncState},
    time::Timestamp,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::RateLimit;
use serde_json::json;
use shared_errors::Error;
use shared_types::{PrInboxBucket, PrInboxStateScope};

fn scope(account_id: &str) -> AccountScope {
    let api_origin = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web_origin = InstanceOrigin::parse("https://github.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api_origin, web_origin);
    AccountScope::new(instance, AccountId::new(account_id).unwrap())
}

fn item(number: u32) -> PullRequestInboxItem {
    PullRequestInboxItem {
        repository: InboxRepositoryRef::parse(1_296_269, "octocat/hello-world").unwrap(),
        item: PullRequestSyncItem {
            full_database_id: FullDatabaseId::parse(&json!(number)).unwrap(),
            number,
            title: format!("Title {number}"),
            state: PullRequestSyncState::Open,
            head_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            base_oid: None,
            author: None,
            review_decision: None,
            labels: Vec::new(),
            reviewers: None,
            updated_at: Timestamp::from_epoch_seconds(1_700_000_000).unwrap(),
            facts: Default::default(),

            display: Default::default(),
        },
        is_draft: false,
    }
}

fn is_validation(error: &Error) -> bool {
    matches!(error, Error::Validation { .. })
}

#[test]
fn repository_refs_reject_traversal_and_the_unassigned_id() {
    let rejected = [
        InboxRepositoryRef::parse(0, "octocat/hello-world"),
        InboxRepositoryRef::parse(1, "octocat/../etc"),
        InboxRepositoryRef::parse(1, "single"),
        InboxRepositoryRef::parse(1, "octocat/hello world"),
    ];
    const EXPECTED_REJECTED: usize = 4;
    assert_eq!(rejected.len(), EXPECTED_REJECTED);
    let failures =
        rejected.iter().filter(|result| matches!(result, Err(Error::Validation { .. }))).count();
    assert_eq!(failures, EXPECTED_REJECTED);

    let accepted = InboxRepositoryRef::parse(42, "group/sub/project").unwrap();
    assert_eq!(accepted.remote_id().as_str(), "42");
    assert_eq!(accepted.locator().full_path(), "group/sub/project");
}

#[test]
fn cursors_are_bounded_visible_ascii() {
    let account = scope("octocat");
    let rejected = [
        String::new(),
        "a".repeat(MAX_INBOX_CURSOR_BYTES + 1),
        "has space".to_string(),
        "line\nbreak".to_string(),
        "caf\u{e9}".to_string(),
    ];
    const EXPECTED_REJECTED: usize = 5;
    assert_eq!(rejected.len(), EXPECTED_REJECTED);
    let failures = rejected
        .iter()
        .filter(|raw| {
            PullRequestInboxCursor::next(
                &account,
                PrInboxBucket::Authored,
                PrInboxStateScope::Open,
                raw,
            )
            .is_err_and(|error| is_validation(&error))
        })
        .count();
    assert_eq!(failures, EXPECTED_REJECTED);

    let boundary = "a".repeat(MAX_INBOX_CURSOR_BYTES);
    let cursor = PullRequestInboxCursor::next(
        &account,
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
        &boundary,
    )
    .unwrap();
    assert_eq!(cursor.checkpoint(), Some(boundary.as_str()));
    assert_eq!(
        PullRequestInboxCursor::first(&account, PrInboxBucket::Authored, PrInboxStateScope::Open)
            .checkpoint(),
        None
    );
}

#[test]
fn a_cursor_is_bound_to_its_scope_and_bucket() {
    let owner = scope("octocat");
    let other = scope("hubot");
    let cursor = PullRequestInboxCursor::next(
        &owner,
        PrInboxBucket::ReviewRequested,
        PrInboxStateScope::Open,
        "Y3Vyc29yOjEw",
    )
    .unwrap();
    assert_eq!(cursor.bucket(), PrInboxBucket::ReviewRequested);
    assert!(cursor.verify(&owner, PrInboxBucket::ReviewRequested, PrInboxStateScope::Open).is_ok());
    assert!(
        cursor
            .verify(&other, PrInboxBucket::ReviewRequested, PrInboxStateScope::Open)
            .is_err_and(|e| is_validation(&e))
    );
    assert!(
        cursor
            .verify(&owner, PrInboxBucket::Authored, PrInboxStateScope::Open)
            .is_err_and(|e| is_validation(&e))
    );
}

#[test]
fn a_page_over_the_item_bound_is_refused() {
    let full: Vec<_> = (1..=MAX_PULL_REQUESTS_PER_PAGE as u32).map(item).collect();
    assert_eq!(full.len(), MAX_PULL_REQUESTS_PER_PAGE);
    let page = PullRequestInboxPage::new(full.clone(), None, RateLimit::default()).unwrap();
    assert_eq!(page.items().len(), MAX_PULL_REQUESTS_PER_PAGE);
    assert!(page.next().is_none());

    let mut oversized = full;
    oversized.push(item(MAX_PULL_REQUESTS_PER_PAGE as u32 + 1));
    assert_eq!(oversized.len(), MAX_PULL_REQUESTS_PER_PAGE + 1);
    let refused = PullRequestInboxPage::new(oversized, None, RateLimit::default());
    assert!(refused.is_err_and(|error| is_validation(&error)));
}
