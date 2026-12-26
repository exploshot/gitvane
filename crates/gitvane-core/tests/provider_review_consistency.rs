use gitvane_core::provider_commands::{
    LinkedRepositoryRequest, ProviderCommandConnection, ProviderCommandSource, ProviderFuture,
    RENAMED_REPOSITORY_STATUS_CODES, ReferenceCheckSelection, collect_reference_check_pages,
    get_provider_review_impl, load_provider_review_page_impl, map_linked_provider_repository_impl,
    resolve_repository_by_path_or_remote_id,
};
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
use shared_types::PrReviewDecision;
use shared_types::provider::{
    ProviderCheck, ProviderCheckPage, ProviderCommentPage, ProviderFilePage, ProviderIssue,
    ProviderPullRequestAction, ProviderPullRequestActionReceipt, ProviderRepository,
    ProviderReviewReceipt, ProviderReviewSection,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use store::{RecordId, open_app_sql_store};
use tempfile::TempDir;

const REQUESTED_NUMBER: u64 = 17;
const RETURNED_NUMBER: u64 = 18;
const TEST_TIMESTAMP: i64 = 1_700_000_000;
const UNAVAILABLE: &str = "unused provider operation";
const REQUESTED_REPOSITORY: &str = "example/project";
const RETURNED_REPOSITORY: &str = "other/project";
const REQUESTED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEXT_CURSOR: &str = "https://api.github.com/page?cursor=next";
const GITHUB_PROVIDER_NAME: &str = "github";
const TEST_REMOTE_ACCOUNT_ID: &str = "fixture";
const REPOSITORY_UNAVAILABLE: &str = "repository unavailable";
const NOT_FOUND_STATUS_CODE: u16 = 404;
const REFERENCE_CHECK_ID: &str = "reference-check";
const REFERENCE_STATUS_ID: &str = "reference-status";
const FIRST_PAGE_CHECK_ID: &str = "first-page-check";
const SECOND_PAGE_CHECK_ID: &str = "second-page-check";

fn check(id: &str) -> ProviderCheck {
    ProviderCheck {
        id: id.to_owned(),
        name: id.to_owned(),
        workflow: None,
        job_id: None,
        status: "completed".to_owned(),
        conclusion: Some("success".to_owned()),
        head_oid: REQUESTED_HEAD.to_owned(),
        web_url: None,
        started_at: None,
        completed_at: None,
        run_id: None,
        run_number: None,
        attempt: None,
        failure_excerpt: None,
        superseded: false,
    }
}

#[tokio::test]
async fn gitlab_reference_checks_use_the_current_pipeline_after_a_rerun() {
    let mut calls = 0;
    let page = collect_reference_check_pages(
        |cursor| {
            calls += 1;
            let index = calls;
            async move {
                match (index, cursor) {
                    (1, PageCursor::First) => Ok(ProviderCheckPage {
                        items: vec![ProviderCheck {
                            conclusion: Some("failure".to_owned()),
                            ..check("12")
                        }],
                        next_cursor: Some(NEXT_CURSOR.to_owned()),
                        diagnostics: Vec::new(),
                    }),
                    (2, PageCursor::Next(_)) => Ok(ProviderCheckPage {
                        items: vec![check("13")],
                        next_cursor: None,
                        diagnostics: Vec::new(),
                    }),
                    _ => panic!("unexpected check page"),
                }
            }
        },
        ReferenceCheckSelection::CurrentPipeline,
    )
    .await
    .unwrap();
    assert_eq!(calls, 2);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, "13");
    assert_eq!(page.items[0].conclusion.as_deref(), Some("success"));
    assert!(page.next_cursor.is_none());
}

fn unavailable<'a, T>() -> ProviderFuture<'a, T> {
    Box::pin(async { Err(Error::Validation { reason: UNAVAILABLE.to_string() }) })
}

#[tokio::test]
async fn provider_review_read_rejects_a_repository_changed_by_the_account() {
    let scope = test_scope();
    let source = FakeSource {
        connection: Arc::new(FakeConnection {
            scope,
            repository_identity: Some((RETURNED_REPOSITORY, CACHED_REMOTE_ID)),
            repository_calls: AtomicUsize::new(0),
            review_allowed: false,
            token_access: TokenWriteAccess::Granted,
            request_number: RETURNED_NUMBER,
            stall_status: false,
            paged_checks: false,
        }),
        registered_account: None,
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
async fn review_pagination_rejects_a_different_request_number_with_the_same_head() {
    let scope = test_scope();
    let source = FakeSource {
        connection: Arc::new(FakeConnection {
            scope,
            repository_identity: Some((REQUESTED_REPOSITORY, CACHED_REMOTE_ID)),
            repository_calls: AtomicUsize::new(0),
            review_allowed: false,
            token_access: TokenWriteAccess::Granted,
            request_number: RETURNED_NUMBER,
            stall_status: false,
            paged_checks: false,
        }),
        registered_account: None,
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

const CACHED_REMOTE_ID: &str = "42";
const OTHER_REMOTE_ID: &str = "43";
const STALE_PATH: &str = "example/old-name";
const CURRENT_PATH: &str = "example/new-name";

fn summary_with(path: &str, remote_id: &str) -> RepositorySummary {
    RepositorySummary {
        remote_id: RemoteRepositoryId::new(remote_id).unwrap(),
        full_path: path.to_string(),
        default_branch: None,
        is_fork: false,
        upstream: None,
        upstream_full_path: None,
        permissions: RepositoryPermissions::default(),
        web_url: format!("https://gitlab.example/{path}"),
    }
}

fn summary_at(path: &str) -> RepositorySummary {
    summary_with(path, CACHED_REMOTE_ID)
}

fn path_miss(status_code: u16) -> Result<RepositorySummary, Error> {
    Err(Error::ProviderResponse {
        provider: "gitlab".to_string(),
        status_code,
        detail: "moved".to_string(),
    })
}

#[tokio::test]
async fn gitlab_path_miss_with_a_cached_remote_id_resolves_by_id_for_every_renamed_status() {
    let locator = RepositoryLocator::parse(STALE_PATH).unwrap();
    let lookups = AtomicUsize::new(0);
    for status_code in RENAMED_REPOSITORY_STATUS_CODES {
        let identified = resolve_repository_by_path_or_remote_id(
            ProviderKind::GitLab,
            path_miss(status_code),
            &locator,
            Some(CACHED_REMOTE_ID),
            |remote_id| {
                lookups.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(remote_id.as_str(), CACHED_REMOTE_ID);
                    Ok(summary_at(CURRENT_PATH))
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(identified.summary.full_path, CURRENT_PATH);
        let stale = identified.stale_remote_url.unwrap();
        assert_eq!(stale.remote_full_path, STALE_PATH);
        assert_eq!(stale.current_full_path, CURRENT_PATH);
    }
    assert!(!RENAMED_REPOSITORY_STATUS_CODES.is_empty());
    assert_eq!(lookups.load(Ordering::SeqCst), RENAMED_REPOSITORY_STATUS_CODES.len());
}

#[tokio::test]
async fn id_lookup_returning_a_different_project_surfaces_the_identity_change() {
    let locator = RepositoryLocator::parse(STALE_PATH).unwrap();
    let result = resolve_repository_by_path_or_remote_id(
        ProviderKind::GitLab,
        path_miss(404),
        &locator,
        Some(CACHED_REMOTE_ID),
        |_| async { Ok(summary_with(CURRENT_PATH, OTHER_REMOTE_ID)) },
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::ProviderRepositoryIdentityChanged { full_path }) if full_path == CURRENT_PATH
    ));
}

#[tokio::test]
async fn path_lookup_naming_another_project_than_the_cached_one_surfaces_the_identity_change() {
    let locator = RepositoryLocator::parse(CURRENT_PATH).unwrap();
    let result = resolve_repository_by_path_or_remote_id(
        ProviderKind::GitLab,
        Ok(summary_with(CURRENT_PATH, OTHER_REMOTE_ID)),
        &locator,
        Some(CACHED_REMOTE_ID),
        |_| async { Ok(summary_at(STALE_PATH)) },
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::ProviderRepositoryIdentityChanged { full_path }) if full_path == CURRENT_PATH
    ));
}

#[tokio::test]
async fn linked_mapping_rejects_an_account_that_does_not_belong_to_the_connection() {
    let root = TempDir::new().unwrap();
    let sql = open_app_sql_store(root.path()).unwrap();
    let registered = RecordId::generate().unwrap();
    let foreign = RecordId::generate().unwrap();
    let source = FakeSource {
        connection: Arc::new(FakeConnection {
            scope: test_scope(),
            repository_identity: Some((REQUESTED_REPOSITORY, CACHED_REMOTE_ID)),
            repository_calls: AtomicUsize::new(0),
            review_allowed: false,
            token_access: TokenWriteAccess::Granted,
            request_number: RETURNED_NUMBER,
            stall_status: false,
            paged_checks: false,
        }),
        registered_account: Some(registered.as_str().to_owned()),
    };
    let rejected = map_linked_provider_repository_impl(
        &source,
        &sql,
        LinkedRepositoryRequest {
            connection_id: source.connection.scope().id(),
            provider_account_id: foreign.as_str().to_owned(),
            full_path: REQUESTED_REPOSITORY.to_string(),
            linked_remote_id: None,
        },
    )
    .await;
    assert!(matches!(rejected, Err(Error::ProviderAccountNotConnected)));
    let accepted = map_linked_provider_repository_impl(
        &source,
        &sql,
        LinkedRepositoryRequest {
            connection_id: source.connection.scope().id(),
            provider_account_id: registered.as_str().to_owned(),
            full_path: REQUESTED_REPOSITORY.to_string(),
            linked_remote_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(accepted.repository.full_path, REQUESTED_REPOSITORY);
    assert_eq!(accepted.stale_remote_url, None);
}

fn test_scope() -> AccountScope {
    AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        ),
        AccountId::new(TEST_REMOTE_ACCOUNT_ID).unwrap(),
    )
}

struct FakeConnection {
    scope: AccountScope,
    repository_identity: Option<(&'static str, &'static str)>,
    repository_calls: AtomicUsize,
    review_allowed: bool,
    token_access: TokenWriteAccess,
    request_number: u64,
    stall_status: bool,
    paged_checks: bool,
}

impl FakeConnection {
    fn request(&self) -> ChangeRequest {
        let timestamp = Timestamp::from_epoch_seconds(TEST_TIMESTAMP).unwrap();
        ChangeRequest {
            id: "request-18".to_string(),
            number: self.request_number,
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
            maintainers_can_edit: None,
            head_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            base_oid: None,
            changed_files: None,
            commit_count: None,
            web_url: "https://github.com/example/project/pull/18".to_string(),
            created_at: timestamp.clone(),
            updated_at: timestamp,
            native_stack: None,
            display: Default::default(),
        }
    }
}

impl ProviderCommandConnection for FakeConnection {
    fn scope(&self) -> &AccountScope {
        &self.scope
    }

    fn can_review(&self) -> bool {
        self.review_allowed
    }

    fn token_write_access<'a>(&'a self) -> ProviderFuture<'a, TokenWriteAccess> {
        Box::pin(async { Ok(self.token_access) })
    }

    fn repository<'a>(
        &'a self,
        _locator: &'a RepositoryLocator,
    ) -> ProviderFuture<'a, providers::contract::dto::RepositorySummary> {
        Box::pin(async move {
            self.repository_calls.fetch_add(1, Ordering::SeqCst);
            let (path, remote_id) =
                self.repository_identity.ok_or_else(|| Error::ProviderResponse {
                    provider: GITHUB_PROVIDER_NAME.to_string(),
                    status_code: NOT_FOUND_STATUS_CODE,
                    detail: REPOSITORY_UNAVAILABLE.to_string(),
                })?;
            Ok(RepositorySummary {
                remote_id: RemoteRepositoryId::new(remote_id)?,
                full_path: path.to_string(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: "https://github.com/other/project".to_string(),
            })
        })
    }

    fn repository_by_remote_id<'a>(
        &'a self,
        _remote_id: &'a RemoteRepositoryId,
    ) -> ProviderFuture<'a, providers::contract::dto::RepositorySummary> {
        unavailable()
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

    fn reference_issue<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, Option<ProviderIssue>> {
        Box::pin(async { Ok(None) })
    }

    fn request<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, ChangeRequest> {
        Box::pin(async move { Ok(self.request()) })
    }

    fn review_decision<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, Option<PrReviewDecision>> {
        Box::pin(async { Ok(Some(PrReviewDecision::Approved)) })
    }

    fn pull_request_events<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<shared_types::provider::ProviderPullRequestTimeline>>
    {
        Box::pin(async {
            Ok(CapabilityOutcome::Available(shared_types::provider::ProviderPullRequestTimeline {
                commit_count: None,
                events: Vec::new(),
            }))
        })
    }

    fn files<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
        _cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderFilePage> {
        if self.stall_status {
            return Box::pin(async {
                Ok(ProviderFilePage { items: Vec::new(), next_cursor: None })
            });
        }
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
        cursor: PageCursor,
        statuses: bool,
    ) -> ProviderFuture<'a, ProviderCheckPage> {
        Box::pin(async move {
            if self.stall_status {
                std::future::pending::<()>().await;
            }
            if self.paged_checks {
                let (id, next_cursor) = match cursor {
                    PageCursor::First => (FIRST_PAGE_CHECK_ID, Some(NEXT_CURSOR.to_owned())),
                    _ => (SECOND_PAGE_CHECK_ID, None),
                };
                return Ok(ProviderCheckPage {
                    items: vec![check(id)],
                    next_cursor,
                    diagnostics: Vec::new(),
                });
            }
            let id = if statuses { REFERENCE_STATUS_ID } else { REFERENCE_CHECK_ID };
            Ok(ProviderCheckPage {
                items: vec![check(id)],
                next_cursor: None,
                diagnostics: Vec::new(),
            })
        })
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

    fn write_review_comment<'a>(
        &'a self,
        _write: gitvane_core::provider_adapter::ProviderCommentWrite,
    ) -> ProviderFuture<'a, shared_types::provider::ProviderReviewReceipt> {
        unavailable()
    }

    fn post_issue_comment<'a>(
        &'a self,
        _request: shared_types::provider::ProviderIssueCommentRequest,
    ) -> ProviderFuture<'a, shared_types::provider::ProviderIssueCommentOutcome> {
        unavailable()
    }
}

struct FakeSource {
    connection: Arc<FakeConnection>,
    registered_account: Option<String>,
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
        Box::pin(async move {
            let id = self.registered_account.as_ref().ok_or(Error::ProviderAccountNotConnected)?;
            RecordId::parse(id)
        })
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
        account_id: &'a store::RecordId,
    ) -> ProviderFuture<'a, ()> {
        let registered = self.registered_account.as_deref() == Some(account_id.as_str());
        Box::pin(async move {
            if registered { Ok(()) } else { Err(Error::ProviderAccountNotConnected) }
        })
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
    fn pull_request_action(
        &self,
        _repository: ProviderRepository,
        _number: u64,
        _expected_head: String,
        _action: ProviderPullRequestAction,
    ) -> ProviderFuture<'_, ProviderPullRequestActionReceipt> {
        unavailable()
    }
}
