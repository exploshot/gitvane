use gitvane_core::provider_adapter::gitlab_approval_decision;
use gitvane_core::provider_commands::{
    LinkedRepositoryRequest, ProviderCommandConnection, ProviderCommandSource, ProviderFuture,
    RENAMED_REPOSITORY_STATUS_CODES, ReferenceCheckSelection, collect_reference_check_pages,
    get_provider_reference_impl, get_provider_review_files_impl, get_provider_review_impl,
    get_provider_review_overview_impl, load_provider_review_page_impl,
    map_linked_provider_repository_impl, map_linked_repository,
    map_provider_repository_and_cache_impl, map_provider_repository_impl,
    resolve_repository_by_path_or_remote_id,
};
use gitvane_core::provider_service::PROVIDER_ACCOUNT_NOT_CONNECTED;
use gitvane_core::pull_request_sync::{PARTIAL_SYNC_STALL_BOUND_SECONDS, partial_sync_in_progress};
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{
    ApprovalState, BranchAnchor, ChangeRequest, ChangeRequestState, RepositoryPermissions,
    RepositorySummary,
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
    ProviderPullRequestAction, ProviderPullRequestActionReceipt, ProviderReferenceOutcome,
    ProviderRepository, ProviderReviewAction, ProviderReviewDiagnosticKind, ProviderReviewReceipt,
    ProviderReviewSection,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    StoredDeployment, StoredProviderKind, open_app_sql_store,
};
use tempfile::TempDir;

const REQUESTED_NUMBER: u64 = 17;
const RETURNED_NUMBER: u64 = 18;
const TEST_TIMESTAMP: i64 = 1_700_000_000;
const STALL_BOUND: std::time::Duration = std::time::Duration::from_millis(500);
const UNAVAILABLE: &str = "unused provider operation";
const REQUESTED_REPOSITORY: &str = "example/project";
const RETURNED_REPOSITORY: &str = "other/project";
const REQUESTED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEXT_CURSOR: &str = "https://api.github.com/page?cursor=next";
const GITHUB_HOST: &str = "github.com";
const GITHUB_ORIGIN: &str = "https://github.com:443";
const GITHUB_PROVIDER_NAME: &str = "github";
const GITLAB_API_ORIGIN: &str = "https://gitlab.example/api/v4";
const GITLAB_WEB_ORIGIN: &str = "https://gitlab.example";
const GITLAB_REPOSITORY_URL: &str = "https://gitlab.example/example/project";
const TEST_REMOTE_ACCOUNT_ID: &str = "fixture";
const REPOSITORY_UNAVAILABLE: &str = "repository unavailable";
const TEST_CREDENTIAL_REFERENCE: &str =
    "keychain:owner-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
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
    }
}

#[tokio::test]
async fn provider_reference_assembles_pull_request_facts_and_rejects_a_changed_number() {
    let scope = test_scope();
    let source = FakeSource {
        connection: Arc::new(FakeConnection {
            scope: scope.clone(),
            repository_identity: Some((REQUESTED_REPOSITORY, CACHED_REMOTE_ID)),
            repository_calls: AtomicUsize::new(0),
            review_allowed: false,
            token_access: TokenWriteAccess::Granted,
            request_number: REQUESTED_NUMBER,
            stall_status: false,
            paged_checks: false,
        }),
        registered_account: None,
    };
    let repository = ProviderRepository {
        connection_id: scope.id(),
        remote_id: CACHED_REMOTE_ID.to_owned(),
        full_path: REQUESTED_REPOSITORY.to_owned(),
        web_url: format!("https://{GITHUB_HOST}/{REQUESTED_REPOSITORY}"),
        can_write: false,
    };
    let outcome = get_provider_reference_impl(&source, repository.clone(), REQUESTED_NUMBER, false)
        .await
        .unwrap();
    let ProviderReferenceOutcome::PullRequest {
        request,
        checks,
        statuses,
        review_decision,
        diagnostics,
    } = outcome
    else {
        panic!("pull request number must resolve to a pull request");
    };
    assert_eq!(request.number, REQUESTED_NUMBER);
    assert_eq!(request.source_branch, "feature");
    assert_eq!(request.target_branch, "main");
    assert_eq!(checks.unwrap().items[0].id, REFERENCE_CHECK_ID);
    assert_eq!(statuses.unwrap().items[0].id, REFERENCE_STATUS_ID);
    assert_eq!(review_decision, Some(PrReviewDecision::Approved));
    assert!(diagnostics.is_empty());
    assert!(matches!(
        get_provider_reference_impl(&source, repository, RETURNED_NUMBER, false).await,
        Err(Error::Validation { reason }) if reason == "Provider pull request number changed"
    ));
}

#[tokio::test]
async fn reference_checks_collect_every_page_before_reporting_a_summary() {
    let mut calls = 0;
    let page = collect_reference_check_pages(
        |cursor| {
            calls += 1;
            let index = calls;
            async move {
                match (index, cursor) {
                    (1, PageCursor::First) => Ok(ProviderCheckPage {
                        items: vec![check("first")],
                        next_cursor: Some(NEXT_CURSOR.to_owned()),
                        diagnostics: Vec::new(),
                    }),
                    (2, PageCursor::Next(_)) => Ok(ProviderCheckPage {
                        items: vec![check("second")],
                        next_cursor: None,
                        diagnostics: Vec::new(),
                    }),
                    _ => panic!("unexpected check page"),
                }
            }
        },
        ReferenceCheckSelection::All,
    )
    .await
    .unwrap();
    assert_eq!(calls, 2);
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].id, "first");
    assert_eq!(page.items[1].id, "second");
    assert!(page.next_cursor.is_none());

    let mut status_calls = 0;
    let statuses = collect_reference_check_pages(
        |cursor| {
            status_calls += 1;
            let index = status_calls;
            async move {
                match (index, cursor) {
                    (1, PageCursor::First) => Ok(ProviderCheckPage {
                        items: vec![check("ci")],
                        next_cursor: Some(NEXT_CURSOR.to_owned()),
                        diagnostics: Vec::new(),
                    }),
                    (2, PageCursor::Next(_)) => Ok(ProviderCheckPage {
                        items: vec![
                            ProviderCheck {
                                id: "older-ci".to_owned(),
                                name: "ci".to_owned(),
                                status: "queued".to_owned(),
                                conclusion: None,
                                ..check("older-ci")
                            },
                            check("lint"),
                        ],
                        next_cursor: None,
                        diagnostics: Vec::new(),
                    }),
                    _ => panic!("unexpected status page"),
                }
            }
        },
        ReferenceCheckSelection::LatestByContext,
    )
    .await
    .unwrap();
    assert_eq!(status_calls, 2);
    assert_eq!(statuses.items.len(), 2);
    assert_eq!(statuses.items[0].id, "ci");
    assert_eq!(statuses.items[0].conclusion.as_deref(), Some("success"));
    assert_eq!(statuses.items[1].id, "lint");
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

#[tokio::test]
async fn reference_checks_refuse_a_repeated_page_instead_of_a_partial_summary() {
    let mut calls = 0;
    let result = collect_reference_check_pages(
        |_| {
            calls += 1;
            async {
                Ok(ProviderCheckPage {
                    items: vec![check("incomplete")],
                    next_cursor: Some(NEXT_CURSOR.to_owned()),
                    diagnostics: Vec::new(),
                })
            }
        },
        ReferenceCheckSelection::All,
    )
    .await;
    assert_eq!(calls, 2);
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn gitlab_review_requirement_needs_a_positive_provider_requirement() {
    let mut state =
        ApprovalState { required: None, granted: 0, approvers: Vec::new(), approved: false };
    assert_eq!(gitlab_approval_decision(&state), None);
    state.required = Some(0);
    assert_eq!(gitlab_approval_decision(&state), None);
    state.required = Some(1);
    assert_eq!(gitlab_approval_decision(&state), Some(PrReviewDecision::ReviewRequired));
    state.granted = 1;
    assert_eq!(gitlab_approval_decision(&state), None);
    state.approved = true;
    assert_eq!(gitlab_approval_decision(&state), Some(PrReviewDecision::Approved));
}

#[tokio::test]
async fn gitlab_review_actions_follow_token_write_scope() {
    let scope = AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitLab,
            Deployment::Cloud,
            InstanceOrigin::parse(GITLAB_API_ORIGIN).unwrap(),
            InstanceOrigin::parse(GITLAB_WEB_ORIGIN).unwrap(),
        ),
        AccountId::new(TEST_REMOTE_ACCOUNT_ID).unwrap(),
    );
    for (access, expected_actions) in [
        (TokenWriteAccess::ReadOnly, Vec::new()),
        (TokenWriteAccess::Unverifiable, Vec::new()),
        (TokenWriteAccess::Granted, vec![ProviderReviewAction::Comment]),
    ] {
        let source = FakeSource {
            connection: Arc::new(FakeConnection {
                scope: scope.clone(),
                repository_identity: Some((REQUESTED_REPOSITORY, CACHED_REMOTE_ID)),
                repository_calls: AtomicUsize::new(0),
                review_allowed: true,
                token_access: access,
                request_number: REQUESTED_NUMBER,
                stall_status: false,
                paged_checks: false,
            }),
            registered_account: None,
        };
        let repository = ProviderRepository {
            connection_id: scope.id(),
            remote_id: CACHED_REMOTE_ID.to_owned(),
            full_path: REQUESTED_REPOSITORY.to_owned(),
            web_url: GITLAB_REPOSITORY_URL.to_owned(),
            can_write: true,
        };

        let detail = get_provider_review_impl(&source, repository, REQUESTED_NUMBER).await.unwrap();
        assert_eq!(detail.actions, expected_actions, "{access:?}");
        assert!(detail.diagnostics.len() >= 2);
        assert!(detail.diagnostics.iter().any(|diagnostic| {
            diagnostic.kind == ProviderReviewDiagnosticKind::Files
                && diagnostic.message
                    == Error::Validation { reason: UNAVAILABLE.to_owned() }.to_string()
        }));
        assert!(detail.diagnostics.iter().any(|diagnostic| {
            diagnostic.kind == ProviderReviewDiagnosticKind::Comments
                && diagnostic.message
                    == Error::Validation { reason: UNAVAILABLE.to_owned() }.to_string()
        }));
    }
}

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
        AccountId::new(TEST_REMOTE_ACCOUNT_ID).unwrap(),
    );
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
async fn provider_repository_lookup_rejects_a_different_repository_path() {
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
const UNRELATED_STATUS_CODE: u16 = 500;
const GITLAB_CONNECTION: &str = "gitlab|https://gitlab.example|7";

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
async fn a_provider_other_than_gitlab_never_falls_back_to_the_remote_id() {
    let locator = RepositoryLocator::parse(STALE_PATH).unwrap();
    let lookups = AtomicUsize::new(0);
    for status_code in RENAMED_REPOSITORY_STATUS_CODES {
        let result = resolve_repository_by_path_or_remote_id(
            ProviderKind::GitHub,
            path_miss(status_code),
            &locator,
            Some(CACHED_REMOTE_ID),
            |_| {
                lookups.fetch_add(1, Ordering::SeqCst);
                async { Ok(summary_at(CURRENT_PATH)) }
            },
        )
        .await;
        assert!(
            matches!(result, Err(Error::ProviderResponse { status_code: code, .. }) if code == status_code)
        );
    }
    assert!(!RENAMED_REPOSITORY_STATUS_CODES.is_empty());
    assert_eq!(lookups.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn path_miss_without_a_cached_remote_id_keeps_the_original_error() {
    let locator = RepositoryLocator::parse(STALE_PATH).unwrap();
    let lookups = AtomicUsize::new(0);
    let result = resolve_repository_by_path_or_remote_id(
        ProviderKind::GitLab,
        path_miss(404),
        &locator,
        None,
        |_| {
            lookups.fetch_add(1, Ordering::SeqCst);
            async { Ok(summary_at(CURRENT_PATH)) }
        },
    )
    .await;
    assert!(matches!(result, Err(Error::ProviderResponse { status_code: 404, .. })));
    assert_eq!(lookups.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unrelated_failures_never_fall_back_to_the_remote_id() {
    let locator = RepositoryLocator::parse(STALE_PATH).unwrap();
    let lookups = AtomicUsize::new(0);
    let result = resolve_repository_by_path_or_remote_id(
        ProviderKind::GitLab,
        path_miss(UNRELATED_STATUS_CODE),
        &locator,
        Some(CACHED_REMOTE_ID),
        |_| {
            lookups.fetch_add(1, Ordering::SeqCst);
            async { Ok(summary_at(CURRENT_PATH)) }
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::ProviderResponse { status_code: UNRELATED_STATUS_CODE, .. })
    ));
    assert_eq!(lookups.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn successful_path_lookup_reports_no_stale_url_and_skips_the_id_lookup() {
    let locator = RepositoryLocator::parse(CURRENT_PATH).unwrap();
    let lookups = AtomicUsize::new(0);
    let identified = resolve_repository_by_path_or_remote_id(
        ProviderKind::GitLab,
        Ok(summary_at(CURRENT_PATH)),
        &locator,
        Some(CACHED_REMOTE_ID),
        |_| {
            lookups.fetch_add(1, Ordering::SeqCst);
            async { Ok(summary_at(STALE_PATH)) }
        },
    )
    .await
    .unwrap();
    assert_eq!(identified.summary.full_path, CURRENT_PATH);
    assert_eq!(identified.stale_remote_url, None);
    assert_eq!(lookups.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn id_lookup_naming_the_requested_path_is_no_rename_evidence() {
    let locator = RepositoryLocator::parse("Example/New-Name").unwrap();
    let result = resolve_repository_by_path_or_remote_id(
        ProviderKind::GitLab,
        path_miss(404),
        &locator,
        Some(CACHED_REMOTE_ID),
        |_| async { Ok(summary_at(CURRENT_PATH)) },
    )
    .await;
    assert!(matches!(result, Err(Error::ProviderResponse { status_code: 404, .. })));
}

#[tokio::test]
async fn id_lookup_failure_after_a_path_miss_propagates() {
    let locator = RepositoryLocator::parse(STALE_PATH).unwrap();
    let result = resolve_repository_by_path_or_remote_id(
        ProviderKind::GitLab,
        path_miss(404),
        &locator,
        Some(CACHED_REMOTE_ID),
        |_| async { path_miss(404) },
    )
    .await;
    assert!(matches!(result, Err(Error::ProviderResponse { status_code: 404, .. })));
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
async fn mapping_a_renamed_project_returns_the_current_path_and_carries_the_hint() {
    let locator = RepositoryLocator::parse(STALE_PATH).unwrap();
    let mapped = map_linked_repository(
        GITLAB_CONNECTION,
        ProviderKind::GitLab,
        &locator,
        Some(CACHED_REMOTE_ID),
        path_miss(301),
        |_| async { Ok(summary_at(CURRENT_PATH)) },
    )
    .await
    .unwrap();
    assert_eq!(mapped.repository.full_path, CURRENT_PATH);
    assert_eq!(mapped.repository.remote_id, CACHED_REMOTE_ID);
    assert_eq!(mapped.repository.web_url, format!("https://gitlab.example/{CURRENT_PATH}"));
    let stale = mapped.stale_remote_url.unwrap();
    assert_eq!(stale.remote_full_path, STALE_PATH);
    assert_eq!(stale.current_full_path, CURRENT_PATH);
}

#[tokio::test]
async fn mapping_a_current_project_carries_no_hint() {
    let locator = RepositoryLocator::parse(CURRENT_PATH).unwrap();
    let mapped = map_linked_repository(
        GITLAB_CONNECTION,
        ProviderKind::GitLab,
        &locator,
        Some(CACHED_REMOTE_ID),
        Ok(summary_at(CURRENT_PATH)),
        |_| async { path_miss(404) },
    )
    .await
    .unwrap();
    assert_eq!(mapped.repository.full_path, CURRENT_PATH);
    assert_eq!(mapped.stale_remote_url, None);
}

#[tokio::test]
async fn mapping_a_missing_github_project_never_resolves_the_stored_id() {
    let locator = RepositoryLocator::parse(STALE_PATH).unwrap();
    let result = map_linked_repository(
        GITLAB_CONNECTION,
        ProviderKind::GitHub,
        &locator,
        Some(CACHED_REMOTE_ID),
        path_miss(404),
        |_| async { Ok(summary_at(CURRENT_PATH)) },
    )
    .await;
    assert!(matches!(result, Err(Error::ProviderResponse { status_code: 404, .. })));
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
    assert!(matches!(
        rejected,
        Err(Error::Validation { reason }) if reason == PROVIDER_ACCOUNT_NOT_CONNECTED
    ));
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

#[tokio::test]
async fn linked_mapping_rechecks_provider_identity_availability_and_account_changes() {
    let root = TempDir::new().unwrap();
    let sql = open_app_sql_store(root.path()).unwrap();
    let registered = RecordId::generate().unwrap();
    sql.upsert_provider_account(ProviderAccountRecord {
        id: registered.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(GITHUB_HOST).unwrap(),
        origin: GITHUB_ORIGIN.to_owned(),
        remote_account_id: TEST_REMOTE_ACCOUNT_ID.to_owned(),
        credential_reference: CredentialReference::parse(TEST_CREDENTIAL_REFERENCE).unwrap(),
        login: None,
    })
    .await
    .unwrap();
    sql.upsert_provider_repository(ProviderRepositoryRecord {
        id: RecordId::generate().unwrap(),
        provider_account_id: registered.clone(),
        remote_repository_id: CACHED_REMOTE_ID.to_owned(),
        display_name: REQUESTED_REPOSITORY.to_owned(),
        full_path: REQUESTED_REPOSITORY.to_owned(),
    })
    .await
    .unwrap();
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
    let request = || LinkedRepositoryRequest {
        connection_id: source.connection.scope().id(),
        provider_account_id: registered.as_str().to_owned(),
        full_path: REQUESTED_REPOSITORY.to_owned(),
        linked_remote_id: None,
    };

    let first = map_linked_provider_repository_impl(&source, &sql, request()).await.unwrap();
    assert_eq!(first.repository.remote_id, CACHED_REMOTE_ID);
    assert_eq!(source.connection.repository_calls.load(Ordering::SeqCst), 1);

    let disconnected =
        FakeSource { connection: Arc::clone(&source.connection), registered_account: None };
    let rejected = map_linked_provider_repository_impl(&disconnected, &sql, request()).await;
    assert!(matches!(
        rejected,
        Err(Error::Validation { reason }) if reason == PROVIDER_ACCOUNT_NOT_CONNECTED
    ));
    assert_eq!(source.connection.repository_calls.load(Ordering::SeqCst), 1);

    let replaced = FakeSource {
        connection: Arc::new(FakeConnection {
            scope: test_scope(),
            repository_identity: Some((REQUESTED_REPOSITORY, OTHER_REMOTE_ID)),
            repository_calls: AtomicUsize::new(0),
            review_allowed: false,
            token_access: TokenWriteAccess::Granted,
            request_number: RETURNED_NUMBER,
            stall_status: false,
            paged_checks: false,
        }),
        registered_account: Some(registered.as_str().to_owned()),
    };
    let changed = map_linked_provider_repository_impl(&replaced, &sql, request()).await;
    assert!(matches!(
        changed,
        Err(Error::ProviderRepositoryIdentityChanged { full_path }) if full_path == REQUESTED_REPOSITORY
    ));
    assert_eq!(replaced.connection.repository_calls.load(Ordering::SeqCst), 1);

    let hover_rejected = map_provider_repository_and_cache_impl(
        &replaced,
        &sql,
        replaced.connection.scope().id(),
        REQUESTED_REPOSITORY.to_owned(),
        Some(CACHED_REMOTE_ID.to_owned()),
    )
    .await;
    assert!(matches!(
        hover_rejected,
        Err(Error::ProviderRepositoryIdentityChanged { full_path }) if full_path == REQUESTED_REPOSITORY
    ));
    assert!(
        sql.find_provider_repository_by_remote_id(registered.clone(), OTHER_REMOTE_ID.to_owned())
            .await
            .unwrap()
            .is_none()
    );
    let hover_accepted = map_provider_repository_and_cache_impl(
        &source,
        &sql,
        source.connection.scope().id(),
        REQUESTED_REPOSITORY.to_owned(),
        Some(CACHED_REMOTE_ID.to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(hover_accepted.remote_id, CACHED_REMOTE_ID);

    let unavailable = FakeSource {
        connection: Arc::new(FakeConnection {
            scope: test_scope(),
            repository_identity: None,
            repository_calls: AtomicUsize::new(0),
            review_allowed: false,
            token_access: TokenWriteAccess::Granted,
            request_number: RETURNED_NUMBER,
            stall_status: false,
            paged_checks: false,
        }),
        registered_account: Some(registered.as_str().to_owned()),
    };
    let missing = map_linked_provider_repository_impl(&unavailable, &sql, request()).await;
    assert!(matches!(
        missing,
        Err(Error::ProviderResponse { status_code: NOT_FOUND_STATUS_CODE, .. })
    ));
    assert_eq!(unavailable.connection.repository_calls.load(Ordering::SeqCst), 1);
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
            head_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            base_oid: None,
            changed_files: None,
            commit_count: None,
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
            let id = self.registered_account.as_ref().ok_or_else(|| Error::Validation {
                reason: PROVIDER_ACCOUNT_NOT_CONNECTED.to_owned(),
            })?;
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
            if registered {
                Ok(())
            } else {
                Err(Error::Validation { reason: PROVIDER_ACCOUNT_NOT_CONNECTED.to_string() })
            }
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

#[tokio::test]
async fn review_files_stage_returns_before_checks_and_statuses_complete() {
    let scope = test_scope();
    let source = FakeSource {
        connection: Arc::new(FakeConnection {
            scope: scope.clone(),
            repository_identity: Some((REQUESTED_REPOSITORY, CACHED_REMOTE_ID)),
            repository_calls: AtomicUsize::new(0),
            review_allowed: false,
            token_access: TokenWriteAccess::Granted,
            request_number: REQUESTED_NUMBER,
            stall_status: true,
            paged_checks: false,
        }),
        registered_account: None,
    };
    let repository = ProviderRepository {
        connection_id: scope.id(),
        remote_id: CACHED_REMOTE_ID.to_owned(),
        full_path: REQUESTED_REPOSITORY.to_owned(),
        web_url: format!("https://{GITHUB_HOST}/{REQUESTED_REPOSITORY}"),
        can_write: false,
    };
    let staged = tokio::time::timeout(
        STALL_BOUND,
        get_provider_review_files_impl(&source, repository.clone(), REQUESTED_NUMBER),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(staged.request.number, REQUESTED_NUMBER);
    assert!(staged.checks.items.is_empty());
    assert!(
        tokio::time::timeout(
            STALL_BOUND,
            get_provider_review_overview_impl(&source, repository, REQUESTED_NUMBER)
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn review_overview_pages_through_every_check_page() {
    let scope = test_scope();
    let source = FakeSource {
        connection: Arc::new(FakeConnection {
            scope: scope.clone(),
            repository_identity: Some((REQUESTED_REPOSITORY, CACHED_REMOTE_ID)),
            repository_calls: AtomicUsize::new(0),
            review_allowed: false,
            token_access: TokenWriteAccess::Granted,
            request_number: REQUESTED_NUMBER,
            stall_status: false,
            paged_checks: true,
        }),
        registered_account: None,
    };
    let repository = ProviderRepository {
        connection_id: scope.id(),
        remote_id: CACHED_REMOTE_ID.to_owned(),
        full_path: REQUESTED_REPOSITORY.to_owned(),
        web_url: format!("https://{GITHUB_HOST}/{REQUESTED_REPOSITORY}"),
        can_write: false,
    };
    let detail =
        get_provider_review_overview_impl(&source, repository, REQUESTED_NUMBER).await.unwrap();
    for page in [&detail.checks, &detail.statuses] {
        let ids: Vec<&str> = page.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, [FIRST_PAGE_CHECK_ID, SECOND_PAGE_CHECK_ID]);
        assert!(page.next_cursor.is_none());
        assert!(page.diagnostics.is_empty());
    }
}
