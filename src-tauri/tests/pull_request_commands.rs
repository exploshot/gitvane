use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{
    Adapter, sync_pull_requests_for_adapter, sync_pull_requests_with_source,
};
use gitvane_core::provider_commands::repository_identity;
use gitvane_core::pull_request_sync::PullRequestPageSource;
use gitvane_core::pull_request_teams::{
    TeamMembershipSource, VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS,
};
use gitvane_core::pull_requests::{
    get_pull_request_details_impl, list_cached_pull_requests_for_scope, process_cache_snapshot,
};
use ngg::error::IpcErrorCode;
use ngg::provider_commands::Connection;
use ngg::pull_request_commands::list_cached_pull_requests_for_connection;
use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    },
    sync::{
        FullDatabaseId, PullRequestLabel, PullRequestReviewDecision, PullRequestSyncCursor,
        PullRequestSyncItem, PullRequestSyncPage, PullRequestSyncState, SkipReason,
        SkippedPullRequest,
    },
    time::{Clock, Timestamp},
};
use providers::github::GithubAdapter;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::RateLimit;
use providers::transport::{ApiClient, HttpTransport, ResponseFuture};
use reqwest::Request;
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind as DtoProviderKind, ProviderRepository,
};
use shared_types::pull_request_ipc::{
    PrCacheFreshness, PrStaleReason, PrSyncStatus, PrSyncSummary,
};
use shared_types::{
    PrTeamMembershipStatus, PrTeamMembershipUnavailableReason, ViewerTeam, ViewerTeams,
    ViewerTeamsOutcome,
};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderAccountTeamRefresh,
    ProviderRepositoryRecord, PullRequestPage, PullRequestState, PullRequestSyncFailure,
    PullRequestSyncScope, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
    open_app_sql_store,
};
use tempfile::TempDir;

const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BASE_TIMESTAMP: i64 = 1_700_000_000;
const ACCOUNT_LOGIN: &str = "octocat";
const PROVIDER_FAILURE_CODE: &str = "provider";
const PROVIDER_FAILURE_MESSAGE: &str = "Provider request failed";

fn provider_failure() -> PullRequestSyncFailure {
    PullRequestSyncFailure::provider(PROVIDER_FAILURE_CODE, None, PROVIDER_FAILURE_MESSAGE)
}

struct TestClock(AtomicI64);

impl TestClock {
    fn new(start: i64) -> Self {
        Self(AtomicI64::new(start))
    }
}

impl Clock for TestClock {
    fn unix_seconds(&self) -> shared_errors::Result<i64> {
        Ok(self.0.fetch_add(1, Ordering::SeqCst))
    }
}

struct ScriptedPageSource {
    scope: AccountScope,
    repo_id: RemoteRepositoryId,
    pages: Mutex<VecDeque<shared_errors::Result<PullRequestSyncPage>>>,
}

impl ScriptedPageSource {
    fn new(
        scope: AccountScope,
        repo_id: RemoteRepositoryId,
        pages: Vec<shared_errors::Result<PullRequestSyncPage>>,
    ) -> Self {
        Self { scope, repo_id, pages: Mutex::new(pages.into()) }
    }
}

impl PullRequestPageSource for ScriptedPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> shared_errors::Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => PullRequestSyncCursor::next(&self.scope, &self.repo_id, cursor),
            None => Ok(PullRequestSyncCursor::first(&self.scope, &self.repo_id)),
        }
    }

    fn fetch_page(
        &self,
        _cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<PullRequestSyncPage>> + Send + '_>> {
        let result = self.pages.lock().unwrap().pop_front().expect("more scripted pages expected");
        Box::pin(async move { result })
    }
}

struct ScriptedTeamSource(Mutex<VecDeque<shared_errors::Result<ViewerTeamsOutcome>>>);

impl ScriptedTeamSource {
    fn new(outcomes: Vec<shared_errors::Result<ViewerTeamsOutcome>>) -> Self {
        Self(Mutex::new(outcomes.into()))
    }

    fn none() -> Self {
        Self::new(vec![Ok(ViewerTeamsOutcome::Available(ViewerTeams::none()))])
    }

    fn remaining(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl TeamMembershipSource for ScriptedTeamSource {
    fn viewer_teams(
        &self,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<ViewerTeamsOutcome>> + Send + '_>> {
        let outcome = self.0.lock().unwrap().pop_front().expect("more scripted team outcomes");
        Box::pin(async move { outcome })
    }
}

struct FixtureTransport;

impl HttpTransport for FixtureTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move { panic!("no http request expected in fixture transport") })
    }
}

fn test_account_scope() -> AccountScope {
    let api_origin = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web_origin = InstanceOrigin::parse("https://github.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api_origin, web_origin);
    let account = AccountId::new("12345").unwrap();
    AccountScope::new(instance, account)
}

fn make_test_item(
    id: i64,
    number: u32,
    title: &str,
    state: PullRequestSyncState,
) -> PullRequestSyncItem {
    PullRequestSyncItem {
        full_database_id: FullDatabaseId::parse(&serde_json::json!(id)).unwrap(),
        number,
        title: title.to_owned(),
        state,
        head_oid: OID_A.to_owned(),
        base_oid: Some(OID_B.to_owned()),
        author: Some("octocat".to_owned()),
        review_decision: Some(PullRequestReviewDecision::Approved),
        labels: vec![PullRequestLabel::new("bug").unwrap()],
        reviewers: None,
        facts: Default::default(),
        display: Default::default(),
        updated_at: Timestamp::from_epoch_seconds(BASE_TIMESTAMP).unwrap(),
    }
}

async fn setup_test_store() -> (TempDir, Arc<SqlStore>, PullRequestSyncScope) {
    let temp_dir = TempDir::new().unwrap();
    let app_data_dir = temp_dir.path().join("app_data");
    let sql_store = Arc::new(open_app_sql_store(&app_data_dir).unwrap());

    let account_id = RecordId::generate().unwrap();
    let repository_id = RecordId::generate().unwrap();

    let account_record = ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "12345".to_owned(),
        credential_reference: CredentialReference::parse(
            "keychain:owner-v1-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
    };
    sql_store.upsert_provider_account(account_record).await.unwrap();

    let repo_record = ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: "42".to_owned(),
        display_name: "octocat/hello-world".to_owned(),
        full_path: "octocat/hello-world".to_owned(),
    };
    sql_store.upsert_provider_repository(repo_record).await.unwrap();

    let scope = PullRequestSyncScope {
        provider_account_id: account_id,
        provider_repository_id: repository_id,
    };

    (temp_dir, sql_store, scope)
}

#[tokio::test]
async fn a_refresh_over_one_page_reports_the_inserted_count_and_a_complete_status() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    const EXPECTED_COUNT: usize = 3;
    let items = vec![
        make_test_item(101, 1, "PR 1", PullRequestSyncState::Open),
        make_test_item(102, 2, "PR 2", PullRequestSyncState::Open),
        make_test_item(103, 3, "PR 3", PullRequestSyncState::Open),
    ];
    assert_eq!(items.len(), EXPECTED_COUNT);

    let page = PullRequestSyncPage {
        items,
        skipped: Vec::new(),
        next: None,
        rate_limit: RateLimit::default(),
    };
    let source = ScriptedPageSource::new(provider_scope, repo_id, vec![Ok(page)]);

    let expected_account_id = scope.provider_account_id.as_str().to_string();
    let summary = sync_pull_requests_with_source(
        &store,
        &scope,
        &source,
        &ScriptedTeamSource::none(),
        &clock,
    )
    .await
    .unwrap();
    assert_eq!(
        summary,
        PrSyncSummary::Synced {
            pages_walked: 1,
            status: PrSyncStatus::Complete,
            provider_account_id: expected_account_id,
            team_membership: PrTeamMembershipStatus::Refreshed { teams: 0 },
            skipped: 0,
        }
    );

    let snapshot = store.read_pull_request_cache(scope, None).await.unwrap();
    assert_eq!(snapshot.items.len(), EXPECTED_COUNT);
}

#[tokio::test]
async fn a_refresh_reports_pages_walked_for_a_multi_page_source() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let cursor1 = PullRequestSyncCursor::next(&provider_scope, &repo_id, "cursor_1").unwrap();
    let cursor2 = PullRequestSyncCursor::next(&provider_scope, &repo_id, "cursor_2").unwrap();

    const EXPECTED_PAGE_COUNT: usize = 3;
    let pages = vec![
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(101, 1, "Page 1 Item", PullRequestSyncState::Open)],
            next: Some(cursor1),
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(102, 2, "Page 2 Item", PullRequestSyncState::Open)],
            next: Some(cursor2),
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(103, 3, "Page 3 Item", PullRequestSyncState::Open)],
            next: None,
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
    ];
    assert_eq!(pages.len(), EXPECTED_PAGE_COUNT);

    let expected_account_id = scope.provider_account_id.as_str().to_string();
    let source = ScriptedPageSource::new(provider_scope, repo_id, pages);
    let summary = sync_pull_requests_with_source(
        &store,
        &scope,
        &source,
        &ScriptedTeamSource::none(),
        &clock,
    )
    .await
    .unwrap();

    match summary {
        PrSyncSummary::Synced {
            pages_walked,
            status,
            provider_account_id,
            team_membership,
            ..
        } => {
            assert_eq!(team_membership, PrTeamMembershipStatus::Refreshed { teams: 0 });
            assert_eq!(pages_walked, EXPECTED_PAGE_COUNT);
            assert_eq!(status, PrSyncStatus::Complete);
            assert_eq!(provider_account_id, expected_account_id);
        }
        PrSyncSummary::Unsupported => panic!("expected synced summary"),
    }
}

#[tokio::test]
async fn skipped_records_sum_across_every_page_walked() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);
    let cursor = PullRequestSyncCursor::next(&provider_scope, &repo_id, "cursor_1").unwrap();
    let skipped = |count: u32| {
        (1..=count)
            .map(|number| SkippedPullRequest { number: Some(number), reason: SkipReason::Label })
            .collect::<Vec<_>>()
    };
    let pages = vec![
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(101, 1, "Item 1", PullRequestSyncState::Open)],
            next: Some(cursor),
            skipped: skipped(2),
            rate_limit: RateLimit::default(),
        }),
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(102, 2, "Item 2", PullRequestSyncState::Open)],
            next: None,
            skipped: skipped(1),
            rate_limit: RateLimit::default(),
        }),
    ];
    let source = ScriptedPageSource::new(provider_scope, repo_id, pages);

    let summary = sync_pull_requests_with_source(
        &store,
        &scope,
        &source,
        &ScriptedTeamSource::none(),
        &clock,
    )
    .await
    .unwrap();

    match summary {
        PrSyncSummary::Synced { pages_walked, skipped, .. } => {
            assert_eq!(pages_walked, 2);
            assert_eq!(skipped, 3);
        }
        PrSyncSummary::Unsupported => panic!("expected synced summary"),
    }
}

#[tokio::test]
async fn a_second_refresh_of_the_same_repository_reports_correct_pages_walked() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let cursor1 = PullRequestSyncCursor::next(&provider_scope, &repo_id, "cursor_1").unwrap();
    let pages1 = vec![
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(101, 1, "Item 1", PullRequestSyncState::Open)],
            next: Some(cursor1),
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(102, 2, "Item 2", PullRequestSyncState::Open)],
            next: None,
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
    ];
    let expected_account_id = scope.provider_account_id.as_str().to_string();
    let source1 = ScriptedPageSource::new(provider_scope.clone(), repo_id.clone(), pages1);
    let summary1 = sync_pull_requests_with_source(
        &store,
        &scope,
        &source1,
        &ScriptedTeamSource::none(),
        &clock,
    )
    .await
    .unwrap();
    assert_eq!(
        summary1,
        PrSyncSummary::Synced {
            pages_walked: 2,
            status: PrSyncStatus::Complete,
            provider_account_id: expected_account_id.clone(),
            team_membership: PrTeamMembershipStatus::Refreshed { teams: 0 },
            skipped: 0,
        }
    );

    let cursor2 = PullRequestSyncCursor::next(&provider_scope, &repo_id, "cursor_2").unwrap();
    let pages2 = vec![
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(101, 1, "Item 1", PullRequestSyncState::Open)],
            next: Some(cursor2),
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(102, 2, "Item 2", PullRequestSyncState::Open)],
            next: None,
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
    ];
    let source2 = ScriptedPageSource::new(provider_scope, repo_id, pages2);
    let unused_team_source = ScriptedTeamSource::none();
    let summary2 =
        sync_pull_requests_with_source(&store, &scope, &source2, &unused_team_source, &clock)
            .await
            .unwrap();
    assert_eq!(
        summary2,
        PrSyncSummary::Synced {
            pages_walked: 2,
            status: PrSyncStatus::Complete,
            provider_account_id: expected_account_id,
            team_membership: PrTeamMembershipStatus::Current {
                teams: 0,
                refreshed_at: BASE_TIMESTAMP,
            },
            skipped: 0,
        }
    );
    assert_eq!(unused_team_source.remaining(), 1, "a current account refresh is not repeated");
}

#[tokio::test]
async fn an_unavailable_capability_reports_unsupported_not_a_zero_count_success() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let api_origin = InstanceOrigin::parse("https://ghes.example.com/api/v3").unwrap();
    let web_origin = InstanceOrigin::parse("https://ghes.example.com").unwrap();
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::SelfHosted,
        api_origin.clone(),
        web_origin.clone(),
    );
    let provider_scope = AccountScope::new(instance, AccountId::new("12345").unwrap());
    let token = ApiToken::new("fixture-token-never-live").unwrap();
    let credential =
        BoundCredential::new(provider_scope.clone(), api_origin, AuthScheme::Bearer, token)
            .unwrap();
    let client = ApiClient::new(credential, Arc::new(FixtureTransport)).unwrap();
    let adapter = GithubAdapter::new(client).unwrap();

    let account = ProviderAccount {
        connection_id: provider_scope.id(),
        kind: DtoProviderKind::GitHub,
        deployment: ProviderDeployment::SelfHosted,
        account_id: "12345".to_string(),
        login: "reviewer".to_string(),
        api_origin: "https://ghes.example.com/api/v3".to_string(),
        web_origin: "https://ghes.example.com".to_string(),
        server_version: None,
    };
    let adapter = Adapter::GitHub(adapter);

    let repository = ProviderRepository {
        connection_id: provider_scope.id(),
        remote_id: "42".to_string(),
        full_path: "octocat/hello-world".to_string(),
        web_url: "https://ghes.example.com/octocat/hello-world".to_string(),
        can_write: true,
    };

    let summary = sync_pull_requests_for_adapter(&store, &adapter, &account, &repository, &clock)
        .await
        .unwrap();
    assert_eq!(summary, PrSyncSummary::Unsupported);

    let sync_state = store.find_pull_request_sync_state(scope.clone()).await.unwrap();
    assert_eq!(sync_state, None);

    let snapshot = store.read_pull_request_cache(scope, None).await.unwrap();
    assert!(snapshot.items.is_empty());
}

#[tokio::test]
async fn a_listing_filters_by_state_and_reports_the_population() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    const TOTAL_POPULATION: usize = 3;
    const OPEN_COUNT: usize = 2;
    const MERGED_COUNT: usize = 1;
    const CLOSED_COUNT: usize = 0;

    let items = vec![
        make_test_item(201, 1, "PR 1", PullRequestSyncState::Open),
        make_test_item(202, 2, "PR 2", PullRequestSyncState::Open),
        make_test_item(203, 3, "PR 3", PullRequestSyncState::Merged),
    ];
    assert_eq!(items.len(), TOTAL_POPULATION);

    let page = PullRequestSyncPage {
        items,
        skipped: Vec::new(),
        next: None,
        rate_limit: RateLimit::default(),
    };
    let source = ScriptedPageSource::new(provider_scope, repo_id, vec![Ok(page)]);
    sync_pull_requests_with_source(&store, &scope, &source, &ScriptedTeamSource::none(), &clock)
        .await
        .unwrap();

    let unfiltered =
        list_cached_pull_requests_for_scope(&store, scope.clone(), None, 0, 10, &clock)
            .await
            .unwrap();
    assert_eq!(unfiltered.items.len(), TOTAL_POPULATION);
    assert_eq!(unfiltered.returned, TOTAL_POPULATION);

    let open_prs = list_cached_pull_requests_for_scope(
        &store,
        scope.clone(),
        Some(PrQueryState::Open),
        0,
        10,
        &clock,
    )
    .await
    .unwrap();
    assert_eq!(open_prs.items.len(), OPEN_COUNT);
    assert_eq!(open_prs.returned, OPEN_COUNT);

    let merged_prs = list_cached_pull_requests_for_scope(
        &store,
        scope.clone(),
        Some(PrQueryState::Merged),
        0,
        10,
        &clock,
    )
    .await
    .unwrap();
    assert_eq!(merged_prs.items.len(), MERGED_COUNT);
    assert_eq!(merged_prs.returned, MERGED_COUNT);

    let closed_prs = list_cached_pull_requests_for_scope(
        &store,
        scope.clone(),
        Some(PrQueryState::Closed),
        0,
        10,
        &clock,
    )
    .await
    .unwrap();
    assert_eq!(closed_prs.items.len(), CLOSED_COUNT);
    assert_eq!(closed_prs.returned, CLOSED_COUNT);
}

#[tokio::test]
async fn a_listing_page_window_is_stable_across_two_reads() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    const SEED_COUNT: usize = 5;
    const CLOCK_READS_BEFORE_OBSERVATION: i64 = 2;
    let items = (1..=SEED_COUNT)
        .map(|i| {
            make_test_item(300 + i as i64, i as u32, &format!("PR {i}"), PullRequestSyncState::Open)
        })
        .collect::<Vec<_>>();
    assert_eq!(items.len(), SEED_COUNT);

    let page = PullRequestSyncPage {
        items,
        skipped: Vec::new(),
        next: None,
        rate_limit: RateLimit::default(),
    };
    let source = ScriptedPageSource::new(provider_scope, repo_id, vec![Ok(page)]);
    sync_pull_requests_with_source(&store, &scope, &source, &ScriptedTeamSource::none(), &clock)
        .await
        .unwrap();

    let read_1 = list_cached_pull_requests_for_scope(&store, scope.clone(), None, 0, 3, &clock)
        .await
        .unwrap();
    let read_2 = list_cached_pull_requests_for_scope(&store, scope.clone(), None, 0, 3, &clock)
        .await
        .unwrap();

    assert_eq!(read_1.items.len(), 3);
    assert_eq!(read_2.items.len(), 3);

    let ids_1: Vec<String> = read_1.items.iter().map(|p| p.id.clone()).collect();
    let ids_2: Vec<String> = read_2.items.iter().map(|p| p.id.clone()).collect();
    assert_eq!(ids_1, ids_2);
    assert_eq!(
        read_1.freshness,
        PrCacheFreshness::Fresh { fetched_at: BASE_TIMESTAMP + CLOCK_READS_BEFORE_OBSERVATION }
    );
    assert_eq!(read_2.freshness, read_1.freshness);
}

#[tokio::test]
async fn a_listing_rejects_a_limit_over_the_page_maximum() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let res_oversized =
        list_cached_pull_requests_for_scope(&store, scope.clone(), None, 0, 101, &clock).await;
    match res_oversized {
        Err(Error::Validation { reason }) => assert!(reason.contains("1 and 100")),
        other => panic!("expected validation error for limit 101, got {:?}", other),
    }

    let res_zero =
        list_cached_pull_requests_for_scope(&store, scope.clone(), None, 0, 0, &clock).await;
    match res_zero {
        Err(Error::Validation { reason }) => assert!(reason.contains("1 and 100")),
        other => panic!("expected validation error for limit 0, got {:?}", other),
    }
}

#[tokio::test]
async fn a_listing_rejects_a_page_window_past_the_store_limit() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let res_past_limit =
        list_cached_pull_requests_for_scope(&store, scope.clone(), None, 21, 100, &clock).await;
    match res_past_limit {
        Err(Error::Validation { reason }) => assert!(reason.contains("exceeds the store limit")),
        other => panic!("expected validation error for window past limit, got {:?}", other),
    }
}

#[tokio::test]
async fn a_listing_with_no_sync_state_reports_offline() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let res =
        list_cached_pull_requests_for_scope(&store, scope, None, 0, 10, &clock).await.unwrap();
    assert_eq!(res.freshness, PrCacheFreshness::Offline);
    assert!(res.items.is_empty());
}

#[tokio::test]
async fn a_partial_refresh_reports_stale_with_the_last_page_timestamp() {
    let (_dir, store, scope) = setup_test_store().await;
    const LAST_PAGE_AT: i64 = 1_700_000_333;

    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();

    let observation = store::PullRequestObservation {
        remote_pull_request_id: "pr-401".to_string(),
        number: 1,
        title: "PR 1".to_string(),
        state: PullRequestState::Open,
        head_oid: store::CommitOid::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),
        display: Default::default(),
    };
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation],
        next_cursor: Some("next_checkpoint_1".to_string()),
        observed_at: LAST_PAGE_AT,
    };
    store.ingest_pull_request_page(page).await.unwrap();

    let clock = TestClock::new(LAST_PAGE_AT);
    let res =
        list_cached_pull_requests_for_scope(&store, scope, None, 0, 10, &clock).await.unwrap();
    assert_eq!(
        res.freshness,
        PrCacheFreshness::Stale {
            fetched_at: Some(LAST_PAGE_AT),
            reason: PrStaleReason::RefreshInProgress,
        }
    );
}

#[tokio::test]
async fn a_partial_refresh_inside_the_stall_bound_reports_refresh_in_progress() {
    let (_dir, store, scope) = setup_test_store().await;
    const LAST_PAGE_AT: i64 = 1_700_000_333;

    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();

    let observation = store::PullRequestObservation {
        remote_pull_request_id: "pr-403".to_string(),
        number: 3,
        title: "PR 3".to_string(),
        state: PullRequestState::Open,
        head_oid: store::CommitOid::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),
        display: Default::default(),
    };
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation],
        next_cursor: Some("next_checkpoint_3".to_string()),
        observed_at: LAST_PAGE_AT,
    };
    store.ingest_pull_request_page(page).await.unwrap();

    let inside_bound =
        LAST_PAGE_AT + (gitvane_core::pull_request_sync::PARTIAL_SYNC_STALL_BOUND_SECONDS / 2);
    assert!(inside_bound > LAST_PAGE_AT);
    assert!(
        inside_bound
            < LAST_PAGE_AT + gitvane_core::pull_request_sync::PARTIAL_SYNC_STALL_BOUND_SECONDS
    );

    let clock = TestClock::new(inside_bound);
    let res =
        list_cached_pull_requests_for_scope(&store, scope, None, 0, 10, &clock).await.unwrap();
    assert_eq!(
        res.freshness,
        PrCacheFreshness::Stale {
            fetched_at: Some(LAST_PAGE_AT),
            reason: PrStaleReason::RefreshInProgress,
        }
    );
}

#[tokio::test]
async fn a_partial_refresh_exactly_at_the_stall_bound_reports_refresh_in_progress() {
    let (_dir, store, scope) = setup_test_store().await;
    const LAST_PAGE_AT: i64 = 1_700_000_333;

    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();

    let observation = store::PullRequestObservation {
        remote_pull_request_id: "pr-404".to_string(),
        number: 4,
        title: "PR 4".to_string(),
        state: PullRequestState::Open,
        head_oid: store::CommitOid::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),
        display: Default::default(),
    };
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation],
        next_cursor: Some("next_checkpoint_4".to_string()),
        observed_at: LAST_PAGE_AT,
    };
    store.ingest_pull_request_page(page).await.unwrap();

    let at_bound = LAST_PAGE_AT + gitvane_core::pull_request_sync::PARTIAL_SYNC_STALL_BOUND_SECONDS;
    let clock = TestClock::new(at_bound);
    let res =
        list_cached_pull_requests_for_scope(&store, scope, None, 0, 10, &clock).await.unwrap();
    assert_eq!(
        res.freshness,
        PrCacheFreshness::Stale {
            fetched_at: Some(LAST_PAGE_AT),
            reason: PrStaleReason::RefreshInProgress,
        }
    );
}

#[tokio::test]
async fn a_partial_refresh_past_the_stall_bound_reports_stalled_not_in_progress() {
    let (_dir, store, scope) = setup_test_store().await;
    const LAST_PAGE_AT: i64 = 1_700_000_333;

    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();

    let observation = store::PullRequestObservation {
        remote_pull_request_id: "pr-402".to_string(),
        number: 2,
        title: "PR 2".to_string(),
        state: PullRequestState::Open,
        head_oid: store::CommitOid::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),
        display: Default::default(),
    };
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation],
        next_cursor: Some("next_checkpoint_2".to_string()),
        observed_at: LAST_PAGE_AT,
    };
    store.ingest_pull_request_page(page).await.unwrap();

    let state_before = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(state_before.next_cursor.as_deref(), Some("next_checkpoint_2"));

    let past_bound =
        LAST_PAGE_AT + gitvane_core::pull_request_sync::PARTIAL_SYNC_STALL_BOUND_SECONDS + 1;
    let clock = TestClock::new(past_bound);
    let res = list_cached_pull_requests_for_scope(&store, scope.clone(), None, 0, 10, &clock)
        .await
        .unwrap();
    assert_eq!(
        res.freshness,
        PrCacheFreshness::Stale {
            fetched_at: Some(LAST_PAGE_AT),
            reason: PrStaleReason::RefreshStalled,
        }
    );

    let state_after = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state_after.next_cursor.as_deref(), Some("next_checkpoint_2"));
}

#[tokio::test]
async fn a_failed_refresh_reports_the_recorded_failure_as_the_stale_reason() {
    let failures = [
        PullRequestSyncFailure::Offline,
        PullRequestSyncFailure::Authentication,
        PullRequestSyncFailure::RateLimited { reset_at: None },
        provider_failure(),
        PullRequestSyncFailure::InvalidPage,
        PullRequestSyncFailure::PageCap,
    ];
    const EXPECTED_FAILURE_COUNT: usize = 6;
    assert_eq!(failures.len(), EXPECTED_FAILURE_COUNT);

    for (index, failure) in failures.into_iter().enumerate() {
        let (_dir, store, scope) = setup_test_store().await;
        let clock = TestClock::new(BASE_TIMESTAMP);
        let failed_at = BASE_TIMESTAMP + 100 + index as i64;
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();
        store
            .fail_pull_request_refresh(scope.clone(), 1, 0, failure.clone(), failed_at)
            .await
            .unwrap();

        let res =
            list_cached_pull_requests_for_scope(&store, scope, None, 0, 10, &clock).await.unwrap();

        match failure {
            PullRequestSyncFailure::Offline => {
                assert_eq!(res.freshness, PrCacheFreshness::Offline);
            }
            PullRequestSyncFailure::Authentication => {
                assert_eq!(
                    res.freshness,
                    PrCacheFreshness::Stale {
                        fetched_at: None,
                        reason: PrStaleReason::Authentication,
                    }
                );
            }
            PullRequestSyncFailure::RateLimited { .. } => {
                assert_eq!(
                    res.freshness,
                    PrCacheFreshness::Stale {
                        fetched_at: None,
                        reason: PrStaleReason::RateLimited,
                    }
                );
            }
            PullRequestSyncFailure::Provider(_) => {
                assert_eq!(
                    res.freshness,
                    PrCacheFreshness::Stale { fetched_at: None, reason: PrStaleReason::Provider }
                );
            }
            PullRequestSyncFailure::InvalidPage => {
                assert_eq!(
                    res.freshness,
                    PrCacheFreshness::Stale {
                        fetched_at: None,
                        reason: PrStaleReason::InvalidPage,
                    }
                );
            }
            PullRequestSyncFailure::PageCap => {
                assert_eq!(
                    res.freshness,
                    PrCacheFreshness::Stale { fetched_at: None, reason: PrStaleReason::PageCap }
                );
            }
        }
    }
}

#[tokio::test]
async fn a_listing_over_the_store_window_sets_truncated() {
    let (_dir, store, scope) = setup_test_store().await;
    const TOTAL_ITEMS: usize = 2001;
    const PAGE_LIMIT: u32 = 50;

    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();

    let all_items: Vec<store::PullRequestObservation> = (1..=TOTAL_ITEMS)
        .map(|i| store::PullRequestObservation {
            remote_pull_request_id: format!("pr-{i}"),
            number: i as i32,
            title: format!("PR {i}"),
            state: PullRequestState::Open,
            head_oid: store::CommitOid::parse(OID_A).unwrap(),
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            reviewers: None,
            facts: Default::default(),
            display: Default::default(),
        })
        .collect();
    assert_eq!(all_items.len(), TOTAL_ITEMS);

    let chunks: Vec<Vec<store::PullRequestObservation>> =
        all_items.chunks(store::MAX_PULL_REQUEST_PAGE_SIZE).map(|c| c.to_vec()).collect();
    const EXPECTED_PAGE_COUNT: usize = 21;
    assert_eq!(chunks.len(), EXPECTED_PAGE_COUNT);

    for (i, chunk) in chunks.into_iter().enumerate() {
        let is_last = i + 1 == EXPECTED_PAGE_COUNT;
        let page = PullRequestPage {
            scope: scope.clone(),
            generation: 1,
            expected_revision: i as i64,
            items: chunk,
            next_cursor: if is_last { None } else { Some(format!("cursor-{}", i + 1)) },
            observed_at: BASE_TIMESTAMP + i as i64,
        };
        store.ingest_pull_request_page(page).await.unwrap();
    }

    let expected_account_id = scope.provider_account_id.as_str().to_string();
    let snapshot = store.read_pull_request_cache(scope, None).await.unwrap();
    assert!(snapshot.next_cursor.is_some());
    assert_eq!(snapshot.items.len(), store::PULL_REQUEST_LIST_LIMIT as usize);

    let expected_ids: Vec<String> = snapshot.items[..PAGE_LIMIT as usize]
        .iter()
        .map(|item| item.id.as_str().to_string())
        .collect();

    let response = process_cache_snapshot(
        snapshot,
        None,
        0,
        PAGE_LIMIT,
        BASE_TIMESTAMP,
        expected_account_id.clone(),
    )
    .unwrap();
    assert!(response.truncated);
    assert_eq!(response.returned, PAGE_LIMIT as usize);
    assert_eq!(response.items.len(), PAGE_LIMIT as usize);
    assert_eq!(response.provider_account_id, expected_account_id);
    let actual_ids: Vec<String> = response.items.into_iter().map(|item| item.id).collect();
    assert_eq!(actual_ids, expected_ids);
}

#[tokio::test]
async fn details_for_an_unknown_id_is_a_typed_not_found() {
    let (_dir, store, _scope) = setup_test_store().await;
    let unknown_id = RecordId::generate().unwrap();

    let res = get_pull_request_details_impl(&store, unknown_id.as_str().to_string())
        .await
        .map_err(ngg::error::IpcError::from);
    match res {
        Err(err) => {
            assert_eq!(err.code, IpcErrorCode::NotFound);
        }
        other => panic!("expected NotFound error for unknown ID, got {:?}", other),
    }
}

#[tokio::test]
async fn details_for_a_malformed_id_is_a_validation_error() {
    let (_dir, store, _scope) = setup_test_store().await;

    let res = get_pull_request_details_impl(&store, "bad-hex-pr-id".to_string())
        .await
        .map_err(ngg::error::IpcError::from);
    match res {
        Err(err) => {
            assert_eq!(err.code, IpcErrorCode::Validation);
            assert!(err.message.contains("record id must be 32 lowercase hexadecimal characters"));
        }
        other => panic!("expected Validation error for malformed ID, got {:?}", other),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_concurrent_refresh_and_listing_both_complete() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = Arc::new(TestClock::new(BASE_TIMESTAMP));
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let cursor = PullRequestSyncCursor::next(&provider_scope, &repo_id, "page_2").unwrap();
    let pages = vec![
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(501, 1, "Concur PR 1", PullRequestSyncState::Open)],
            next: Some(cursor),
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
        Ok(PullRequestSyncPage {
            items: vec![make_test_item(502, 2, "Concur PR 2", PullRequestSyncState::Open)],
            next: None,
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        }),
    ];
    let source = Arc::new(ScriptedPageSource::new(provider_scope, repo_id, pages));

    let store_for_refresh = store.clone();
    let scope_for_refresh = scope.clone();
    let source_for_refresh = source;
    let clock_for_refresh = clock;
    let refresh_task = tokio::spawn(async move {
        sync_pull_requests_with_source(
            &store_for_refresh,
            &scope_for_refresh,
            &*source_for_refresh,
            &ScriptedTeamSource::none(),
            &*clock_for_refresh,
        )
        .await
    });

    let store_for_list = store;
    let scope_for_list = scope;
    let clock_for_list = TestClock::new(BASE_TIMESTAMP);
    let list_task = tokio::spawn(async move {
        list_cached_pull_requests_for_scope(
            &store_for_list,
            scope_for_list,
            None,
            0,
            10,
            &clock_for_list,
        )
        .await
    });

    let (refresh_join, list_join) = tokio::join!(refresh_task, list_task);
    let refresh_res = refresh_join.unwrap();
    let list_res = list_join.unwrap();

    assert!(!matches!(refresh_res, Err(Error::SchedulerSaturated { .. })));
    assert!(!matches!(list_res, Err(Error::SchedulerSaturated { .. })));

    let refresh_summary = refresh_res.unwrap();
    let list_response = list_res.unwrap();

    match refresh_summary {
        PrSyncSummary::Synced { status, .. } => assert_eq!(status, PrSyncStatus::Complete),
        PrSyncSummary::Unsupported => panic!("expected synced outcome"),
    }
    assert_eq!(list_response.limit, 10);
}

#[test]
fn process_cache_snapshot_rejects_corrupt_sync_state() {
    let failed_account_id = RecordId::generate().unwrap();
    let snapshot_failed_no_failure = store::PullRequestCacheSnapshot {
        scope: PullRequestSyncScope {
            provider_account_id: failed_account_id.clone(),
            provider_repository_id: RecordId::generate().unwrap(),
        },
        items: vec![],
        state: Some(store::PullRequestSyncState {
            provider_repository_id: RecordId::generate().unwrap(),
            generation: 1,
            revision: 1,
            status: store::PullRequestSyncStatus::Failed,
            next_cursor: None,
            last_attempt_at: BASE_TIMESTAMP,
            last_page_at: None,
            last_complete_at: None,
            failure: None,
        }),
        next_cursor: None,
        needs_fact_refresh: false,
    };
    let res = process_cache_snapshot(
        snapshot_failed_no_failure,
        None,
        0,
        10,
        BASE_TIMESTAMP,
        failed_account_id.as_str().to_string(),
    );
    assert!(res.is_err());
    assert!(matches!(res.unwrap_err(), Error::Store { .. }));

    let complete_account_id = RecordId::generate().unwrap();
    let snapshot_complete_no_timestamp = store::PullRequestCacheSnapshot {
        scope: PullRequestSyncScope {
            provider_account_id: complete_account_id.clone(),
            provider_repository_id: RecordId::generate().unwrap(),
        },
        items: vec![],
        state: Some(store::PullRequestSyncState {
            provider_repository_id: RecordId::generate().unwrap(),
            generation: 1,
            revision: 1,
            status: store::PullRequestSyncStatus::Complete,
            next_cursor: None,
            last_attempt_at: BASE_TIMESTAMP,
            last_page_at: None,
            last_complete_at: None,
            failure: None,
        }),
        next_cursor: None,
        needs_fact_refresh: false,
    };
    let res = process_cache_snapshot(
        snapshot_complete_no_timestamp,
        None,
        0,
        10,
        BASE_TIMESTAMP,
        complete_account_id.as_str().to_string(),
    );
    assert!(res.is_err());
    assert!(matches!(res.unwrap_err(), Error::Store { .. }));
}

#[test]
fn a_repository_belonging_to_another_account_is_refused() {
    let scope = test_account_scope();
    let token = ApiToken::new("fixture-token").unwrap();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        token,
    )
    .unwrap();
    let client = ApiClient::new(credential, Arc::new(FixtureTransport)).unwrap();
    let adapter = Adapter::GitHub(GithubAdapter::new(client).unwrap());

    let foreign_repository = ProviderRepository {
        connection_id: "different-connection-id".to_string(),
        remote_id: "42".to_string(),
        full_path: "octocat/hello-world".to_string(),
        web_url: "https://github.com/octocat/hello-world".to_string(),
        can_write: true,
    };

    let result = repository_identity(adapter.scope(), &foreign_repository);
    assert!(result.is_err());
    match result.unwrap_err() {
        Error::Validation { reason } => {
            assert!(reason.contains("belongs to another"));
        }
        other => panic!("expected Validation error for foreign account, got {:?}", other),
    }
}

#[tokio::test]
async fn a_listing_for_repository_belonging_to_another_account_is_refused() {
    let (_dir, store, _scope) = setup_test_store().await;
    let provider_scope = test_account_scope();
    let token = ApiToken::new("fixture-token").unwrap();
    let credential = BoundCredential::new(
        provider_scope.clone(),
        provider_scope.instance().origin().clone(),
        AuthScheme::Bearer,
        token,
    )
    .unwrap();
    let client = ApiClient::new(credential, Arc::new(FixtureTransport)).unwrap();
    let adapter = Adapter::GitHub(GithubAdapter::new(client).unwrap());
    let connection = Connection::new(
        ProviderAccount {
            connection_id: provider_scope.id(),
            kind: DtoProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "12345".to_string(),
            login: "test-user".to_string(),
            api_origin: "https://api.github.com".to_string(),
            web_origin: "https://github.com".to_string(),
            server_version: None,
        },
        adapter,
        true,
    );
    let foreign_repository = ProviderRepository {
        connection_id: "different-connection-id".to_string(),
        remote_id: "42".to_string(),
        full_path: "octocat/hello-world".to_string(),
        web_url: "https://github.com/octocat/hello-world".to_string(),
        can_write: true,
    };
    let clock = TestClock::new(BASE_TIMESTAMP);
    let result = list_cached_pull_requests_for_connection(
        &store,
        &connection,
        foreign_repository,
        None,
        0,
        10,
        &clock,
    )
    .await;
    assert!(result.is_err());
    match result.unwrap_err() {
        Error::Validation { reason } => {
            assert!(reason.contains("belongs to another"));
        }
        other => panic!("expected Validation error for foreign account, got {:?}", other),
    }
}

async fn sync_empty_page(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    team_source: &ScriptedTeamSource,
    clock: &TestClock,
    expected_status: PrTeamMembershipStatus,
) {
    let page_source = ScriptedPageSource::new(
        test_account_scope(),
        RemoteRepositoryId::from_number(42),
        vec![Ok(PullRequestSyncPage {
            items: vec![],
            next: None,
            skipped: Vec::new(),
            rate_limit: RateLimit::default(),
        })],
    );
    let summary = sync_pull_requests_with_source(store, scope, &page_source, team_source, clock)
        .await
        .unwrap();
    match summary {
        PrSyncSummary::Synced { team_membership, status, .. } => {
            assert_eq!(status, PrSyncStatus::Complete);
            assert_eq!(team_membership, expected_status);
        }
        PrSyncSummary::Unsupported => panic!("expected a synced summary"),
    }
}

fn rate_limited() -> Error {
    Error::RateLimited {
        provider: "github".to_string(),
        detail: "secondary rate limit".to_string(),
        reset_at: None,
    }
}

async fn stored_team_refresh(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
) -> ProviderAccountTeamRefresh {
    store
        .find_provider_account_team_refresh(scope.provider_account_id.clone())
        .await
        .unwrap()
        .expect("refresh recorded")
}

#[tokio::test]
async fn viewer_teams_refresh_once_per_interval_and_a_transient_failure_keeps_them() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let teams = ViewerTeams::new([
        ViewerTeam::new("Octo-Org", "Core").unwrap(),
        ViewerTeam::new("octo-org", "docs").unwrap(),
    ])
    .unwrap();
    const EXPECTED_TEAMS: usize = 2;
    assert_eq!(teams.len(), EXPECTED_TEAMS);

    let team_source = ScriptedTeamSource::new(vec![
        Ok(ViewerTeamsOutcome::Available(teams)),
        Err(rate_limited()),
        Ok(ViewerTeamsOutcome::Unavailable(
            PrTeamMembershipUnavailableReason::CredentialNotAuthorized,
        )),
        Ok(ViewerTeamsOutcome::Unavailable(
            PrTeamMembershipUnavailableReason::CredentialNotAuthorized,
        )),
    ]);
    const SCRIPTED_OUTCOMES: usize = 4;
    assert_eq!(team_source.remaining(), SCRIPTED_OUTCOMES);

    sync_empty_page(
        &store,
        &scope,
        &team_source,
        &clock,
        PrTeamMembershipStatus::Refreshed { teams: EXPECTED_TEAMS },
    )
    .await;
    let refreshed = stored_team_refresh(&store, &scope).await;
    assert_eq!(refreshed.teams, EXPECTED_TEAMS);
    assert_eq!(refreshed.refreshed_at, BASE_TIMESTAMP);
    assert_eq!(team_source.remaining(), SCRIPTED_OUTCOMES - 1);

    sync_empty_page(
        &store,
        &scope,
        &team_source,
        &clock,
        PrTeamMembershipStatus::Current { teams: EXPECTED_TEAMS, refreshed_at: BASE_TIMESTAMP },
    )
    .await;
    assert_eq!(team_source.remaining(), SCRIPTED_OUTCOMES - 1);

    clock.0.fetch_add(VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS, Ordering::SeqCst);
    sync_empty_page(
        &store,
        &scope,
        &team_source,
        &clock,
        PrTeamMembershipStatus::RefreshFailed { detail: rate_limited().to_string() },
    )
    .await;
    assert_eq!(team_source.remaining(), SCRIPTED_OUTCOMES - 2);
    let kept = stored_team_refresh(&store, &scope).await;
    assert_eq!(kept.teams, EXPECTED_TEAMS, "a transient failure leaves stored teams");
    assert_eq!(kept.refreshed_at, BASE_TIMESTAMP, "a transient failure records no refresh");

    sync_empty_page(
        &store,
        &scope,
        &team_source,
        &clock,
        PrTeamMembershipStatus::Unavailable {
            reason: PrTeamMembershipUnavailableReason::CredentialNotAuthorized,
        },
    )
    .await;
    assert_eq!(team_source.remaining(), 1);
    let cleared = stored_team_refresh(&store, &scope).await;
    assert_eq!(cleared.teams, 0);
    assert!(cleared.refreshed_at > BASE_TIMESTAMP);
    sync_empty_page(
        &store,
        &scope,
        &team_source,
        &clock,
        PrTeamMembershipStatus::Unavailable {
            reason: PrTeamMembershipUnavailableReason::CredentialNotAuthorized,
        },
    )
    .await;
    assert_eq!(team_source.remaining(), 0);
}
