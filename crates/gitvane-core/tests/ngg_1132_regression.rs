use std::sync::Arc;

use gitvane_core::provider_commands::{
    ProviderCommandConnection, ProviderCommandSource, ProviderFuture, get_provider_review_impl,
    load_provider_review_page_impl, map_provider_repository_impl,
};
use gitvane_core::pull_request_sync::{PARTIAL_SYNC_STALL_BOUND_SECONDS, partial_sync_in_progress};
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{
    BranchAnchor, ChangeRequest, ChangeRequestState, RepositoryPermissions, RepositorySummary,
};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryIdentity, RepositoryLocator,
};
use providers::contract::time::Timestamp;
use providers::token_scope::TokenWriteAccess;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{Page, PageCursor};
use shared_errors::Error;
use shared_types::provider::{
    ProviderCheckPage, ProviderCommentPage, ProviderFilePage, ProviderIssue, ProviderRepository,
    ProviderReviewReceipt, ProviderReviewSection,
};

const REQUESTED_NUMBER: u64 = 17;
const RETURNED_NUMBER: u64 = 18;
const TEST_TIMESTAMP: i64 = 1_700_000_000;
const UNAVAILABLE: &str = "unused provider operation";
const REQUESTED_REPOSITORY: &str = "example/project";
const RETURNED_REPOSITORY: &str = "other/project";
const REQUESTED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEXT_CURSOR: &str = "https://api.github.com/page?cursor=next";

fn unavailable<'a, T>() -> ProviderFuture<'a, T> {
    Box::pin(async { Err(Error::Validation { reason: UNAVAILABLE.to_string() }) })
}

#[test]
fn partial_sync_clock_rollback_is_not_in_progress() {
    assert!(partial_sync_in_progress(
        TEST_TIMESTAMP,
        TEST_TIMESTAMP + PARTIAL_SYNC_STALL_BOUND_SECONDS
    ));
    assert!(!partial_sync_in_progress(TEST_TIMESTAMP, TEST_TIMESTAMP - 1));
    assert!(!partial_sync_in_progress(
        TEST_TIMESTAMP,
        TEST_TIMESTAMP + PARTIAL_SYNC_STALL_BOUND_SECONDS + 1
    ));
}

#[tokio::test]
async fn provider_review_detail_rejects_a_different_request_number() {
    let scope = AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        ),
        AccountId::new("fixture").unwrap(),
    );
    let source = FakeSource {
        connection: Arc::new(FakeConnection { scope, repository_path: REQUESTED_REPOSITORY }),
    };
    let repository = ProviderRepository {
        connection_id: source.connection.scope().id(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };

    let result = get_provider_review_impl(&source, repository, REQUESTED_NUMBER).await;
    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == "Pull request detail number is invalid"
    ));
}

#[tokio::test]
async fn provider_review_read_rejects_a_repository_changed_by_the_account() {
    let scope = test_scope();
    let source = FakeSource {
        connection: Arc::new(FakeConnection { scope, repository_path: RETURNED_REPOSITORY }),
    };
    let repository = ProviderRepository {
        connection_id: source.connection.scope().id(),
        remote_id: "42".to_string(),
        full_path: REQUESTED_REPOSITORY.to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };
    let result = get_provider_review_impl(&source, repository, REQUESTED_NUMBER).await;
    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == "Provider review repository identity changed"
    ));
}

#[tokio::test]
async fn provider_repository_lookup_rejects_a_different_repository_path() {
    let scope = test_scope();
    let source = FakeSource {
        connection: Arc::new(FakeConnection { scope, repository_path: RETURNED_REPOSITORY }),
    };
    let result = map_provider_repository_impl(
        &source,
        source.connection.scope().id(),
        REQUESTED_REPOSITORY.to_string(),
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == "Provider returned a different repository"
    ));
}

#[tokio::test]
async fn review_pagination_rejects_a_different_request_number_with_the_same_head() {
    let scope = test_scope();
    let source = FakeSource {
        connection: Arc::new(FakeConnection { scope, repository_path: REQUESTED_REPOSITORY }),
    };
    let repository = ProviderRepository {
        connection_id: source.connection.scope().id(),
        remote_id: "42".to_string(),
        full_path: REQUESTED_REPOSITORY.to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };
    let result = load_provider_review_page_impl(
        &source,
        repository,
        REQUESTED_NUMBER,
        REQUESTED_HEAD.to_string(),
        ProviderReviewSection::Checks,
        NEXT_CURSOR.to_string(),
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == "Pull request page number is invalid"
    ));
}

fn test_scope() -> AccountScope {
    AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        ),
        AccountId::new("fixture").unwrap(),
    )
}

struct FakeConnection {
    scope: AccountScope,
    repository_path: &'static str,
}

impl FakeConnection {
    fn request(&self) -> ChangeRequest {
        let timestamp = Timestamp::from_epoch_seconds(TEST_TIMESTAMP).unwrap();
        ChangeRequest {
            id: "request-18".to_string(),
            number: RETURNED_NUMBER,
            title: "mismatched request".to_string(),
            body: String::new(),
            state: ChangeRequestState::Open,
            draft: false,
            author: "fixture".to_string(),
            source: BranchAnchor {
                repository_id: Some(RemoteRepositoryId::new("42").unwrap()),
                full_path: None,
                ref_name: "feature".to_string(),
                commit_oid: None,
            },
            target: BranchAnchor {
                repository_id: Some(RemoteRepositoryId::new("42").unwrap()),
                full_path: None,
                ref_name: "main".to_string(),
                commit_oid: None,
            },
            from_fork: false,
            head_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            base_oid: None,
            changed_files: None,
            web_url: "https://github.com/example/project/pull/18".to_string(),
            created_at: timestamp.clone(),
            updated_at: timestamp,
            native_stack: None,
        }
    }
}

impl ProviderCommandConnection for FakeConnection {
    fn scope(&self) -> &AccountScope {
        &self.scope
    }

    fn can_review(&self) -> bool {
        false
    }

    fn token_write_access<'a>(&'a self) -> ProviderFuture<'a, TokenWriteAccess> {
        Box::pin(async { Ok(TokenWriteAccess::Granted) })
    }

    fn repository<'a>(
        &'a self,
        _locator: &'a RepositoryLocator,
    ) -> ProviderFuture<'a, providers::contract::dto::RepositorySummary> {
        Box::pin(async move {
            Ok(RepositorySummary {
                remote_id: RemoteRepositoryId::new("42")?,
                full_path: self.repository_path.to_string(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: "https://github.com/other/project".to_string(),
            })
        })
    }

    fn issues<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _cursor: PageCursor,
        _state: shared_types::provider::ProviderIssueState,
    ) -> ProviderFuture<'a, Page<ProviderIssue>> {
        unavailable()
    }

    fn issue<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, ProviderIssue> {
        unavailable()
    }

    fn request<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, ChangeRequest> {
        Box::pin(async move { Ok(self.request()) })
    }

    fn files<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
        _cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderFilePage> {
        unavailable()
    }

    fn comments<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
        _cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderCommentPage> {
        unavailable()
    }

    fn checks<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _request: &'a ChangeRequest,
        _cursor: PageCursor,
        _statuses: bool,
    ) -> ProviderFuture<'a, ProviderCheckPage> {
        Box::pin(async { Ok(ProviderCheckPage { items: Vec::new(), next_cursor: None }) })
    }

    fn approvals<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<()>> {
        unavailable()
    }

    fn job_log<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _check_id: &'a str,
        _search_query: Option<&'a str>,
    ) -> ProviderFuture<'a, providers::contract::dto::JobLog> {
        unavailable()
    }
}

struct FakeSource {
    connection: Arc<FakeConnection>,
}

impl ProviderCommandSource for FakeSource {
    fn connection<'a>(
        &'a self,
        _id: &'a str,
    ) -> ProviderFuture<'a, Arc<dyn ProviderCommandConnection>> {
        Box::pin(async move {
            let connection: Arc<dyn ProviderCommandConnection> = self.connection.clone();
            Ok(connection)
        })
    }

    fn registered_account_id<'a>(
        &'a self,
        _connection_id: &'a str,
    ) -> ProviderFuture<'a, store::RecordId> {
        unavailable()
    }

    fn cached_repository_path(
        &self,
        _account_id: store::RecordId,
        _remote_id: String,
    ) -> ProviderFuture<'_, String> {
        unavailable()
    }

    fn require_registered_account<'a>(
        &'a self,
        _connection_id: &'a str,
        _account_id: &'a store::RecordId,
    ) -> ProviderFuture<'a, ()> {
        unavailable()
    }

    fn submit_review(
        &self,
        _repository: ProviderRepository,
        _number: u64,
        _expected_head: String,
        _verdict: providers::contract::dto::ReviewVerdict,
        _body: String,
    ) -> ProviderFuture<'_, ProviderReviewReceipt> {
        unavailable()
    }
}
