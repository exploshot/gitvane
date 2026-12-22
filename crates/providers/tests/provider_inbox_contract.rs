use providers::contract::{
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::{InboxRepositoryRef, PullRequestInboxCursor},
};
use providers::transport::origin::InstanceOrigin;
use shared_errors::Error;
use shared_types::{PrInboxBucket, PrInboxStateScope};

fn scope(account_id: &str) -> AccountScope {
    let api_origin = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web_origin = InstanceOrigin::parse("https://github.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api_origin, web_origin);
    AccountScope::new(instance, AccountId::new(account_id).unwrap())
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
