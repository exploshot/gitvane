#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

mod provider_service_support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitvane_core::provider_service::ProviderService;
use gitvane_core::review_analysis::{
    ensure_stored_review_link_available, project_review_file, resolve_review_pull_request_id,
};
use gitvane_core::review_comparison::prepare_review_comparison;
use providers::transport::{
    HttpResponse, HttpTransport, ResponseFuture, SpendCaller, origin::InstanceOrigin,
};
use reqwest::{Request, StatusCode};
use serde_json::json;
use shared_errors::{Error, ReviewCaptureRejection};
use shared_types::{
    CiInsights, ReviewAnalysisScope, ReviewChangeKind, ReviewFile, ReviewFileLineCoverage,
    ReviewLineUnavailableReason, ReviewPriority, WorkspaceReview,
    provider::{
        ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderRepository,
        ProviderTokenKind,
    },
};
use workspace_runtime::repository_scope::{GrantSource, RepositoryScope};
const STORE_DIRECTORY: &str = "app";
const CACHE_DIRECTORY: &str = "cache";
const MISSING_CHECKOUT: &str = "/unavailable/review-checkout";
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TIMESTAMP: &str = "2026-12-01T10:00:00Z";
const HOST: &str = "github.com";
const API_ORIGIN: &str = "https://api.github.com:443";
const WEB_ORIGIN: &str = "https://github.com:443";
const REMOTE_ID: &str = "42";
const REMOTE_ACCOUNT_ID: &str = "1001";
const CONNECTION_ID: &str = "github|https://api.github.com:443|1001";
const FULL_PATH: &str = "fixture/repository";
const CREDENTIAL_REFERENCE: &str = "keychain:fixture";

struct MissingRepositoryHttp {
    status: StatusCode,
    requests: AtomicUsize,
}

impl HttpTransport for MissingRepositoryHttp {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let (status, body) = if request.url().path() == "/user" {
            (
                StatusCode::OK,
                serde_json::to_vec(&serde_json::json!({
                    "id": REMOTE_ACCOUNT_ID.parse::<u64>().expect("account id"),
                    "login": "fixture",
                }))
                .expect("account response"),
            )
        } else {
            self.requests.fetch_add(1, Ordering::SeqCst);
            (self.status, b"{}".to_vec())
        };
        Box::pin(async move {
            Ok(HttpResponse { status, headers: reqwest::header::HeaderMap::new(), body })
        })
    }
}

fn github_profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: REMOTE_ACCOUNT_ID.to_owned(),
            login: "fixture".to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

async fn connected_service(
    directory: &std::path::Path,
    transport: Arc<dyn HttpTransport>,
) -> (ProviderService, store::StoreHandle) {
    let sql =
        Arc::new(store::open_app_sql_store(&directory.join(STORE_DIRECTORY)).expect("sql store"));
    let service = provider_service_support::restored(
        sql,
        &github_profile(),
        transport,
        SpendCaller::ManualRefresh,
    )
    .await;
    let (cache, _) =
        store::open_cache_store(&directory.join(CACHE_DIRECTORY), &store::CacheInstance::gui())
            .expect("cache store");
    (service, cache)
}

async fn collected(
    service: &ProviderService,
    cache: &store::StoreHandle,
) -> shared_errors::Result<CiInsights> {
    let repository = ProviderRepository {
        connection_id: CONNECTION_ID.to_owned(),
        remote_id: REMOTE_ID.to_owned(),
        full_path: FULL_PATH.to_owned(),
        web_url: String::new(),
        can_write: false,
    };
    gitvane_core::ci_insights::collect(service, cache, repository, 7).await
}

#[derive(Clone, Copy)]
struct PullRequestStage {
    head: &'static str,
    run_readable: bool,
}

struct CheckedPullRequestHttp {
    requested: Mutex<Vec<String>>,
    stage: Mutex<PullRequestStage>,
}

impl CheckedPullRequestHttp {
    fn at(stage: PullRequestStage) -> Arc<Self> {
        Arc::new(Self { requested: Mutex::new(Vec::new()), stage: Mutex::new(stage) })
    }

    fn reads_of(&self, oid: &str) -> usize {
        let requested = self.requested.lock().expect("request log");
        requested.iter().filter(|path| path.contains(oid)).count()
    }
}

impl HttpTransport for CheckedPullRequestHttp {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let path = request.url().path().to_owned();
        self.requested.lock().expect("request log").push(path.clone());
        let stage = *self.stage.lock().expect("stage");
        Box::pin(async move {
            let repository = json!({"id": 42, "full_name": FULL_PATH, "fork": false,
                "html_url": "https://github.com/fixture/repository"});
            let branch =
                |name: &str, oid: &str| json!({"ref": name, "sha": oid, "repo": repository});
            let head = if path.contains(BASE_OID) { BASE_OID } else { HEAD_OID };
            let body = if path == "/user" {
                json!({"id": REMOTE_ACCOUNT_ID.parse::<u64>().expect("account id"),
                    "login": "fixture"})
            } else if path.ends_with("/pulls/7") {
                json!({"id": 900, "number": 7, "title": "title", "body": "", "state": "open",
                    "user": {"login": "ada"}, "head": branch("topic", stage.head),
                    "base": branch("main", BASE_OID), "created_at": TIMESTAMP,
                    "updated_at": TIMESTAMP,
                    "html_url": "https://github.com/fixture/repository/pull/7"})
            } else if path.ends_with("/pulls/7/commits") {
                let pushed = [BASE_OID, HEAD_OID].into_iter();
                let listed = pushed.take(if stage.head == BASE_OID { 1 } else { 2 });
                json!(listed.map(|oid| json!({"sha": oid})).collect::<Vec<_>>())
            } else if path.ends_with("/actions/runs/5") && stage.run_readable {
                json!({"name": "ci", "run_number": 3, "run_attempt": 1})
            } else if path.ends_with("/check-runs") {
                let id = if head == BASE_OID { 1 } else { 2 };
                json!({"total_count": 1, "check_runs": [{"id": id, "name": "build",
                    "head_sha": head, "status": "completed", "conclusion": "success",
                    "started_at": TIMESTAMP, "completed_at": TIMESTAMP,
                    "app": {"slug": "github-actions"}, "details_url":
                        format!("https://github.com/{FULL_PATH}/actions/runs/5/job/{id}")}]})
            } else if path.ends_with("/statuses") {
                json!([])
            } else {
                repository
            };
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: reqwest::header::HeaderMap::new(),
                body: serde_json::to_vec(&body).expect("fixture body"),
            })
        })
    }
}

#[tokio::test]
async fn ci_insights_read_the_finished_checks_of_an_older_commit_once() {
    let directory = tempfile::tempdir().expect("store directory");
    let transport =
        CheckedPullRequestHttp::at(PullRequestStage { head: HEAD_OID, run_readable: true });
    let (service, cache) = connected_service(directory.path(), transport.clone()).await;

    let first = collected(&service, &cache).await.expect("first report");
    assert!(matches!(first, CiInsights::Ready(_)), "{first:?}");
    let (older, current) = (transport.reads_of(BASE_OID), transport.reads_of(HEAD_OID));
    assert!(older >= 1 && current >= 1);

    let second = collected(&service, &cache).await.expect("second report");
    assert_eq!(second, first);
    assert_eq!(transport.reads_of(BASE_OID), older);
    assert_eq!(transport.reads_of(HEAD_OID), current * 2);
}

#[tokio::test]
async fn ci_insights_reread_an_older_commit_until_one_clean_read_after_the_next_push() {
    let directory = tempfile::tempdir().expect("store directory");
    let transport =
        CheckedPullRequestHttp::at(PullRequestStage { head: BASE_OID, run_readable: false });
    let (service, cache) = connected_service(directory.path(), transport.clone()).await;
    let mut reads = Vec::new();
    for (head, run_readable) in
        [(BASE_OID, false), (HEAD_OID, false), (HEAD_OID, true), (HEAD_OID, true)]
    {
        *transport.stage.lock().expect("stage") = PullRequestStage { head, run_readable };
        let before = transport.reads_of(BASE_OID);
        let report = collected(&service, &cache).await.expect("report");
        let CiInsights::Ready(report) = report else { panic!("{report:?}") };
        assert_eq!(report.diagnostics.is_empty(), run_readable);
        reads.push(transport.reads_of(BASE_OID) - before);
    }
    assert!(reads[..3].iter().all(|count| *count >= 1), "{reads:?}");
    assert_eq!(reads[3], 0);
}

#[tokio::test]
async fn ci_insights_deleted_provider_repository_is_unavailable() {
    let cases = [(StatusCode::NOT_FOUND, true), (StatusCode::FORBIDDEN, false)];
    assert!(cases.len() >= 2);
    for (status, missing) in cases {
        let directory = tempfile::tempdir().expect("store directory");
        let transport = Arc::new(MissingRepositoryHttp { status, requests: AtomicUsize::new(0) });
        let (service, cache) = connected_service(directory.path(), transport.clone()).await;
        let report = collected(&service, &cache).await;
        assert!(transport.requests.load(Ordering::SeqCst) >= 1);
        if missing {
            assert!(matches!(
                report,
                Ok(CiInsights::Unavailable {
                    reason: shared_types::CiInsightsUnavailableReason::RepositoryUnavailable
                })
            ));
        } else {
            assert!(matches!(
                report,
                Err(Error::ProviderResponse { status_code, .. })
                    if status_code == StatusCode::FORBIDDEN.as_u16()
            ));
        }
    }
}

fn review(number: u64) -> WorkspaceReview {
    WorkspaceReview {
        connection_id: "missing-connection".to_owned(),
        remote_id: "missing-remote".to_owned(),
        full_path: "missing/repository".to_owned(),
        number,
    }
}

#[tokio::test]
async fn resolve_review_id_rejects_out_of_range_number_before_provider_access() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("provider service");
    for number in [0, i32::MAX as u64 + 1] {
        let result = resolve_review_pull_request_id(&review(number), &store, &provider).await;
        assert!(matches!(result, Err(Error::Validation { .. })), "{result:?}");
    }
}

#[test]
fn unavailable_review_file_projection_does_not_open_missing_checkout() {
    let scope = ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: "account".to_owned(),
        provider_repository_id: "repository".to_owned(),
        pull_request_id: "request".to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    let file = ReviewFile {
        id: "file".to_owned(),
        path: "src/file.rs".to_owned(),
        previous_path: None,
        review_priority: ReviewPriority::Primary,
        change_kind: ReviewChangeKind::Runtime,
        explanation: String::new(),
        line_coverage: ReviewFileLineCoverage::Unavailable {
            reason: ReviewLineUnavailableReason::ProviderOmitted,
        },
        section_tree: None,
        ranking: shared_types::review_order::ReviewNodeRanking {
            role: shared_types::review_order::ReviewRole::Isolated,
            order_rank: 0,
            order_reason: shared_types::review_order::ReviewOrderReason::NoRelationEvidence,
            score: 0,
            score_breakdown: shared_types::review_order::ReviewOrderRuleTable::default()
                .signal_weights
                .iter()
                .map(|entry| shared_types::review_order::ReviewScoreComponent {
                    signal: entry.signal,
                    value: shared_types::review_order::ReviewSignalValue::Unavailable,
                    weight: entry.weight,
                    contribution: 0,
                })
                .collect(),
        },
    };
    let diff = project_review_file(MISSING_CHECKOUT, &scope, &file, &|| Ok(()))
        .expect("unavailable diff projection");
    assert!(diff.is_none());
}

async fn linked_repository_fixture()
-> (tempfile::TempDir, Arc<store::SqlStore>, store::RecordId, std::path::PathBuf) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let account_id = store::RecordId::generate().expect("account id");
    let repository_id = store::RecordId::generate().expect("repository id");
    let account = store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(HOST).expect("host"),
        origin: InstanceOrigin::parse(WEB_ORIGIN).expect("origin").canonical(),
        remote_account_id: REMOTE_ACCOUNT_ID.to_owned(),
        credential_reference: store::CredentialReference::parse(CREDENTIAL_REFERENCE)
            .expect("credential reference"),
        login: Some("fixture".to_owned()),
    };
    store.upsert_provider_account(account).await.expect("account stored");
    let repository = store::ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    };
    store.seed_provider_repository(repository.clone()).await.expect("repository stored");
    let checkout = directory.path().join("checkout");
    git2::Repository::init(&checkout).expect("local repository");
    let git_dir = git_engine::repository_identity(checkout.to_str().expect("checkout path"))
        .expect("repository identity");
    let local = store::RepositoryRecord {
        id: store::RecordId::generate().expect("local repository id"),
        canonical_git_dir: store::LocalDirectoryPath::parse(
            git_dir.to_str().expect("git directory"),
        )
        .expect("local path"),
        display_name: "checkout".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    store.seed_repository(local.clone()).await.expect("local repository stored");
    store.persist_repository_provider_link(local, repository, 1).await.expect("repository linked");
    (directory, store, repository_id, git_dir)
}

async fn merge_base_of_linked(
    service: &ProviderService,
    store: &Arc<store::SqlStore>,
    checkout: &std::path::Path,
    base: &str,
    head: &str,
) -> shared_errors::Result<String> {
    let scope = Arc::new(RepositoryScope::default());
    let identity =
        workspace_runtime::repository_scope::repository_identity_from_directory(checkout)?;
    scope.grant_repository_identity(identity, checkout, GrantSource::UserDialog)?;
    let linked = WorkspaceReview {
        connection_id: CONNECTION_ID.to_owned(),
        remote_id: REMOTE_ID.to_owned(),
        full_path: FULL_PATH.to_owned(),
        number: 7,
    };
    prepare_review_comparison(&linked, base.to_owned(), head.to_owned(), store, service, scope)
        .await
}

#[tokio::test]
async fn a_review_comparison_starts_at_the_merge_base_and_refuses_what_it_cannot_fetch() {
    let (directory, store, _, _) = linked_repository_fixture().await;
    let checkout = directory.path().join("checkout").canonicalize().expect("checkout path");
    let repo = git2::Repository::open(&checkout).expect("checkout");
    let author = test_support::signature("Ada", "ada@example.test");
    let fork_point = test_support::commit_path(&repo, "a", "one\n", "fork point", &author);
    let start = repo.find_commit(fork_point).expect("fork point");
    repo.branch("topic", &start, false).expect("topic");
    let tip = test_support::commit_path(&repo, "base-only", "base\n", "base moves", &author);
    repo.set_head("refs/heads/topic").expect("topic checked out");
    let head = test_support::commit_path(&repo, "a", "two\n", "topic", &author);

    let service = provider_service_support::restored(
        Arc::clone(&store),
        &github_profile(),
        CheckedPullRequestHttp::at(PullRequestStage { head: HEAD_OID, run_readable: true }),
        SpendCaller::ManualRefresh,
    )
    .await;
    let (head, tip) = (head.to_string(), tip.to_string());
    let base = merge_base_of_linked(&service, &store, &checkout, &tip, &head).await;
    assert_eq!(base.expect("comparison"), fork_point.to_string());

    let moved = merge_base_of_linked(&service, &store, &checkout, &tip, BASE_OID).await;
    assert!(
        matches!(
            moved,
            Err(Error::ReviewCapture { reason: ReviewCaptureRejection::FenceChangedDuringCapture })
        ),
        "{moved:?}"
    );
    let unfetchable = merge_base_of_linked(&service, &store, &checkout, BASE_OID, HEAD_OID).await;
    assert!(
        matches!(
            unfetchable,
            Err(Error::ReviewCapture {
                reason: ReviewCaptureRejection::LocalComparisonUnavailable
            })
        ),
        "{unfetchable:?}"
    );
}

// A failed linked SSH fetch falls back to managed preparation.
#[tokio::test]
async fn required_review_link_reports_missing_session_grant() {
    let (_directory, store, repository_id, git_dir) = linked_repository_fixture().await;
    let scope = RepositoryScope::default();
    let error = ensure_stored_review_link_available(&repository_id, &store, &scope)
        .await
        .expect_err("ungranted linked repository is unavailable");
    assert!(matches!(error, Error::RepositoryNotInSession { path: Some(path) } if path == git_dir));
}

#[tokio::test]
async fn required_review_link_reports_removed_checkout() {
    let (directory, store, repository_id, git_dir) = linked_repository_fixture().await;
    std::fs::remove_dir_all(directory.path().join("checkout")).expect("checkout removed");
    let scope = RepositoryScope::default();
    let error = ensure_stored_review_link_available(&repository_id, &store, &scope)
        .await
        .expect_err("removed linked repository is unavailable");
    assert!(matches!(error, Error::RepositoryPathUnavailable { path } if path == git_dir));
}
