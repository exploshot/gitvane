use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::ci_insights::{CiInsightReadFailure, head_attempts};
use gitvane_core::provider_adapter::Adapter;
use gitvane_core::provider_service::{Connection, ProviderService};
use gitvane_core::review_analysis::{
    ReviewFileRepository, ensure_stored_review_link_available, get_review_analysis_manifest,
    get_review_analysis_page, get_review_precompute_progress, project_review_file,
    rank_pull_request_inbox, resolve_review_file_repository, resolve_review_pull_request_id,
};
use gitvane_core::review_analysis_start::{ReviewObservers, start_review_analysis};
use gitvane_core::review_hotspots::{ReviewHotspotWindow, analyze_with_repository_hotspots};
use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    dto::{BranchAnchor, ChangeRequest, ChangeRequestState},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    },
    time::Timestamp,
};
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, origin::InstanceOrigin,
};
use reqwest::{Request, StatusCode};
use review_analysis::{ReviewAnalysisCallbacks, ReviewOrderRuleInput};
use serde_json::json;
use shared_errors::Error;
use shared_errors::ReviewOrderRuleSource;
use shared_types::{
    CiInsights, ReviewAnalysisInventory, ReviewAnalysisScope, ReviewChangeKind, ReviewFile,
    ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewLineUnavailableReason, ReviewNodeRanking, ReviewOrderRuleTable, ReviewPriority,
    WorkspaceReview,
    provider::{ProviderKind, ProviderRepository},
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::review_precompute::ReviewPrecomputeQueue;

const STORE_DIRECTORY: &str = "app";
const CACHE_DIRECTORY: &str = "cache";
const MISSING_CHECKOUT: &str = "/unavailable/review-checkout";
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HOST: &str = "github.com";
const API_ORIGIN: &str = "https://api.github.com";
const WEB_ORIGIN: &str = "https://github.com";
const REMOTE_ID: &str = "42";
const REMOTE_ACCOUNT_ID: &str = "1001";
const CONNECTION_ID: &str = "github|https://api.github.com:443|1001";
const FULL_PATH: &str = "fixture/repository";
const CREDENTIAL_REFERENCE: &str = "keychain:fixture";
const STATUS_FAILURE_REQUEST_INDEX: usize = 3;
const PROVIDER_READ_FAILURE: &str = "provider fixture rejected the read";
const HOTSPOT_REVIEW_TIME: i64 = 1_700_000_100;
const FIRST_REVIEW_FILE: &str = "docs/alpha.md";
const SECOND_REVIEW_FILE: &str = "notes/beta.md";
const DELETED_PIPELINE_ID: u64 = 9;
const DELETED_PIPELINE_JOBS_PATH: &str = "/pipelines/9/jobs";
const CI_REPOSITORY_PATH: &str = "/repos/fixture/repository";
const FETCH_HOST: &str = "127.0.0.1";
const FETCH_API_ORIGIN: &str = "https://127.0.0.1/api/v3";
const FETCH_WEB_ORIGIN: &str = "https://127.0.0.1";
const FETCH_CONNECTION_ID: &str = "github|https://127.0.0.1:443/api/v3|1001";
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const FETCH_HEAD_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";
const REMOTE_PULL_REQUEST_ID: &str = "900";
const FIXTURE_TIMESTAMP: &str = "2026-01-01T00:00:00Z";
const CI_REQUEST_PATH: &str = "/repositories/42/pulls/7";
const CI_COMMITS_PATH: &str = "/repositories/42/pulls/7/commits";
const CI_FORK_PATH: &str = "/repos/fixture/fork";
const CI_REQUEST_NUMBER: u64 = 7;
const CI_REPOSITORY_READS_BEFORE_LOSS: usize = 2;

fn commit_hotspot_review(repository: &git2::Repository) -> String {
    let mut index = repository.index().expect("review index");
    for path in [FIRST_REVIEW_FILE, SECOND_REVIEW_FILE] {
        index.add_path(std::path::Path::new(path)).expect("stage review file");
    }
    index.write().expect("write review index");
    let tree_oid = index.write_tree().expect("review tree oid");
    let tree = repository.find_tree(tree_oid).expect("review tree");
    let signature = git2::Signature::new(
        "Review fixture",
        "review@example.test",
        &git2::Time::new(HOTSPOT_REVIEW_TIME, 0),
    )
    .expect("review signature");
    let parent = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    let oid = match parent {
        Some(parent) => repository
            .commit(Some("HEAD"), &signature, &signature, "review", &tree, &[&parent])
            .expect("review commit"),
        None => repository
            .commit(Some("HEAD"), &signature, &signature, "review", &tree, &[])
            .expect("initial review commit"),
    };
    oid.to_string()
}

#[test]
fn repository_hotspots_change_order_and_broken_history_records_unavailability() {
    let directory = tempfile::tempdir().expect("review fixture directory");
    let repository = git2::Repository::init(directory.path()).expect("review repository");
    for file in [FIRST_REVIEW_FILE, SECOND_REVIEW_FILE] {
        let path = directory.path().join(file);
        std::fs::create_dir_all(path.parent().expect("review file parent"))
            .expect("review file directory");
        std::fs::write(path, "before\n").expect("initial review file");
    }
    let base_oid = commit_hotspot_review(&repository);
    std::fs::write(
        directory.path().join(SECOND_REVIEW_FILE),
        "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n",
    )
    .expect("hotspot history file");
    commit_hotspot_review(&repository);
    std::fs::write(directory.path().join(FIRST_REVIEW_FILE), "after\n").expect("first review file");
    std::fs::write(directory.path().join(SECOND_REVIEW_FILE), "after\n")
        .expect("second review file");
    let head_oid = commit_hotspot_review(&repository);
    let inventory = ReviewAnalysisInventory {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account".to_owned(),
            provider_repository_id: "repository".to_owned(),
            pull_request_id: "request".to_owned(),
            base_oid,
            head_oid,
        },
        completeness: ReviewInventoryCompleteness::Complete,
        files: [FIRST_REVIEW_FILE, SECOND_REVIEW_FILE]
            .into_iter()
            .enumerate()
            .map(|(index, path)| ReviewInventoryFile {
                id: format!("file-{index}"),
                path: path.to_owned(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            })
            .collect(),
    };
    let path = directory.path().to_str().expect("review repository path");
    let (baseline, _) = review_analysis::analyze_pull_request_with_rules_and_publication(
        path,
        &inventory,
        &ReviewOrderRuleTable::default(),
        &ReviewOrderRuleSource::Global,
        &mut |_, _, _, _| Ok(()),
        &mut |_| Ok("baseline".to_owned()),
        &mut |_| Ok(()),
    )
    .expect("baseline review analysis");
    assert_eq!(baseline.files.len(), inventory.files.len());
    let baseline_first = baseline
        .files
        .iter()
        .find(|file| file.path == FIRST_REVIEW_FILE)
        .expect("first baseline file");
    let baseline_second = baseline
        .files
        .iter()
        .find(|file| file.path == SECOND_REVIEW_FILE)
        .expect("second baseline file");
    assert!(baseline_first.ranking.order_rank < baseline_second.ranking.order_rank);
    let evidence = git_engine::exact_tree_to_tree_review_evidence(
        path,
        &inventory.scope.base_oid,
        &inventory.scope.head_oid,
    )
    .expect("local review evidence");
    let mut published = Vec::new();
    let (analysis, _) = analyze_with_repository_hotspots(
        path,
        &inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        ReviewHotspotWindow { analyzed_at: HOTSPOT_REVIEW_TIME, checkpoint: &|| Ok(()) },
        evidence.clone(),
        ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok("generation".to_owned()),
            publish: &mut |pages| {
                published.extend(pages);
                Ok(())
            },
        },
    )
    .expect("published review analysis");
    assert_eq!(analysis.files.len(), inventory.files.len());
    let published_files = published.iter().flat_map(|page| &page.files).collect::<Vec<_>>();
    assert_eq!(published_files.len(), inventory.files.len());
    assert!(!published_files.is_empty());
    let first = published_files
        .iter()
        .find(|file| file.path == FIRST_REVIEW_FILE)
        .expect("first published file");
    let second = published_files
        .iter()
        .find(|file| file.path == SECOND_REVIEW_FILE)
        .expect("second published file");
    assert!(second.ranking.order_rank < first.ranking.order_rank);
    std::fs::write(directory.path().join(".git/refs/heads/broken"), format!("{HEAD_OID}\n"))
        .expect("broken unrelated ref");
    assert!(git_engine::get_commit_graph(path).is_err());
    let mut published_summary = None;
    let (degraded, _) = analyze_with_repository_hotspots(
        path,
        &inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        ReviewHotspotWindow { analyzed_at: HOTSPOT_REVIEW_TIME, checkpoint: &|| Ok(()) },
        evidence,
        ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |partition| {
                published_summary = Some(partition.summary.clone());
                Ok("degraded-generation".to_owned())
            },
            publish: &mut |_| Ok(()),
        },
    )
    .expect("published review without hotspot history");
    assert_eq!(degraded.files.len(), inventory.files.len());
    assert!(degraded.summary.contains("Hotspot history unavailable:"));
    assert_eq!(published_summary, Some(degraded.summary));
}

struct NoHttp;

struct StatusOnlyHttp(AtomicUsize);

impl HttpTransport for StatusOnlyHttp {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let request_index = self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if request_index >= STATUS_FAILURE_REQUEST_INDEX {
                return Ok(HttpResponse {
                    status: StatusCode::OK,
                    headers: reqwest::header::HeaderMap::new(),
                    body: PROVIDER_READ_FAILURE.as_bytes().to_vec(),
                });
            }
            let body = if request.url().path().ends_with("/pipelines") {
                json!([])
            } else {
                assert!(request.url().path().ends_with("/statuses"));
                json!([{
                    "id": 7,
                    "name": "legacy-status",
                    "sha": HEAD_OID,
                    "status": "success",
                    "started_at": "2026-10-08T10:00:00Z",
                    "finished_at": "2026-10-08T10:01:00Z"
                }])
            };
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: reqwest::header::HeaderMap::new(),
                body: serde_json::to_vec(&body).expect("status response"),
            })
        })
    }
}

#[tokio::test]
async fn status_only_ci_history_produces_a_ready_insight() {
    let transport = Arc::new(StatusOnlyHttp(AtomicUsize::new(0)));
    let (adapter, repository, request) = gitlab_ci_fixture(transport.clone());
    let attempts = head_attempts(&adapter, &repository, &request).await.expect("statuses").attempts;
    assert_eq!(transport.0.load(Ordering::SeqCst), 2);
    assert_eq!(attempts.len(), 1);
    let report = workspace_runtime::ci_insights::analyze("repository", "feature", &attempts)
        .expect("insight");
    let CiInsights::Ready(report) = report else { panic!("status history must be ready") };
    assert_eq!(report.observed_attempts, 1);
    assert_eq!(report.checks.len(), 1);
    assert_eq!(report.checks[0].name, "legacy-status");
    let Err(status_failure) = head_attempts(&adapter, &repository, &request).await else {
        panic!("status failure must stay typed")
    };
    assert!(matches!(status_failure, CiInsightReadFailure::Error(Error::Validation { .. })));
    let Err(pipeline_failure) = head_attempts(&adapter, &repository, &request).await else {
        panic!("pipeline failure must stay typed")
    };
    assert!(matches!(pipeline_failure, CiInsightReadFailure::Error(Error::Validation { .. })));
}

fn gitlab_ci_fixture(
    transport: Arc<dyn HttpTransport>,
) -> (Adapter, RepositoryIdentity, ChangeRequest) {
    let api = InstanceOrigin::parse("https://gitlab.com/api/v4").expect("API origin");
    let web = InstanceOrigin::parse("https://gitlab.com").expect("web origin");
    let kind = providers::contract::identity::ProviderKind::GitLab;
    let instance = ProviderInstance::new(kind, Deployment::Cloud, api.clone(), web);
    let scope = AccountScope::new(instance, AccountId::new("fixture").expect("account name"));
    let repository = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").expect("repository path"),
    );
    let credential = BoundCredential::new(
        scope,
        api,
        AuthScheme::default_for(kind),
        ApiToken::new("fixture-token").expect("token"),
    )
    .expect("credential");
    let adapter = Adapter::GitLab(Box::new(
        GitlabAdapter::new(
            ApiClient::new(credential, transport, SpendCaller::ManualRefresh).expect("client"),
        )
        .expect("adapter"),
    ));
    let timestamp = Timestamp::from_epoch_seconds(1).expect("timestamp");
    let anchor = BranchAnchor {
        repository_id: Some(RemoteRepositoryId::from_number(42)),
        full_path: Some("group/project".to_owned()),
        ref_name: "feature".to_owned(),
        commit_oid: Some(HEAD_OID.to_owned()),
    };
    let request = ChangeRequest {
        id: "7".to_owned(),
        number: 7,
        title: "Status only".to_owned(),
        body: String::new(),
        state: ChangeRequestState::Open,
        draft: false,
        author: "fixture".to_owned(),
        source: anchor.clone(),
        target: anchor,
        from_fork: false,
        head_oid: HEAD_OID.to_owned(),
        base_oid: Some(BASE_OID.to_owned()),
        changed_files: Some(1),
        commit_count: None,
        web_url: "https://gitlab.com/group/project/-/merge_requests/7".to_owned(),
        created_at: timestamp.clone(),
        updated_at: timestamp,
        native_stack: None,
    };
    (adapter, repository, request)
}

struct DeletedPipelineJobsHttp(AtomicUsize);

impl HttpTransport for DeletedPipelineJobsHttp {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let path = request.url().path().to_owned();
        Box::pin(async move {
            let (status, body) = if path.ends_with("/pipelines") {
                (
                    StatusCode::OK,
                    json!([{"id": DELETED_PIPELINE_ID, "sha": HEAD_OID, "status": "success"}]),
                )
            } else {
                assert!(path.ends_with(DELETED_PIPELINE_JOBS_PATH));
                (StatusCode::NOT_FOUND, json!({"message": "pipeline deleted"}))
            };
            Ok(HttpResponse {
                status,
                headers: reqwest::header::HeaderMap::new(),
                body: serde_json::to_vec(&body).expect("pipeline response"),
            })
        })
    }
}

#[tokio::test]
async fn deleted_gitlab_pipeline_jobs_leave_ci_history_incomplete() {
    let transport = Arc::new(DeletedPipelineJobsHttp(AtomicUsize::new(0)));
    let (adapter, repository, request) = gitlab_ci_fixture(transport.clone());
    let result = head_attempts(&adapter, &repository, &request).await;
    assert_eq!(transport.0.load(Ordering::SeqCst), 2);
    assert!(matches!(
        result,
        Err(CiInsightReadFailure::Error(Error::ProviderResponse { status_code, .. }))
            if status_code == StatusCode::NOT_FOUND.as_u16()
    ));
}

impl HttpTransport for NoHttp {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async { panic!("repository resolution must not make an HTTP request") })
    }
}

struct MissingRepositoryHttp {
    status: StatusCode,
    requests: AtomicUsize,
}

impl HttpTransport for MissingRepositoryHttp {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let status = self.status;
        Box::pin(async move {
            Ok(HttpResponse {
                status,
                headers: reqwest::header::HeaderMap::new(),
                body: b"{}".to_vec(),
            })
        })
    }
}

#[tokio::test]
async fn ci_insights_deleted_provider_repository_is_unavailable() {
    let cases = [(StatusCode::NOT_FOUND, true), (StatusCode::FORBIDDEN, false)];
    assert!(cases.len() >= 2);
    for (status, missing) in cases {
        let directory = tempfile::tempdir().expect("store directory");
        let sql = Arc::new(
            store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
        );
        let service =
            ProviderService::new(Arc::clone(&sql), Arc::clone(&sql), SpendCaller::ManualRefresh)
                .expect("provider service");
        let kind = providers::contract::identity::ProviderKind::GitHub;
        let api = InstanceOrigin::parse(API_ORIGIN).expect("API origin");
        let web = InstanceOrigin::parse(WEB_ORIGIN).expect("web origin");
        let instance = ProviderInstance::new(kind, Deployment::Cloud, api.clone(), web);
        let scope =
            AccountScope::new(instance, AccountId::new(REMOTE_ACCOUNT_ID).expect("remote account"));
        let credential = BoundCredential::new(
            scope,
            api,
            AuthScheme::default_for(kind),
            ApiToken::new("fixture-token").expect("token"),
        )
        .expect("bound credential");
        let transport = Arc::new(MissingRepositoryHttp { status, requests: AtomicUsize::new(0) });
        let adapter = Adapter::GitHub(Box::new(
            GithubAdapter::new(
                ApiClient::new(credential, transport.clone(), SpendCaller::ManualRefresh)
                    .expect("client"),
            )
            .expect("adapter"),
        ));
        let connection = Arc::new(Connection::new(
            shared_types::provider::ProviderAccount {
                connection_id: CONNECTION_ID.to_owned(),
                kind: ProviderKind::GitHub,
                deployment: shared_types::provider::ProviderDeployment::Cloud,
                account_id: REMOTE_ACCOUNT_ID.to_owned(),
                login: "fixture".to_owned(),
                api_origin: API_ORIGIN.to_owned(),
                web_origin: WEB_ORIGIN.to_owned(),
                server_version: None,
            },
            adapter,
            true,
        ));
        service
            .install_test_connection(connection, store::RecordId::generate().expect("account id"))
            .await;
        let (cache, _) = store::open_cache_store(
            &directory.path().join(CACHE_DIRECTORY),
            &store::CacheInstance::gui(),
        )
        .expect("cache store");
        let report = gitvane_core::ci_insights::collect(
            &service,
            &cache,
            ProviderRepository {
                connection_id: CONNECTION_ID.to_owned(),
                remote_id: REMOTE_ID.to_owned(),
                full_path: FULL_PATH.to_owned(),
                web_url: String::new(),
                can_write: false,
            },
            7,
        )
        .await;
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

#[derive(Clone, Copy)]
enum LateMissingCase {
    RepositoryDisappears,
    PullRequestDeleted,
    CheckDeleted,
    ForkDisappears,
}

struct LateMissingHttp {
    case: LateMissingCase,
    repository_reads: AtomicUsize,
    fork_reads: AtomicUsize,
    resource_reads: AtomicUsize,
}

impl HttpTransport for LateMissingHttp {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let path = request.url().path().to_owned();
        let (status, body) = if path == CI_REPOSITORY_PATH {
            let count = self.repository_reads.fetch_add(1, Ordering::SeqCst);
            if matches!(self.case, LateMissingCase::RepositoryDisappears)
                && count >= CI_REPOSITORY_READS_BEFORE_LOSS
            {
                (StatusCode::NOT_FOUND, json!({"message": "repository missing"}))
            } else {
                (
                    StatusCode::OK,
                    json!({
                        "id": 42,
                        "full_name": FULL_PATH,
                        "fork": false,
                        "default_branch": "main",
                        "html_url": "https://github.com/fixture/repository"
                    }),
                )
            }
        } else if path == CI_REQUEST_PATH {
            self.resource_reads.fetch_add(1, Ordering::SeqCst);
            if matches!(self.case, LateMissingCase::PullRequestDeleted) {
                (StatusCode::NOT_FOUND, json!({"message": "pull request missing"}))
            } else {
                let source_repository = if matches!(self.case, LateMissingCase::ForkDisappears) {
                    json!({"id": 43, "full_name": "fixture/fork"})
                } else {
                    json!({"id": 42, "full_name": FULL_PATH})
                };
                (
                    StatusCode::OK,
                    json!({
                        "id": 7,
                        "number": CI_REQUEST_NUMBER,
                        "title": "CI fixture",
                        "body": "",
                        "state": "open",
                        "draft": false,
                        "user": {"login": "fixture"},
                        "head": {"repo": source_repository, "ref": "feature", "sha": HEAD_OID},
                        "base": {"repo": {"id": 42, "full_name": FULL_PATH}, "ref": "main", "sha": BASE_OID},
                        "html_url": "https://github.com/fixture/repository/pull/7",
                        "created_at": "2026-10-08T10:00:00Z",
                        "updated_at": "2026-10-08T10:00:00Z"
                    }),
                )
            }
        } else if path == CI_COMMITS_PATH {
            self.resource_reads.fetch_add(1, Ordering::SeqCst);
            if matches!(self.case, LateMissingCase::RepositoryDisappears) {
                (StatusCode::NOT_FOUND, json!({"message": "commit listing missing"}))
            } else {
                (StatusCode::OK, json!([{"sha": HEAD_OID}]))
            }
        } else if path == CI_FORK_PATH {
            self.fork_reads.fetch_add(1, Ordering::SeqCst);
            (StatusCode::NOT_FOUND, json!({"message": "fork missing"}))
        } else if path.ends_with("/check-runs") {
            self.resource_reads.fetch_add(1, Ordering::SeqCst);
            (StatusCode::NOT_FOUND, json!({"message": "check run missing"}))
        } else {
            panic!("unexpected CI provider path: {path}");
        };
        Box::pin(async move {
            Ok(HttpResponse {
                status,
                headers: reqwest::header::HeaderMap::new(),
                body: serde_json::to_vec(&body).expect("CI provider response"),
            })
        })
    }
}

async fn collect_late_missing_ci(transport: Arc<LateMissingHttp>) -> Result<CiInsights, Error> {
    let directory = tempfile::tempdir().expect("store directory");
    let sql = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let service =
        ProviderService::new(Arc::clone(&sql), Arc::clone(&sql), SpendCaller::ManualRefresh)
            .expect("service");
    let kind = providers::contract::identity::ProviderKind::GitHub;
    let api = InstanceOrigin::parse(API_ORIGIN).expect("API origin");
    let web = InstanceOrigin::parse(WEB_ORIGIN).expect("web origin");
    let instance = ProviderInstance::new(kind, Deployment::Cloud, api.clone(), web);
    let scope = AccountScope::new(instance, AccountId::new(REMOTE_ACCOUNT_ID).expect("account"));
    let credential = BoundCredential::new(
        scope,
        api,
        AuthScheme::default_for(kind),
        ApiToken::new("fixture-token").expect("token"),
    )
    .expect("credential");
    let adapter = Adapter::GitHub(Box::new(
        GithubAdapter::new(
            ApiClient::new(credential, transport, SpendCaller::ManualRefresh).expect("client"),
        )
        .expect("adapter"),
    ));
    let connection = Arc::new(Connection::new(
        shared_types::provider::ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: shared_types::provider::ProviderDeployment::Cloud,
            account_id: REMOTE_ACCOUNT_ID.to_owned(),
            login: "fixture".to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        adapter,
        true,
    ));
    service
        .install_test_connection(connection, store::RecordId::generate().expect("account id"))
        .await;
    let (cache, _) = store::open_cache_store(
        &directory.path().join(CACHE_DIRECTORY),
        &store::CacheInstance::gui(),
    )
    .expect("cache store");
    gitvane_core::ci_insights::collect(
        &service,
        &cache,
        ProviderRepository {
            connection_id: CONNECTION_ID.to_owned(),
            remote_id: REMOTE_ID.to_owned(),
            full_path: FULL_PATH.to_owned(),
            web_url: String::new(),
            can_write: false,
        },
        CI_REQUEST_NUMBER,
    )
    .await
}

#[tokio::test]
async fn ci_insights_reprobes_repository_after_later_commit_read_misses() {
    let transport = Arc::new(LateMissingHttp {
        case: LateMissingCase::RepositoryDisappears,
        repository_reads: AtomicUsize::new(0),
        fork_reads: AtomicUsize::new(0),
        resource_reads: AtomicUsize::new(0),
    });
    let report = collect_late_missing_ci(Arc::clone(&transport)).await.expect("typed result");
    assert_eq!(transport.repository_reads.load(Ordering::SeqCst), 3);
    assert_eq!(transport.resource_reads.load(Ordering::SeqCst), 2);
    assert_eq!(
        report,
        CiInsights::Unavailable {
            reason: shared_types::CiInsightsUnavailableReason::RepositoryUnavailable,
        }
    );
}

#[tokio::test]
async fn ci_insights_deleted_pr_with_existing_repository_is_incomplete() {
    let transport = Arc::new(LateMissingHttp {
        case: LateMissingCase::PullRequestDeleted,
        repository_reads: AtomicUsize::new(0),
        fork_reads: AtomicUsize::new(0),
        resource_reads: AtomicUsize::new(0),
    });
    let report = collect_late_missing_ci(Arc::clone(&transport)).await.expect("typed result");
    assert_eq!(transport.repository_reads.load(Ordering::SeqCst), 3);
    assert_eq!(transport.resource_reads.load(Ordering::SeqCst), 1);
    assert_eq!(
        report,
        CiInsights::Unavailable {
            reason: shared_types::CiInsightsUnavailableReason::HistoryIncomplete,
        }
    );
}

#[tokio::test]
async fn ci_insights_deleted_check_with_existing_repository_is_incomplete() {
    let transport = Arc::new(LateMissingHttp {
        case: LateMissingCase::CheckDeleted,
        repository_reads: AtomicUsize::new(0),
        fork_reads: AtomicUsize::new(0),
        resource_reads: AtomicUsize::new(0),
    });
    let report = collect_late_missing_ci(Arc::clone(&transport)).await.expect("typed result");
    assert_eq!(transport.repository_reads.load(Ordering::SeqCst), 3);
    assert_eq!(transport.resource_reads.load(Ordering::SeqCst), 3);
    assert_eq!(
        report,
        CiInsights::Unavailable {
            reason: shared_types::CiInsightsUnavailableReason::HistoryIncomplete,
        }
    );
}

#[tokio::test]
async fn ci_insights_missing_fork_after_resolution_is_unavailable() {
    let transport = Arc::new(LateMissingHttp {
        case: LateMissingCase::ForkDisappears,
        repository_reads: AtomicUsize::new(0),
        fork_reads: AtomicUsize::new(0),
        resource_reads: AtomicUsize::new(0),
    });
    let report = collect_late_missing_ci(Arc::clone(&transport)).await.expect("typed result");
    assert_eq!(transport.repository_reads.load(Ordering::SeqCst), 3);
    assert_eq!(transport.fork_reads.load(Ordering::SeqCst), 2);
    assert_eq!(transport.resource_reads.load(Ordering::SeqCst), 2);
    assert_eq!(
        report,
        CiInsights::Unavailable {
            reason: shared_types::CiInsightsUnavailableReason::RepositoryUnavailable,
        }
    );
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
    let result = resolve_review_pull_request_id(&review(0), &store, &provider).await;
    assert!(matches!(result, Err(Error::Validation { .. })));
    let (cache, _) = store::open_cache_store(
        &directory.path().join(CACHE_DIRECTORY),
        &store::CacheInstance::gui(),
    )
    .expect("cache store");
    let report = gitvane_core::ci_insights::collect(
        &provider,
        &cache,
        ProviderRepository {
            connection_id: CONNECTION_ID.to_owned(),
            remote_id: REMOTE_ID.to_owned(),
            full_path: FULL_PATH.to_owned(),
            web_url: String::new(),
            can_write: false,
        },
        7,
    )
    .await;
    assert!(matches!(report, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn cached_analysis_reads_and_progress_reject_out_of_range_review() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("provider service");
    let review = review(0);
    let manifest = get_review_analysis_manifest(&review, &store, &provider).await;
    let page = get_review_analysis_page(&review, 0, &store, &provider).await;
    let progress = get_review_precompute_progress(
        &review,
        HEAD_OID,
        &store,
        &provider,
        &ReviewPrecomputeQueue::default(),
    )
    .await;
    assert!(matches!(manifest, Err(Error::Validation { .. })));
    assert!(matches!(page, Err(Error::Validation { .. })));
    assert!(matches!(progress, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn rank_inbox_with_no_connected_accounts_returns_empty_ranking() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"),
    );
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("provider service");
    let ranking = rank_pull_request_inbox(&store, &provider).await.expect("inbox ranking");
    assert!(ranking.rows.is_empty());
    assert!(ranking.accounts.is_empty());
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
        ranking: ReviewNodeRanking::unmeasured(0, &ReviewOrderRuleTable::default()),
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
    store.upsert_provider_repository(repository.clone()).await.expect("repository stored");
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
    store.upsert_repository(local.clone()).await.expect("local repository stored");
    store.persist_repository_provider_link(local, repository, 1).await.expect("repository linked");
    (directory, store, repository_id, git_dir)
}

struct LinkedFetchHttp(AtomicUsize);

impl HttpTransport for LinkedFetchHttp {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let body = match request.url().path() {
            "/api/v3/repos/fixture/repository" => json!({
                "id": 42, "full_name": FULL_PATH, "fork": false,
                "html_url": "https://127.0.0.1/fixture/repository",
            }),
            "/api/v3/repos/fixture/repository/pulls/7" => json!({
                "id": 900, "number": 7, "title": "fixture review", "body": "",
                "state": "open", "user": { "login": "fixture" },
                "head": { "repo": { "id": 42, "full_name": FULL_PATH },
                    "ref": "feature", "sha": FETCH_HEAD_OID },
                "base": { "repo": { "id": 42, "full_name": FULL_PATH },
                    "ref": "main", "sha": BASE_OID },
                "html_url": "https://127.0.0.1/fixture/repository/pull/7",
                "created_at": FIXTURE_TIMESTAMP, "updated_at": FIXTURE_TIMESTAMP,
            }),
            path => panic!("unexpected review fetch request: {path}"),
        };
        Box::pin(async move {
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: reqwest::header::HeaderMap::new(),
                body: serde_json::to_vec(&body).expect("review fetch JSON"),
            })
        })
    }
}

// see NGG-4270: a missing PR head must reach the clone's SSH transport
// without requiring the managed HTTPS credential source or an account login.
#[tokio::test]
async fn linked_review_fetch_uses_the_repository_remote_without_account_login() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let app_dir = directory.path().join(STORE_DIRECTORY);
    let store = Arc::new(store::open_app_sql_store(&app_dir).expect("sql store"));
    let account_id = store::RecordId::generate().expect("account id");
    let repository_id = store::RecordId::generate().expect("repository id");
    let pull_request_id = store::RecordId::generate().expect("pull request id");
    let account = store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::SelfHosted,
        host: store::ProviderHost::parse(FETCH_HOST).expect("host"),
        origin: InstanceOrigin::parse(FETCH_WEB_ORIGIN).expect("origin").canonical(),
        remote_account_id: REMOTE_ACCOUNT_ID.to_owned(),
        credential_reference: store::CredentialReference::parse(CREDENTIAL_REFERENCE)
            .expect("credential reference"),
        login: None,
    };
    store.upsert_provider_account(account.clone()).await.expect("account stored");
    let repository = store::ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    };
    store.upsert_provider_repository(repository.clone()).await.expect("repository stored");
    let pull_request = store::PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id: repository_id.clone(),
        remote_pull_request_id: REMOTE_PULL_REQUEST_ID.to_owned(),
        number: 7,
        title: "fixture review".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(FETCH_HEAD_OID).expect("head"),
        fetched_at: 1,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    };
    store.upsert_pull_request(pull_request).await.expect("pull request stored");
    let source = directory.path().join("source");
    let source_repository = git2::Repository::init(&source).expect("source repository");
    let tree_id = source_repository
        .treebuilder(None)
        .expect("tree builder")
        .write()
        .expect("empty tree written");
    let tree = source_repository.find_tree(tree_id).expect("tree found");
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").expect("signature");
    let base_oid = source_repository
        .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
        .expect("present commit")
        .to_string();

    let checkout = directory.path().join("checkout");
    let checkout_repository =
        git2::Repository::clone(source.to_str().expect("source path"), &checkout)
            .expect("legitimate local clone");
    assert!(
        checkout_repository.find_commit(git2::Oid::from_str(&base_oid).expect("base oid")).is_ok()
    );
    assert_eq!(
        checkout_repository
            .find_commit(git2::Oid::from_str(FETCH_HEAD_OID).expect("head oid"))
            .expect_err("PR head must require fetching")
            .code(),
        git2::ErrorCode::NotFound,
    );
    let listener = tokio::net::TcpListener::bind((FETCH_HOST, 0)).await.expect("SSH listener");
    let remote_url =
        format!("ssh://git@{}/{FULL_PATH}.git", listener.local_addr().expect("SSH address"));
    checkout_repository.remote_set_url("origin", &remote_url).expect("SSH origin");
    let local = store::RepositoryRecord {
        id: store::RecordId::generate().expect("local repository id"),
        canonical_git_dir: store::LocalDirectoryPath::parse(
            checkout_repository
                .path()
                .canonicalize()
                .expect("canonical Git directory")
                .to_str()
                .expect("Git directory"),
        )
        .expect("local directory"),
        display_name: "checkout".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    store.upsert_repository(local.clone()).await.expect("local repository stored");
    store.persist_repository_provider_link(local, repository, 1).await.expect("repository linked");
    let ssh_listener = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let (mut stream, _) = listener.accept().await.expect("SSH connection");
        stream.write_all(b"SSH-2.0-fixture\r\n").await.expect("SSH banner");
    });

    let admission_scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&checkout).expect("checkout identity");
    admission_scope
        .grant_repository_identity(identity, &checkout, GrantSource::UserDialog)
        .expect("checkout granted");

    let kind = providers::contract::identity::ProviderKind::GitHub;
    let api = InstanceOrigin::parse(FETCH_API_ORIGIN).expect("API origin");
    let web = InstanceOrigin::parse(FETCH_WEB_ORIGIN).expect("web origin");
    let instance = ProviderInstance::new(kind, Deployment::SelfHosted, api.clone(), web);
    let provider_scope =
        AccountScope::new(instance, AccountId::new(REMOTE_ACCOUNT_ID).expect("remote account"));
    let credential = BoundCredential::new(
        provider_scope,
        api,
        AuthScheme::default_for(kind),
        ApiToken::new("fixture-token").expect("token"),
    )
    .expect("bound credential");
    let transport = Arc::new(LinkedFetchHttp(AtomicUsize::new(0)));
    let adapter = Adapter::GitHub(Box::new(
        GithubAdapter::new(
            ApiClient::new(credential, transport.clone(), SpendCaller::ManualRefresh)
                .expect("client"),
        )
        .expect("adapter"),
    ));
    let connection = Arc::new(Connection::new(
        shared_types::provider::ProviderAccount {
            connection_id: FETCH_CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: shared_types::provider::ProviderDeployment::SelfHosted,
            account_id: REMOTE_ACCOUNT_ID.to_owned(),
            login: String::new(),
            api_origin: FETCH_API_ORIGIN.to_owned(),
            web_origin: FETCH_WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        adapter,
        true,
    ));
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("provider service");
    provider.install_test_connection(connection, account_id).await;
    let result = tokio::time::timeout(
        FETCH_TIMEOUT,
        start_review_analysis(
            WorkspaceReview {
                connection_id: FETCH_CONNECTION_ID.to_owned(),
                remote_id: REMOTE_ID.to_owned(),
                full_path: FULL_PATH.to_owned(),
                number: 7,
            },
            app_dir,
            &store,
            &provider,
            admission_scope,
            ReviewObservers { progress: Arc::new(|_| Ok(())), pages: None },
            None,
        ),
    )
    .await
    .expect("review fetch completed");
    ssh_listener.abort();
    assert_eq!(transport.0.load(Ordering::SeqCst), 2);
    assert!(
        matches!(
            &result,
            Err(Error::Transport { host, .. } | Error::MissingCredential { host, .. })
                if host == FETCH_HOST
        ) || matches!(&result, Err(Error::RemoteTransport { .. })),
        "{:?}",
        result.as_ref().err()
    );
}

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

#[tokio::test]
async fn unavailable_or_incomplete_linked_worktrees_use_managed_repository() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let app_dir = directory.path().join(STORE_DIRECTORY);
    let store = Arc::new(store::open_app_sql_store(&app_dir).expect("sql store"));
    let account_id = store::RecordId::generate().expect("account id");
    let repository_id = store::RecordId::generate().expect("repository id");
    let pull_request_id = store::RecordId::generate().expect("pull request id");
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
    store.upsert_provider_account(account.clone()).await.expect("account stored");
    let repository = store::ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    };
    store.upsert_provider_repository(repository.clone()).await.expect("repository stored");
    let pull_request = store::PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id: repository_id.clone(),
        remote_pull_request_id: "900".to_owned(),
        number: 7,
        title: "fixture review".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(HEAD_OID).expect("head"),
        fetched_at: 1,
        base_oid: Some(store::CommitOid::parse(BASE_OID).expect("base")),
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),

        display: Default::default(),
    };
    store.upsert_pull_request(pull_request.clone()).await.expect("pull request stored");
    let checkout = directory.path().join("checkout");
    git2::Repository::init(&checkout).expect("local repository");
    let git_dir = git_engine::repository_identity(checkout.to_str().expect("checkout path"))
        .expect("repository identity");
    let local_id = store::RecordId::generate().expect("local repository id");
    let local = store::RepositoryRecord {
        id: local_id.clone(),
        canonical_git_dir: store::LocalDirectoryPath::parse(
            git_dir.to_str().expect("git directory"),
        )
        .expect("local path"),
        display_name: "checkout".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    store.upsert_repository(local.clone()).await.expect("local repository stored");
    store
        .persist_repository_provider_link(local, repository.clone(), 1)
        .await
        .expect("repository linked");
    let kind = providers::contract::identity::ProviderKind::GitHub;
    let api = InstanceOrigin::parse(API_ORIGIN).expect("API origin");
    let web = InstanceOrigin::parse(WEB_ORIGIN).expect("web origin");
    let instance = ProviderInstance::new(kind, Deployment::Cloud, api.clone(), web);
    let provider_scope =
        AccountScope::new(instance, AccountId::new(REMOTE_ACCOUNT_ID).expect("remote account"));
    let credential = BoundCredential::new(
        provider_scope.clone(),
        api,
        AuthScheme::default_for(kind),
        ApiToken::new("fixture-token").expect("token"),
    )
    .expect("bound credential");
    let adapter = Adapter::GitHub(Box::new(
        GithubAdapter::new(
            ApiClient::new(credential, Arc::new(NoHttp), SpendCaller::ManualRefresh)
                .expect("client"),
        )
        .expect("adapter"),
    ));
    let connection = Arc::new(Connection::new(
        shared_types::provider::ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: shared_types::provider::ProviderDeployment::Cloud,
            account_id: REMOTE_ACCOUNT_ID.to_owned(),
            login: "fixture".to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        adapter,
        true,
    ));
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("provider service");
    provider.install_test_connection(connection, account_id.clone()).await;
    let mut scope = ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: account_id.as_str().to_owned(),
        provider_repository_id: repository_id.as_str().to_owned(),
        pull_request_id: pull_request_id.as_str().to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        Arc::new(RepositoryScope::default()),
    )
    .await
    .expect("repository resolved");
    assert!(matches!(selected, Some(ReviewFileRepository::Managed { .. })));

    let stale = directory.path().join("stale-worktree");
    std::fs::write(&stale, "unreadable repository path").expect("stale path");
    let worktree_id = store::RecordId::generate().expect("worktree id");
    store
        .upsert_worktree(store::WorktreeRecord {
            id: worktree_id.clone(),
            repository_id: local_id.clone(),
            last_known_path: store::LocalDirectoryPath::parse(
                stale.to_str().expect("stale path text"),
            )
            .expect("stored stale path"),
            last_seen_at: 1,
            presence: store::WorktreePresence::Present,
        })
        .await
        .expect("stale worktree stored");
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        Arc::new(RepositoryScope::default()),
    )
    .await
    .expect("stale path falls back");
    assert!(matches!(selected, Some(ReviewFileRepository::Managed { .. })));

    let other = directory.path().join("other-repository");
    git2::Repository::init(&other).expect("other repository");
    store
        .upsert_worktree(store::WorktreeRecord {
            id: worktree_id,
            repository_id: local_id,
            last_known_path: store::LocalDirectoryPath::parse(
                other.to_str().expect("other path text"),
            )
            .expect("stored other path"),
            last_seen_at: 2,
            presence: store::WorktreePresence::Present,
        })
        .await
        .expect("other worktree stored");
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        Arc::new(RepositoryScope::default()),
    )
    .await
    .expect("mismatched path falls back");
    assert!(matches!(selected, Some(ReviewFileRepository::Managed { .. })));

    let admission_scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&checkout).expect("checkout identity");
    admission_scope
        .grant_repository_identity(identity, &checkout, GrantSource::UserDialog)
        .expect("selected checkout granted");
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        Arc::clone(&admission_scope),
    )
    .await
    .expect("admitted checkout resolved");
    assert!(matches!(selected, Some(ReviewFileRepository::Managed { .. })));

    let checkout_repository = git2::Repository::open(&checkout).expect("checkout reopened");
    let tree_id = checkout_repository.index().expect("checkout index").write_tree().expect("tree");
    let tree = checkout_repository.find_tree(tree_id).expect("tree found");
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").expect("signature");
    let base = checkout_repository
        .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
        .expect("base commit");
    let base_commit = checkout_repository.find_commit(base).expect("base found");
    let head = checkout_repository
        .commit(Some("HEAD"), &signature, &signature, "head", &tree, &[&base_commit])
        .expect("head commit");
    scope.base_oid = base.to_string();
    scope.head_oid = head.to_string();
    let selected = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_dir,
        &store,
        &provider,
        admission_scope,
    )
    .await
    .expect("complete checkout resolved");
    assert!(matches!(selected, Some(ReviewFileRepository::Linked { .. })));
}
