use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use super::*;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    dto::{ChangedFile, FileChangeKind},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    },
};
use providers::github::GithubAdapter;
use providers::review_capture::{
    CapturedReviewFile, ProviderReviewCapture as CapturedReview, ReviewCaptureIdentity,
    ReviewCaptureOutcome, ReviewCaptureRefusal, ReviewCaptureTuple, ReviewComparisonBaseSource,
    ReviewComparisonCandidate, ReviewInventoryCountProvenance, ReviewInventoryProvenance,
    ReviewInventoryTruncation, ReviewPatchCoverage, ReviewPatchProvenance,
};
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult, origin::InstanceOrigin,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::{Error, ReviewCaptureRejection};
use shared_types::{
    AppSettings, DEFAULT_MAX_SYMBOL_FANOUT, InboxSignalValue, MAX_REVIEW_ANALYSIS_CHUNK_BYTES,
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewDensity, ReviewInventoryCompleteness,
    ReviewInventoryFile, ReviewNodeExpansion, ReviewNodeId, ReviewOrderRuleOverride,
    ReviewOrderRuleTable, SetReviewDensityRequest, SetReviewNodeExpandedRequest,
    provider::{ProviderAccount, ProviderDeployment, ProviderKind as DtoProviderKind},
};
use store::{
    CommitOid, CredentialReference, LocalDirectoryPath, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, PullRequestInboxBucket, PullRequestInboxListing, PullRequestInboxRow,
    PullRequestRecord, PullRequestState, RecordId, RepositoryRecord, StoredDeployment,
    StoredProviderKind,
};
use workspace_runtime::review_precompute::ReviewPrecomputeStatus;

use crate::ipc::dispatch::{
    GrantSource, grant_repository_to_scope, remove_repository_grant,
    repository_identity_from_directory,
};

use crate::error::refusal::{
    IpcRefusal, IpcReviewCaptureRefusal, IpcReviewOrderRuleSource, IpcReviewOrderRulesRefusal,
};
use crate::error::{IpcError, IpcErrorCode};
use crate::provider_commands::Connection;
use gitvane_core::provider_adapter::Adapter;

const ACCOUNT_ID: &str = "fixture-account";
const REMOTE_REPOSITORY_ID: &str = "42";
const UNRELATED_REMOTE_REPOSITORY_ID: &str = "43";
const REMOTE_PULL_REQUEST_ID: &str = "900";
const REMOTE_PULL_REQUEST_NUMERIC_ID: u64 = 900;
const PULL_REQUEST_NUMBER: i32 = 7;
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TARGET_TIP_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";
const ABBREVIATED_OID_LENGTH: usize = 8;
const MINIMUM_LARGE_REVIEW_FILES: usize = 3_001;
const STARTUP_REPOSITORY_COUNT: usize = 2;
const MISSING_FIXTURE_ANALYSIS: &str = "fixture review analysis is unavailable";
const DISCONNECTED_ACCOUNT_ID: &str = "00000000000000000000000000000000";
const HEAD_FILE: &str = "HEAD";
const RELINK_TIMESTAMP_INCREMENT: i64 = 1;
const RELINK_RECONCILIATION_DIGEST: &str =
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

async fn analyze_pull_request_manifest_impl(
    review: WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    credentials: &Arc<dyn RepositoryCredentials>,
    service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
) -> Result<ReviewAnalysisManifest, IpcError> {
    let scope =
        run_review_analysis(review, store, provider, credentials, service, progress, None).await?;
    store
        .get_review_analysis_manifest(scope)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found(MISSING_FIXTURE_ANALYSIS))
}
async fn load_analysis(
    store: &store::SqlStore,
    scope: ReviewAnalysisScope,
) -> Result<Option<ReviewAnalysis>, Error> {
    let Some(manifest) = store.get_review_analysis_manifest(scope.clone()).await? else {
        return Ok(None);
    };
    let mut pages = Vec::with_capacity(manifest.stack_ids.len());
    for ordinal in 0..manifest.stack_ids.len() {
        let ordinal = u32::try_from(ordinal).expect("page ordinal fits");
        let page =
            store.get_review_analysis_page(scope.clone(), ordinal).await?.ok_or_else(|| {
                Error::Validation { reason: "review analysis page is missing".to_owned() }
            })?;
        pages.push(page);
    }
    ReviewAnalysis::from_pages(manifest, pages).map(Some)
}

type CaptureCorruption = Box<dyn Fn(&mut CapturedReview)>;
type CaptureRejectionClause = (ReviewCaptureRejection, CaptureCorruption);

enum CachedReviewAnalysis {
    Fresh(Box<ReviewAnalysis>),
    Stale,
    Absent,
}

async fn published_review_analysis(
    target: &ResolvedReviewTarget,
    table: &ReviewOrderRuleTable,
    store: &store::SqlStore,
) -> Result<CachedReviewAnalysis, IpcError> {
    let Some(scope) =
        store.current_review_analysis_scope(selector(target)).await.map_err(IpcError::from)?
    else {
        return Ok(CachedReviewAnalysis::Absent);
    };
    let Some(manifest) =
        store.get_review_analysis_manifest(scope.clone()).await.map_err(IpcError::from)?
    else {
        return Ok(CachedReviewAnalysis::Absent);
    };
    if manifest.order_rule_digest != table.digest() {
        return Ok(CachedReviewAnalysis::Stale);
    }
    load_analysis(store, scope)
        .await
        .map_err(IpcError::from)?
        .map(|analysis| CachedReviewAnalysis::Fresh(Box::new(analysis)))
        .ok_or_else(|| {
            IpcError::from(Error::Validation {
                reason: "review analysis disappeared during page lookup".to_owned(),
            })
        })
}

async fn get_review_analysis_impl(
    review: WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
) -> Result<Option<ReviewAnalysis>, IpcError> {
    send_review_progress(progress, ReviewRepositoryPhase::Resolving)?;
    let mut target = resolve_review_target(&review, store, provider).await?;
    let (table, _) = review_order_table_for(&target, store).await?;
    let cached = published_review_analysis(&target, &table, store).await?;
    let scope = match &cached {
        CachedReviewAnalysis::Fresh(analysis) => analysis.scope.clone(),
        CachedReviewAnalysis::Stale | CachedReviewAnalysis::Absent => {
            match store
                .current_review_analysis_scope(selector(&target))
                .await
                .map_err(IpcError::from)?
            {
                Some(scope) => scope,
                None => cached_scope(&target)?,
            }
        }
    };
    let connection =
        provider.review_capture_connection(&review.connection_id).await.map_err(IpcError::from)?;
    prepare_repository(&mut target, &connection, scope, service, Some(progress), None).await?;
    revalidate_repository(&review, &target, store, provider).await?;
    send_review_progress(progress, ReviewRepositoryPhase::Complete)?;
    match cached {
        CachedReviewAnalysis::Fresh(analysis) => Ok(Some(*analysis)),
        CachedReviewAnalysis::Stale | CachedReviewAnalysis::Absent => Ok(None),
    }
}

struct FixtureRepositoryGrant {
    identity: String,
}

impl Drop for FixtureRepositoryGrant {
    fn drop(&mut self) {
        let removed = remove_repository_grant(&self.identity)
            .expect("fixture repository grant cleanup must complete");
        assert!(removed, "fixture repository grant must remain registered until cleanup");
    }
}

struct FixtureTransport;

impl HttpTransport for FixtureTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move { panic!("review capture fixture must not make an HTTP request") })
    }
}

struct FixtureCredentials;

impl git_engine::CredentialSource for FixtureCredentials {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> shared_errors::Result<git_engine::GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
}

struct FixtureRepositories;

impl git_engine::RepositoryCredentials for FixtureRepositories {
    fn for_repository(&self, _repository: &Path) -> Arc<dyn git_engine::CredentialSource> {
        Arc::new(FixtureCredentials)
    }
}

fn credentials() -> Arc<dyn git_engine::RepositoryCredentials> {
    Arc::new(FixtureRepositories)
}

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<String>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn paths(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    fn assert_paths(&self, expected: &[String]) {
        let actual = self.requests.lock().unwrap();
        assert_eq!(actual.as_slice(), expected);
        assert!(self.replies.lock().unwrap().is_empty(), "provider script not fully consumed");
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        self.requests.lock().unwrap().push(request.url().path().to_owned());
        Box::pin(async move {
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

fn response(value: Value) -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

fn scope() -> AccountScope {
    let api = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web = InstanceOrigin::parse("https://github.com").unwrap();
    let instance = ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api, web);
    AccountScope::new(instance, AccountId::new(ACCOUNT_ID).unwrap())
}

fn connection(scope: &AccountScope) -> Arc<Connection> {
    connection_with_transport(scope, Arc::new(FixtureTransport))
}

fn connection_with_transport<T: HttpTransport + 'static>(
    scope: &AccountScope,
    transport: Arc<T>,
) -> Arc<Connection> {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    let client = ApiClient::new(credential, transport).unwrap();
    let adapter = Adapter::GitHub(GithubAdapter::new(client).unwrap());
    Arc::new(Connection::new(
        ProviderAccount {
            connection_id: "fixture-connection".to_owned(),
            kind: DtoProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: "fixture".to_owned(),
            api_origin: "https://api.github.com".to_owned(),
            web_origin: "https://github.com".to_owned(),
            server_version: None,
        },
        adapter,
        true,
    ))
}

async fn connected_service(
    store: Arc<store::SqlStore>,
    account: &ProviderAccountRecord,
    connection: Arc<Connection>,
) -> ProviderService {
    let service = ProviderService::new(Arc::clone(&store), store).unwrap();
    service.install_test_connection(connection, account.id.clone()).await;
    service
}

fn workspace_review() -> WorkspaceReview {
    WorkspaceReview {
        connection_id: "fixture-connection".to_owned(),
        remote_id: REMOTE_REPOSITORY_ID.to_owned(),
        full_path: "fixture/repository".to_owned(),
        number: PULL_REQUEST_NUMBER as u64,
    }
}

fn target() -> ResolvedReviewTarget {
    let account_id = RecordId::generate().unwrap();
    let repository_id = RecordId::generate().unwrap();
    ResolvedReviewTarget {
        account: ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse("github.com").unwrap(),
            origin: format!("https://{}:443", "github.com"),
            remote_account_id: ACCOUNT_ID.to_owned(),
            credential_reference: CredentialReference::parse("keychain:fixture").unwrap(),
            login: Some("fixture".to_owned()),
        },
        repository: ProviderRepositoryRecord {
            id: repository_id.clone(),
            provider_account_id: account_id,
            remote_repository_id: REMOTE_REPOSITORY_ID.to_owned(),
            display_name: "fixture/repository".to_owned(),
            full_path: "fixture/repository".to_owned(),
        },
        pull_request: PullRequestRecord {
            id: RecordId::generate().unwrap(),
            provider_repository_id: repository_id,
            remote_pull_request_id: REMOTE_PULL_REQUEST_ID.to_owned(),
            number: PULL_REQUEST_NUMBER,
            title: "fixture review".to_owned(),
            state: PullRequestState::Open,
            head_oid: CommitOid::parse(HEAD_OID).unwrap(),
            fetched_at: 1,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),
            display: Default::default(),
        },
        repository_access: None,
    }
}

fn target_with_head(head_oid: String) -> ResolvedReviewTarget {
    let mut target = target();
    target.pull_request.head_oid = CommitOid::parse(&head_oid).unwrap();
    target
}

#[tokio::test]
async fn startup_schedules_existing_synced_reviews_with_cached_repositories() {
    let directory = tempfile::tempdir().unwrap();
    let worktree = directory.path().join("worktree");
    git2::Repository::init(&worktree).unwrap();
    let database = store::open_app_sql_store(&directory.path().join("app")).unwrap();
    let target = target();
    database.upsert_provider_account(target.account.clone()).await.unwrap();
    database.upsert_provider_repository(target.repository.clone()).await.unwrap();
    database.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let _grant = link_admitted_repository(&database, target.repository.clone(), &worktree).await;
    let mut unlinked_repository = target.repository.clone();
    unlinked_repository.id = RecordId::generate().unwrap();
    unlinked_repository.remote_repository_id = UNRELATED_REMOTE_REPOSITORY_ID.to_owned();
    unlinked_repository.full_path = "fixture/unlinked".to_owned();
    unlinked_repository.display_name = unlinked_repository.full_path.clone();
    let mut unlinked_review = target.pull_request.clone();
    unlinked_review.id = RecordId::generate().unwrap();
    unlinked_review.provider_repository_id = unlinked_repository.id.clone();
    database.upsert_provider_repository(unlinked_repository.clone()).await.unwrap();
    database.upsert_pull_request(unlinked_review).await.unwrap();
    let population = database.list_pull_requests(target.repository.id.clone()).await.unwrap().len()
        + database.list_pull_requests(unlinked_repository.id.clone()).await.unwrap().len();
    assert!(population >= STARTUP_REPOSITORY_COUNT);
    let accounts = shared_types::provider::ProviderAccountListing {
        accounts: vec![shared_types::provider::ProviderAccountView {
            connection_id: workspace_review().connection_id,
            kind: shared_types::provider::ProviderKind::GitHub,
            deployment: shared_types::provider::ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: "fixture".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
            provider_account_id: target.account.id.as_str().to_owned(),
            compatibility: None,
        }],
        unavailable: Vec::new(),
    };
    let mut scheduled = Vec::new();
    let discovered = crate::pull_request_commands::schedule_cached_review_precomputes(
        &accounts,
        &database,
        |scope, repository| {
            scheduled.push((scope, repository));
            async { Ok(()) }
        },
    )
    .await
    .unwrap();
    assert_eq!(discovered, STARTUP_REPOSITORY_COUNT);
    assert_eq!(scheduled.len(), STARTUP_REPOSITORY_COUNT);
    assert!(
        scheduled
            .iter()
            .any(|(scope, repository)| scope.provider_repository_id == target.repository.id
                && repository.remote_id == REMOTE_REPOSITORY_ID)
    );
    assert!(
        scheduled
            .iter()
            .any(|(scope, repository)| scope.provider_repository_id == unlinked_repository.id
                && repository.remote_id == UNRELATED_REMOTE_REPOSITORY_ID)
    );
}

#[tokio::test]
async fn live_review_without_cached_pull_request_persists_durable_draft_id() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target();
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    assert!(
        store
            .find_pull_request_by_provider_repository_and_number(
                target.repository.id.clone(),
                PULL_REQUEST_NUMBER,
            )
            .await
            .unwrap()
            .is_none()
    );
    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(HEAD_OID, 1)),
    ]);
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&scope(), Arc::clone(&transport)),
    )
    .await;

    let first_id =
        resolve_review_pull_request_id_impl(&workspace_review(), &store, &provider).await.unwrap();
    let stored = store
        .find_pull_request_by_provider_repository_and_number(
            target.repository.id.clone(),
            PULL_REQUEST_NUMBER,
        )
        .await
        .unwrap()
        .expect("live review persisted");
    assert_eq!(first_id, stored.id.as_str());
    assert_eq!(stored.remote_pull_request_id, REMOTE_PULL_REQUEST_ID);
    assert_eq!(stored.head_oid.as_str(), HEAD_OID);
    assert_eq!(stored.base_oid.as_ref().map(CommitOid::as_str), Some(TARGET_TIP_OID));
    assert_eq!(stored.facts.changes_count, Some(1));
    assert_eq!(stored.facts.head_ref_name.as_deref(), Some("topic"));
    assert_eq!(stored.facts.base_ref_name.as_deref(), Some("main"));
    assert!(stored.facts.presence.changes_count);
    assert!(stored.facts.presence.head_ref_name);
    assert!(stored.facts.presence.base_ref_name);
    assert_eq!(stored.facts.is_stacked, None);
    let second_id =
        resolve_review_pull_request_id_impl(&workspace_review(), &store, &provider).await.unwrap();
    assert_eq!(second_id, first_id);
    transport.assert_paths(&[
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
    ]);
}

#[tokio::test]
async fn dependency_review_rejects_abbreviated_revisions_as_invalid() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let mut target = target();
    target.pull_request.base_oid = Some(CommitOid::parse(BASE_OID).unwrap());
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let provider =
        connected_service(Arc::clone(&store), &target.account, connection(&scope())).await;
    let service = ReviewRepositoryService::new(directory.path().join("app"));
    let valid_scope = shared_types::DependencyAnalysisScope {
        selection_id: "review-revisions".to_owned(),
        generation: 1,
        head_revision: HEAD_OID.to_owned(),
        base_revision: Some(BASE_OID.to_owned()),
        ecosystems: vec![shared_types::Ecosystem::CratesIo],
    };
    for invalid_scope in [
        shared_types::DependencyAnalysisScope {
            head_revision: HEAD_OID[..ABBREVIATED_OID_LENGTH].to_owned(),
            ..valid_scope.clone()
        },
        shared_types::DependencyAnalysisScope {
            base_revision: Some(BASE_OID[..ABBREVIATED_OID_LENGTH].to_owned()),
            ..valid_scope.clone()
        },
    ] {
        let result =
            dependency_repository(&workspace_review(), &invalid_scope, &store, &provider, &service)
                .await;
        let Err(error) = result else {
            panic!("abbreviated review revision must be invalid");
        };
        assert_eq!(error.code, IpcErrorCode::RevisionInvalid);
        assert!(!error.message.contains("manifest"));
    }
}

fn committed_pair(directory: &Path) -> (String, String) {
    let repository = git2::Repository::init(directory).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    std::fs::write(directory.join("src.rs"), "before\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("src.rs")).unwrap();
    index.write().unwrap();
    let first = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let base =
        repository.commit(Some("HEAD"), &signature, &signature, "base", &first, &[]).unwrap();
    std::fs::write(directory.join("src.rs"), "after\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("src.rs")).unwrap();
    index.write().unwrap();
    let second = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repository.find_commit(base).unwrap();
    let head = repository
        .commit(Some("HEAD"), &signature, &signature, "head", &second, &[&parent])
        .unwrap();
    (base.to_string(), head.to_string())
}

fn committed_large_pair(directory: &Path) -> (String, String) {
    let repository = git2::Repository::init(directory).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    for index in 0..LARGE_REVIEW_FILE_COUNT {
        std::fs::write(directory.join(format!("file-{index:04}.txt")), "before\n").unwrap();
    }
    let mut index = repository.index().unwrap();
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
    let first = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let base =
        repository.commit(Some("HEAD"), &signature, &signature, "base", &first, &[]).unwrap();
    for index in 0..LARGE_REVIEW_FILE_COUNT {
        std::fs::write(directory.join(format!("file-{index:04}.txt")), "after\n").unwrap();
    }
    let mut index = repository.index().unwrap();
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
    let second = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repository.find_commit(base).unwrap();
    let head = repository
        .commit(Some("HEAD"), &signature, &signature, "head", &second, &[&parent])
        .unwrap();
    (base.to_string(), head.to_string())
}

#[tokio::test]
async fn github_ceiling_with_linked_repository_returns_a_complete_manifest() {
    let directory = tempfile::tempdir().unwrap();
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let (base, head) = committed_large_pair(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target_with_head(head.clone());
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;
    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, LARGE_REVIEW_FILE_COUNT as u64)),
        response(json!({"merge_base_commit":{"sha":base}})),
        response(github_pull_for_capture(&head, LARGE_REVIEW_FILE_COUNT as u64)),
    ]);
    let account_scope = scope();
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&account_scope, Arc::clone(&transport)),
    )
    .await;
    let manifest = analyze_pull_request_manifest_impl(
        workspace_review(),
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await
    .unwrap();
    assert!(manifest.file_ids.len() >= MINIMUM_LARGE_REVIEW_FILES);
    assert_eq!(manifest.file_ids.len(), LARGE_REVIEW_FILE_COUNT);
    assert_eq!(manifest.scope.base_oid, base);
    assert_eq!(manifest.scope.head_oid, head);
    assert!(!manifest.stack_ids.is_empty());
    let requests = transport.paths();
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|path| !path.ends_with("/files")));
    transport.assert_paths(&[
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, head),
        "/repositories/42/pulls/7".to_owned(),
    ]);
    let file_id = manifest.file_ids.first().expect("linked review file").clone();
    let diff = gitvane_cli::commands::review_analysis::run_with_context(
        gitvane_cli::commands::review_analysis::AnalysisCommand::FileDiff {
            scope: serde_json::to_string(&manifest.scope).expect("analysis scope"),
            file_id,
        },
        directory.path().join("app"),
        &store,
        &provider,
        crate::ipc::dispatch::repository_scope_handle(),
    )
    .await
    .expect("gv linked review diff");
    assert_eq!(diff.command, "review.analysis.file-diff");
    assert!(!diff.result.is_null());
    std::fs::remove_file(worktree.join(".git").join(HEAD_FILE)).unwrap();
    let unavailable =
        crate::review_repository::linked_repository(&store, &target.repository.id).await;
    assert!(matches!(unavailable, Err(Error::RepositoryPathUnavailable { .. })));
}

#[tokio::test]
async fn gv_start_uses_linked_checkout_for_incomplete_provider_inventory() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).expect("worktree directory");
    let (base, head) = committed_large_pair(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).expect("store"));
    let target = target_with_head(head.clone());
    store.upsert_provider_account(target.account.clone()).await.expect("account");
    store.upsert_provider_repository(target.repository.clone()).await.expect("repository");
    store.upsert_pull_request(target.pull_request.clone()).await.expect("pull request");
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;
    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, LARGE_REVIEW_FILE_COUNT as u64)),
        response(json!({"merge_base_commit":{"sha":base}})),
        response(github_pull_for_capture(&head, LARGE_REVIEW_FILE_COUNT as u64)),
    ]);
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&scope(), Arc::clone(&transport)),
    )
    .await;
    let output = gitvane_cli::commands::review_analysis::run_with_context(
        gitvane_cli::commands::review_analysis::AnalysisCommand::Start {
            review: serde_json::to_string(&workspace_review()).expect("review"),
        },
        directory.path().join("app"),
        &store,
        &provider,
        crate::ipc::dispatch::repository_scope_handle(),
    )
    .await
    .expect("gv linked analysis");
    assert_eq!(output.command, "review.analysis.start");
    assert_eq!(output.result["scope"]["baseOid"], base);
    assert_eq!(output.result["scope"]["headOid"], head);
    assert_eq!(output.result["fileIds"].as_array().expect("files").len(), LARGE_REVIEW_FILE_COUNT);
    assert!(!directory.path().join("app").join(MANAGED_FIXTURE_PATH).exists());
}

async fn link_admitted_repository(
    store: &store::SqlStore,
    repository: ProviderRepositoryRecord,
    directory: &Path,
) -> FixtureRepositoryGrant {
    let canonical = directory.canonicalize().unwrap();
    let identity = repository_identity_from_directory(&canonical).unwrap();
    grant_repository_to_scope(identity.clone(), &canonical, GrantSource::UserDialog).unwrap();
    let common = git_engine::repository_identity(canonical.to_str().unwrap()).unwrap();
    let local = RepositoryRecord {
        id: RecordId::generate().unwrap(),
        canonical_git_dir: LocalDirectoryPath::parse(common.to_str().unwrap()).unwrap(),
        display_name: "fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    store.persist_repository_provider_link(local, repository, 1).await.unwrap();
    FixtureRepositoryGrant { identity: identity.as_str().to_owned() }
}

#[tokio::test]
async fn relink_after_final_revalidation_does_not_publish_linked_checkout_analysis() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).expect("worktree directory");
    let (base, head) = committed_pair(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).expect("store"));
    let target = target_with_head(head.clone());
    store.upsert_provider_account(target.account.clone()).await.expect("account");
    store.upsert_provider_repository(target.repository.clone()).await.expect("repository");
    store.upsert_pull_request(target.pull_request.clone()).await.expect("pull request");
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;
    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, 1)),
        response(json!({"merge_base_commit":{"sha":base}})),
        response(json!([github_changed_file()])),
        response(github_pull_for_capture(&head, 1)),
    ]);
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&scope(), transport),
    )
    .await;
    let review = workspace_review();
    let published = analyze_pull_request_manifest_impl(
        review.clone(),
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await
    .expect("initial publication");
    let analysis = load_analysis(&store, published.scope.clone())
        .await
        .expect("analysis lookup")
        .expect("published analysis");
    let inventory = ReviewAnalysisInventory {
        scope: analysis.scope.clone(),
        completeness: ReviewInventoryCompleteness::Complete,
        files: analysis
            .files
            .iter()
            .map(|file| ReviewInventoryFile {
                id: file.id.clone(),
                path: file.path.clone(),
                previous_path: file.previous_path.clone(),
                line_coverage: file.line_coverage,
            })
            .collect(),
    };
    assert!(!inventory.files.is_empty());
    let comparison = store::ReviewComparisonCapture {
        target_provider_repository_id: analysis.scope.provider_repository_id.clone(),
        target_ref: "main".to_owned(),
        target_tip_oid: TARGET_TIP_OID.to_owned(),
        head_oid: analysis.scope.head_oid.clone(),
        effective_base_oid: analysis.scope.base_oid.clone(),
        reconciliation_digest: RELINK_RECONCILIATION_DIGEST.to_owned(),
        candidate_metadata: "{}".to_owned(),
        captured_at: RELINK_TIMESTAMP_INCREMENT,
    };
    let baseline =
        store.snapshot_review_publication(selector(&target)).await.expect("publication baseline");
    let staged = store
        .begin_review_analysis_publication(
            baseline,
            analysis.clone(),
            inventory,
            comparison.clone(),
            RELINK_TIMESTAMP_INCREMENT,
        )
        .await
        .expect("staged publication");
    assert!(!staged.stack_ids.is_empty());
    for page in analysis.pages(&staged.generation) {
        store
            .publish_review_analysis_stack(analysis.scope.clone(), page.expect("analysis page"))
            .await
            .expect("staged page");
    }
    let resolved =
        resolve_review_target(&review, &store, &provider).await.expect("original linked target");
    let access = repository_access(&resolved).expect("original checkout");
    let original_link = access.expected_link().expect("linked checkout record");
    revalidate_repository(&review, &resolved, &store, &provider).await.expect("final revalidation");
    let replacement_path = directory.path().join("replacement");
    git2::Repository::init(&replacement_path).expect("replacement repository");
    let mut replacement = store
        .find_repository(original_link.local_repository_id.clone())
        .await
        .expect("original repository lookup")
        .expect("original repository");
    replacement.id = RecordId::generate().expect("replacement repository id");
    replacement.canonical_git_dir = LocalDirectoryPath::parse(
        replacement_path.join(".git").to_str().expect("replacement git directory"),
    )
    .expect("replacement directory path");
    let relinked = store
        .relink_repository_provider_link(
            replacement,
            resolved.repository.clone(),
            original_link.updated_at + RELINK_TIMESTAMP_INCREMENT,
        )
        .await
        .expect("repository relink");
    assert!(matches!(
        relinked,
        store::RepositoryProviderLinkOutcome::Linked(current)
            if current.local_repository_id != original_link.local_repository_id
    ));

    let completion = complete_captured_review_publication(
        &store,
        access,
        analysis.scope.clone(),
        staged.generation.clone(),
        comparison,
    )
    .await
    .map_err(IpcError::into_shared_error);

    assert!(matches!(
        completion,
        Err(Error::ReviewRepository {
            reason: shared_errors::ReviewRepositoryRejection::IdentityMismatch
        })
    ));
    let visible = store
        .get_review_analysis_manifest(analysis.scope.clone())
        .await
        .expect("visible manifest")
        .expect("previous publication");
    assert_eq!(visible.generation, published.generation);
    assert_ne!(visible.generation, staged.generation);
}

fn github_pull_for_capture(head: &str, changed_files: u64) -> Value {
    json!({
        "id": REMOTE_PULL_REQUEST_NUMERIC_ID, "number": PULL_REQUEST_NUMBER,
        "changed_files": changed_files, "title":"fixture review", "body":"fixture",
        "state":"open", "draft":false, "user":{"login":"fixture"},
        "head":{"repo":{"id":99,"full_name":"fork/repository"},"ref":"topic","sha":head},
        "base":{"repo":{"id":42,"full_name":"fixture/repository"},"ref":"main","sha":TARGET_TIP_OID},
        "html_url":"https://github.com/fixture/repository/pull/7",
        "created_at":"2026-09-20T12:00:00Z", "updated_at":"2026-09-20T12:00:00Z"
    })
}

fn github_repository_for_capture() -> Value {
    json!({
        "id":42,"full_name":"fixture/repository","fork":false,
        "html_url":"https://github.com/fixture/repository"
    })
}

fn github_changed_file() -> Value {
    json!({
        "filename":"src.rs", "status":"modified", "additions":1, "deletions":1,
        "patch":"@@ -1 +1 @@\n-before\n+after\n"
    })
}

fn remote_entry(name: &str, url: &str) -> git_engine::RemoteEntry {
    git_engine::RemoteEntry { name: name.to_owned(), sanitized_url: url.to_owned() }
}

fn capture_tuple(head_oid: &str) -> ReviewCaptureTuple {
    ReviewCaptureTuple {
        target_repository_id: RemoteRepositoryId::new(REMOTE_REPOSITORY_ID).unwrap(),
        target_ref: "main".to_owned(),
        target_tip: TARGET_TIP_OID.to_owned(),
        head_oid: head_oid.to_owned(),
    }
}

fn capture(scope: AccountScope) -> CapturedReview {
    let repository_id = RemoteRepositoryId::new(REMOTE_REPOSITORY_ID).unwrap();
    let tuple = capture_tuple(HEAD_OID);
    CapturedReview {
        identity: ReviewCaptureIdentity {
            provider_kind: ProviderKind::GitHub,
            account_scope: scope,
            target_repository_id: repository_id,
            change_request_id: REMOTE_PULL_REQUEST_ID.to_owned(),
            number: PULL_REQUEST_NUMBER as u64,
        },
        before: tuple.clone(),
        after: tuple,
        comparison_candidate: ReviewComparisonCandidate {
            oid: BASE_OID.to_owned(),
            source: ReviewComparisonBaseSource::GithubPinnedCompare,
        },
        selected_version: None,
        inventory_completeness: providers::review_capture::ReviewInventoryCompleteness::Complete,
        inventory_provenance: ReviewInventoryProvenance {
            expected_file_count: 1,
            expected_file_count_provenance: ReviewInventoryCountProvenance::GithubPullChangedFiles,
            observed_file_count: 1,
            page_count: 1,
            terminal_page_observed: true,
        },
        files: vec![CapturedReviewFile {
            collector_id: "0:src/lib.rs".to_owned(),
            file: ChangedFile {
                path: "src/lib.rs".to_owned(),
                previous_path: None,
                kind: FileChangeKind::Modified,
                additions: Some(1),
                deletions: Some(1),
                binary: Some(false),
                patch: Some("@@ -1 +1 @@\n-before\n+after\n".to_owned()),
            },
            coverage: ReviewPatchCoverage::Complete,
            patch_provenance: ReviewPatchProvenance::GithubFiles,
        }],
    }
}

fn source_variant_count(source: &str, name: &str) -> usize {
    let parsed = syn::parse_file(source).expect("valid provider capture source");
    let count = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item.variants.len()),
            _ => None,
        })
        .expect("requested enum exists");
    assert!(count > 0, "empty enum: {name}");
    count
}

fn provider_refusal_shape_count() -> usize {
    let source = include_str!("../../../crates/providers/src/review_capture.rs");
    let refusals = source_variant_count(source, "ReviewCaptureRefusal");
    let truncations = source_variant_count(source, "ReviewInventoryTruncation");
    assert!(refusals > 1, "a single-variant refusal cannot distinguish a capture failure");
    assert!(truncations > 1, "a single-variant truncation cannot distinguish an inventory cut");
    refusals - 1 + truncations
}

fn capture_rejection<T>(result: Result<T, Error>) -> ReviewCaptureRejection {
    match result {
        Err(Error::ReviewCapture { reason }) => reason,
        Err(other) => panic!("expected a typed review capture rejection, got {other:?}"),
        Ok(_) => panic!("refused provider capture must not enter reconciliation"),
    }
}

fn ipc_capture_refusal(error: &IpcError) -> IpcReviewCaptureRefusal {
    assert_eq!(error.code, IpcErrorCode::ReviewCaptureRejected);
    match error.refusal.as_ref() {
        Some(IpcRefusal::ReviewCapture { reason }) => *reason,
        ref other => panic!("expected a review capture refusal payload, got {other:?}"),
    }
}

#[test]
fn refusal_is_rejected_before_capture_can_reach_local_reconciliation() {
    let result = accepted_capture(ReviewCaptureOutcome::Refused(
        ReviewCaptureRefusal::CandidateBaseUnavailable,
    ));
    assert_eq!(capture_rejection(result), ReviewCaptureRejection::CandidateBaseUnavailable);
}

fn provider_refusal_cases()
-> Vec<(ReviewCaptureRefusal, ReviewCaptureRejection, IpcReviewCaptureRefusal)> {
    vec![
        (
            ReviewCaptureRefusal::InventoryTruncated(
                ReviewInventoryTruncation::LocalInventorySelected,
            ),
            ReviewCaptureRejection::LocalRepositoryRequired,
            IpcReviewCaptureRefusal::LocalRepositoryRequired,
        ),
        (
            ReviewCaptureRefusal::CandidateBaseUnavailable,
            ReviewCaptureRejection::CandidateBaseUnavailable,
            IpcReviewCaptureRefusal::CandidateBaseUnavailable,
        ),
        (
            ReviewCaptureRefusal::GitlabDiffBaseUnavailable,
            ReviewCaptureRejection::GitlabDiffBaseUnavailable,
            IpcReviewCaptureRefusal::GitlabDiffBaseUnavailable,
        ),
        (
            ReviewCaptureRefusal::ChangedDuringCapture {
                before: capture_tuple(HEAD_OID),
                after: capture_tuple(TARGET_TIP_OID),
            },
            ReviewCaptureRejection::FenceChangedDuringCapture,
            IpcReviewCaptureRefusal::FenceChangedDuringCapture,
        ),
        (
            ReviewCaptureRefusal::DuplicatePath { path: "src.rs".to_owned() },
            ReviewCaptureRejection::DuplicatePath,
            IpcReviewCaptureRefusal::DuplicatePath,
        ),
        (
            ReviewCaptureRefusal::InventoryTruncated(
                ReviewInventoryTruncation::ProtocolBytesExceeded,
            ),
            ReviewCaptureRejection::InventoryProtocolBytesExceeded,
            IpcReviewCaptureRefusal::InventoryProtocolBytesExceeded,
        ),
        (
            ReviewCaptureRefusal::InventoryTruncated(ReviewInventoryTruncation::ProviderTruncated),
            ReviewCaptureRejection::InventoryProviderTruncated,
            IpcReviewCaptureRefusal::InventoryProviderTruncated,
        ),
        (
            ReviewCaptureRefusal::InventoryTruncated(ReviewInventoryTruncation::RepeatedCursor),
            ReviewCaptureRejection::InventoryCursorRepeated,
            IpcReviewCaptureRefusal::InventoryCursorRepeated,
        ),
        (
            ReviewCaptureRefusal::InventoryTruncated(
                ReviewInventoryTruncation::ExpectedCountMismatch,
            ),
            ReviewCaptureRejection::InventoryCountMismatch,
            IpcReviewCaptureRefusal::InventoryCountMismatch,
        ),
    ]
}

#[test]
fn every_provider_refusal_carries_its_own_rejection_and_ipc_payload() {
    let refusals = provider_refusal_cases();
    assert_eq!(
        refusals.len(),
        provider_refusal_shape_count(),
        "every provider refusal shape must map to a rejection"
    );
    let mut observed = BTreeSet::new();
    for (refusal, expected, payload) in refusals {
        let rejection = capture_rejection(accepted_capture(ReviewCaptureOutcome::Refused(refusal)));
        assert_eq!(rejection, expected);
        let error = IpcError::from(Error::ReviewCapture { reason: rejection });
        assert_eq!(ipc_capture_refusal(&error), payload);
        assert!(observed.insert(format!("{rejection:?}")), "{rejection:?} must be distinct");
    }
    assert_eq!(
        observed.len(),
        provider_refusal_shape_count(),
        "each provider refusal shape must reach a distinct rejection"
    );
}

#[tokio::test]
async fn a_capture_failing_the_target_guard_creates_no_comparison_or_analysis_rows() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target();
    let selector = selector(&target);
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let baseline = store.snapshot_review_publication(selector.clone()).await.unwrap();
    let mut foreign = capture(scope());
    foreign.identity.change_request_id = "wrong-pr".to_owned();
    let provider = ProviderService::new(
        Arc::new(store::open_app_sql_store(&directory.path().join("provider")).unwrap()),
        Arc::new(store::open_app_sql_store(&directory.path().join("provider-cache")).unwrap()),
    )
    .unwrap();
    let review = workspace_review();
    let result = publish_captured_review(CapturedReviewPublication {
        target: &target,
        baseline,
        connection: connection(&scope()),
        captured: foreign,
        table: &ReviewOrderRuleTable::default(),
        table_source: &shared_errors::ReviewOrderRuleSource::Global,
        publication: ReviewPublicationContext {
            review: &review,
            store: &store,
            provider: &provider,
            prefer_local: false,
        },
        progress: &Channel::new(|_| Ok(())),
        cancellation: None,
    })
    .await;
    match result {
        Err(error) => {
            assert_eq!(ipc_capture_refusal(&error), IpcReviewCaptureRefusal::ChangeRequestMismatch)
        }
        Ok(_) => panic!("a capture of another change request must not publish an analysis"),
    }
    assert_eq!(store.current_review_analysis_scope(selector).await.unwrap(), None);
}

#[tokio::test]
async fn cached_lookup_rejects_a_live_connection_without_a_registered_store_account() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target();
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    let provider = ProviderService::new(Arc::clone(&store), Arc::clone(&store)).unwrap();
    provider.install_unregistered_test_connection(connection(&scope())).await;
    let result = get_review_analysis_impl(
        workspace_review(),
        &store,
        &provider,
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await;
    match result {
        Err(error) => assert!(error.message.contains("not connected")),
        Ok(_) => panic!("unregistered live connection must not read the review cache"),
    }
}

#[tokio::test]
async fn cached_lookup_rejects_a_connection_registered_to_a_different_local_account() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target();
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    let provider = ProviderService::new(Arc::clone(&store), Arc::clone(&store)).unwrap();
    provider.install_test_connection(connection(&scope()), RecordId::generate().unwrap()).await;
    let result = get_review_analysis_impl(
        workspace_review(),
        &store,
        &provider,
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await;
    match result {
        Err(error) => assert!(error.message.contains("not connected")),
        Ok(_) => panic!("mismapped connection must not read the review cache"),
    }
}

#[tokio::test]
async fn ownership_guard_refuses_a_connection_that_no_longer_holds_the_cached_account() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let provider = ProviderService::new(Arc::clone(&store), Arc::clone(&store)).unwrap();
    let connection_id = workspace_review().connection_id;
    provider.install_unregistered_test_connection(connection(&scope())).await;
    let target = target();
    require_current_connection_ownership(&provider, &connection_id, &target).await.unwrap();
    let mut rotated = target;
    rotated.account.remote_account_id = "foreign-account".to_owned();
    match require_current_connection_ownership(&provider, &connection_id, &rotated).await {
        Err(error) => assert_eq!(
            ipc_capture_refusal(&error),
            IpcReviewCaptureRefusal::ConnectionAccountChanged
        ),
        Ok(()) => panic!("a rotated connection account must not serve the cached target"),
    }
}

#[tokio::test]
async fn analyze_command_heals_a_moved_head_from_the_capture_and_publishes_against_it() {
    let directory = tempfile::tempdir().unwrap();
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let (base, head) = committed_pair(&worktree);
    assert_ne!(base, head, "the stale cached head must differ from the captured head");
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target_with_head(base.clone());
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;

    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, 1)),
        response(json!({"merge_base_commit":{"sha":base}})),
        response(json!([github_changed_file()])),
        response(github_pull_for_capture(&head, 1)),
    ]);
    let account_scope = scope();
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&account_scope, Arc::clone(&transport)),
    )
    .await;
    let manifest = analyze_pull_request_manifest_impl(
        workspace_review(),
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await
    .unwrap();
    assert_eq!(manifest.scope.head_oid, head, "a moved head must analyze at the captured head");
    assert_eq!(manifest.scope.base_oid, base);
    let healing_requests = vec![
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, head),
        "/repositories/42/pulls/7/files".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
    ];
    assert_eq!(healing_requests.len(), 5, "a heal must cost no capture beyond the cold sequence");
    transport.assert_paths(&healing_requests);
    let healed = store
        .find_pull_request_by_provider_repository_and_number(
            target.repository.id.clone(),
            PULL_REQUEST_NUMBER,
        )
        .await
        .unwrap()
        .expect("the healed pull request record must remain cached");
    assert_eq!(healed.head_oid.as_str(), head, "the cached head must follow the capture");
    assert_eq!(
        healed.base_oid.map(|oid| oid.as_str().to_owned()),
        Some(TARGET_TIP_OID.to_owned()),
        "the cached base must follow the captured target tip"
    );
}

#[tokio::test]
async fn analyze_command_refuses_a_capture_of_another_change_request() {
    let directory = tempfile::tempdir().unwrap();
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let (base, head) = committed_pair(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target_with_head(base.clone());
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;

    let foreign_pull = || {
        let mut pull = github_pull_for_capture(&head, 1);
        pull["id"] = json!(REMOTE_PULL_REQUEST_NUMERIC_ID + 1);
        pull
    };
    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(foreign_pull()),
        response(json!({"merge_base_commit":{"sha":base}})),
        response(json!([github_changed_file()])),
        response(foreign_pull()),
    ]);
    let account_scope = scope();
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&account_scope, Arc::clone(&transport)),
    )
    .await;
    let result = analyze_pull_request_manifest_impl(
        workspace_review(),
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await;
    match result {
        Err(error) => {
            assert_eq!(ipc_capture_refusal(&error), IpcReviewCaptureRefusal::ChangeRequestMismatch)
        }
        Ok(_) => panic!("a capture of another change request must not heal the cached head"),
    }
    assert_eq!(store.current_review_analysis_scope(selector(&target)).await.unwrap(), None);
    let untouched = store
        .find_pull_request_by_provider_repository_and_number(
            target.repository.id.clone(),
            PULL_REQUEST_NUMBER,
        )
        .await
        .unwrap()
        .expect("an identity refusal must leave the cached pull request in place");
    assert_eq!(untouched.head_oid.as_str(), base, "an identity refusal must not move the cache");
}

#[test]
fn the_cache_decision_heals_a_moved_fence_only_within_the_bounded_retry() {
    let moved = vec![
        (HEAD_OID, Some(TARGET_TIP_OID), BASE_OID, TARGET_TIP_OID),
        (HEAD_OID, Some(BASE_OID), HEAD_OID, TARGET_TIP_OID),
        (HEAD_OID, None, HEAD_OID, TARGET_TIP_OID),
    ];
    assert_eq!(moved.len(), 3, "a moved head, a moved base and an absent base must each heal");
    for (cached_head, cached_base, captured_head, captured_base) in &moved {
        assert_eq!(
            review_cache_decision(cached_head, *cached_base, captured_head, captured_base, 0),
            ReviewCacheDecision::Heal
        );
        assert_eq!(
            review_cache_decision(
                cached_head,
                *cached_base,
                captured_head,
                captured_base,
                REVIEW_CACHE_HEAL_RETRIES
            ),
            ReviewCacheDecision::Refuse,
            "the budget must refuse at the configured count, never grant one round more"
        );
        assert_eq!(
            review_cache_decision(
                cached_head,
                *cached_base,
                captured_head,
                captured_base,
                REVIEW_CACHE_HEAL_RETRIES + 1
            ),
            ReviewCacheDecision::Refuse,
            "an exhausted retry budget must keep the typed refusal"
        );
    }
    assert_eq!(
        review_cache_decision(
            HEAD_OID,
            Some(TARGET_TIP_OID),
            HEAD_OID,
            TARGET_TIP_OID,
            REVIEW_CACHE_HEAL_RETRIES + 1
        ),
        ReviewCacheDecision::Analyze,
        "a settled fence must analyze whatever the retry budget"
    );
}

#[test]
fn a_healed_fence_settles_only_once_both_the_head_and_the_base_match() {
    let head = CommitOid::parse(HEAD_OID).unwrap();
    let base = CommitOid::parse(TARGET_TIP_OID).unwrap();
    let settled_target = || {
        let mut healed = target_with_head(HEAD_OID.to_owned());
        healed.pull_request.base_oid = Some(CommitOid::parse(TARGET_TIP_OID).unwrap());
        healed
    };
    assert!(healed_fence_settled(&settled_target(), &head, &base));

    let mut retargeted = settled_target();
    retargeted.pull_request.base_oid = Some(CommitOid::parse(BASE_OID).unwrap());
    assert!(
        !healed_fence_settled(&retargeted, &head, &base),
        "a retargeted base must not settle on an unchanged head"
    );

    let mut unset = settled_target();
    unset.pull_request.base_oid = None;
    assert!(!healed_fence_settled(&unset, &head, &base), "an absent base must not settle");

    let mut moved = settled_target();
    moved.pull_request.head_oid = CommitOid::parse(BASE_OID).unwrap();
    assert!(!healed_fence_settled(&moved, &head, &base), "a moved head must not settle");
}

#[test]
fn a_published_scope_serves_the_cache_only_for_the_captured_head_and_base() {
    let captured = capture(scope());
    let published = ReviewAnalysisScope {
        provider_kind: DtoProviderKind::GitHub,
        provider_account_id: "00000000000000000000000000".to_owned(),
        provider_repository_id: "00000000000000000000000000".to_owned(),
        pull_request_id: "00000000000000000000000000".to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    assert_eq!(captured.before.head_oid, published.head_oid);
    assert_eq!(captured.comparison_candidate.oid, published.base_oid);
    assert!(published_scope_matches_capture(&published, &captured).unwrap());

    let moved_head =
        ReviewAnalysisScope { head_oid: TARGET_TIP_OID.to_owned(), ..published.clone() };
    assert!(
        !published_scope_matches_capture(&moved_head, &captured).unwrap(),
        "a head that moved since publication must not be served from the cache"
    );

    let moved_base =
        ReviewAnalysisScope { base_oid: TARGET_TIP_OID.to_owned(), ..published.clone() };
    assert!(
        !published_scope_matches_capture(&moved_base, &captured).unwrap(),
        "a base that moved since publication must not be served from the cache"
    );

    let malformed = ReviewAnalysisScope { head_oid: "not-an-oid".to_owned(), ..published };
    let mut corrupt = capture(scope());
    corrupt.before.head_oid = malformed.head_oid.clone();
    assert!(
        published_scope_matches_capture(&malformed, &corrupt).is_err(),
        "an unparseable captured head must surface as a typed error, never a cache hit"
    );
}

#[test]
fn the_review_remote_is_the_one_whose_url_names_the_provider_repository() {
    let remotes = vec![
        remote_entry("upstream", "https://github.com/other/repository.git"),
        remote_entry("packaging", "https://github.com/packaging/repository.git"),
        remote_entry("origin", "https://GitHub.com/Fixture/Repository.git"),
    ];
    assert!(remotes.len() >= 2, "the selection must run against a populated remote set");
    assert_eq!(
        provider_remote_name(&remotes, "github.com", "fixture/repository").unwrap(),
        Some("origin".to_owned())
    );
    assert_eq!(provider_remote_name(&remotes, "gitlab.com", "fixture/repository").unwrap(), None);
    assert_eq!(provider_remote_name(&[], "github.com", "fixture/repository").unwrap(), None);
}

#[test]
fn invalid_review_remote_url_names_the_remote_in_a_validation_error() {
    let remotes = vec![
        remote_entry("origin", "not a remote url"),
        remote_entry("backup", "still not a remote url"),
        remote_entry("upstream", "https://github.com/other/repository.git"),
    ];
    assert!(remotes.len() >= 2, "the invalid remote check requires a populated remote set");
    let error = provider_remote_name(&remotes, "github.com", "fixture/repository");
    assert!(matches!(
        error,
        Err(Error::Validation { reason }) if reason.contains("origin") && reason.contains("invalid URL")
    ));
}

#[tokio::test]
async fn analyze_command_publishes_and_file_projection_uses_the_effective_base_pair() {
    let directory = tempfile::tempdir().unwrap();
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let (base, head) = committed_pair(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target_with_head(head.clone());
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;

    let capture_script = || {
        vec![
            response(github_repository_for_capture()),
            response(github_pull_for_capture(&head, 1)),
            response(json!({"merge_base_commit":{"sha":base}})),
            response(json!([github_changed_file()])),
            response(github_pull_for_capture(&head, 1)),
        ]
    };
    let transport = ScriptedTransport::new(
        capture_script().into_iter().chain(capture_script()).collect::<Vec<_>>(),
    );
    let account_scope = scope();
    let provider = Arc::new(
        connected_service(
            Arc::clone(&store),
            &target.account,
            connection_with_transport(&account_scope, Arc::clone(&transport)),
        )
        .await,
    );
    let review = WorkspaceReview {
        connection_id: "fixture-connection".to_owned(),
        remote_id: REMOTE_REPOSITORY_ID.to_owned(),
        full_path: "fixture/repository".to_owned(),
        number: PULL_REQUEST_NUMBER as u64,
    };
    let manifest = analyze_pull_request_manifest_impl(
        review.clone(),
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await
    .unwrap();
    let analysis = load_analysis(&store, manifest.scope).await.unwrap().unwrap();
    assert_eq!(analysis.scope.base_oid, base);
    assert_eq!(analysis.scope.head_oid, head);
    assert_ne!(analysis.scope.base_oid, TARGET_TIP_OID);
    let cold_requests = vec![
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, head),
        "/repositories/42/pulls/7/files".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
    ];
    assert_eq!(cold_requests.len(), 5, "a cold capture must still make every fenced request");
    assert_eq!(transport.paths(), cold_requests);
    let warm_manifest = analyze_pull_request_manifest_impl(
        review.clone(),
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await
    .unwrap();
    let warm = load_analysis(&store, warm_manifest.scope).await.unwrap().unwrap();
    assert_eq!(warm, analysis, "a warm analyze must serve the published analysis");
    let warm_requests = [cold_requests.clone(), cold_requests].concat();
    assert_eq!(warm_requests.len(), 10, "a warm analyze must fence the cache against a capture");
    transport.assert_paths(&warm_requests);
    assert_eq!(
        get_review_analysis_impl(
            review,
            &store,
            &provider,
            &ReviewRepositoryService::new(directory.path().join("app")),
            &Channel::new(|_| Ok(()))
        )
        .await
        .unwrap(),
        Some(analysis.clone())
    );
    let node = ReviewNodeId::File { file_id: analysis.files[0].id.clone() };
    assert_eq!(
        set_review_node_expanded_impl(
            SetReviewNodeExpandedRequest {
                scope: analysis.scope.clone(),
                node_id: node.clone(),
                expanded: true,
            },
            &store,
            &provider,
        )
        .await
        .unwrap(),
        ReviewNodeExpansion { node_id: node.clone(), expanded: true }
    );
    assert_eq!(
        get_review_node_expansions_impl(analysis.scope.clone(), 0, &store, &provider)
            .await
            .unwrap(),
        Some(vec![node.clone()])
    );
    assert_eq!(
        set_review_node_expanded_impl(
            SetReviewNodeExpandedRequest {
                scope: analysis.scope.clone(),
                node_id: node.clone(),
                expanded: false
            },
            &store,
            &provider,
        )
        .await
        .unwrap(),
        ReviewNodeExpansion { node_id: node, expanded: false }
    );
    assert!(
        get_review_file_diff_impl(
            analysis.scope.clone(),
            "missing-file".to_owned(),
            JobId { query_key: "missing-review-file".to_owned(), sequence: 1 },
            &store,
            &provider,
            &Arc::new(ReviewRepositoryService::new(directory.path().join("app")))
        )
        .await
        .unwrap()
        .is_none()
    );
    let projected = get_review_file_diff_impl(
        analysis.scope.clone(),
        analysis.files[0].id.clone(),
        JobId { query_key: "linked-review-file".to_owned(), sequence: 1 },
        &store,
        &provider,
        &Arc::new(ReviewRepositoryService::new(directory.path().join("app"))),
    )
    .await
    .unwrap()
    .expect("stored complete file is projectable");
    match projected.context.expect("engine projection must attach a context").target {
        shared_types::DiffTarget::TreeToTree { old_sha, new_sha } => {
            assert_eq!(old_sha, analysis.scope.base_oid);
            assert_eq!(new_sha, analysis.scope.head_oid);
        }
        other => panic!("expected tree-to-tree projection context, got {other:?}"),
    }
}

#[test]
fn effective_base_remains_distinct_from_target_tip_in_the_publication_capture() {
    let scope = scope();
    let target = target();
    let (review_capture, comparison) =
        captured_review(&target, &connection(&scope), capture(scope), false).unwrap();
    assert_ne!(TARGET_TIP_OID, BASE_OID);
    assert_eq!(review_capture.scope.base_oid, BASE_OID);
    assert_eq!(comparison.effective_base_oid, BASE_OID);
    assert_eq!(comparison.target_tip_oid, TARGET_TIP_OID);
}

fn foreign_scope() -> AccountScope {
    let api = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web = InstanceOrigin::parse("https://github.com").unwrap();
    let instance = ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api, web);
    AccountScope::new(instance, AccountId::new("foreign-account").unwrap())
}

#[test]
fn every_capture_target_clause_is_rejected_with_its_own_reason() {
    let scope = scope();
    let target = target();
    let connection = connection(&scope);
    let foreign_repository = RemoteRepositoryId::new("99").unwrap();
    let mut clauses: Vec<CaptureRejectionClause> = Vec::new();
    clauses.push((
        ReviewCaptureRejection::ProviderKindMismatch,
        Box::new(|capture| capture.identity.provider_kind = ProviderKind::GitLab),
    ));
    clauses.push((
        ReviewCaptureRejection::AccountScopeMismatch,
        Box::new(|capture| capture.identity.account_scope = foreign_scope()),
    ));
    let repository = foreign_repository.clone();
    clauses.push((
        ReviewCaptureRejection::RepositoryMismatch,
        Box::new(move |capture| capture.identity.target_repository_id = repository.clone()),
    ));
    clauses.push((
        ReviewCaptureRejection::ChangeRequestMismatch,
        Box::new(|capture| capture.identity.change_request_id = "wrong-pr".to_owned()),
    ));
    clauses.push((
        ReviewCaptureRejection::NumberMismatch,
        Box::new(|capture| capture.identity.number = PULL_REQUEST_NUMBER as u64 + 1),
    ));
    let repository = foreign_repository.clone();
    clauses.push((
        ReviewCaptureRejection::BeforeFenceRepositoryMismatch,
        Box::new(move |capture| capture.before.target_repository_id = repository.clone()),
    ));
    let repository = foreign_repository;
    clauses.push((
        ReviewCaptureRejection::AfterFenceRepositoryMismatch,
        Box::new(move |capture| capture.after.target_repository_id = repository.clone()),
    ));
    clauses.push((
        ReviewCaptureRejection::FenceChangedDuringCapture,
        Box::new(|capture| capture.after.target_tip = BASE_OID.to_owned()),
    ));
    clauses.push((
        ReviewCaptureRejection::HeadMoved,
        Box::new(|capture| {
            capture.before.head_oid = BASE_OID.to_owned();
            capture.after.head_oid = BASE_OID.to_owned();
        }),
    ));
    let mut observed = BTreeSet::new();
    for (expected, corrupt) in clauses {
        let mut invalid_capture = capture(scope.clone());
        corrupt(&mut invalid_capture);
        let result = captured_review(&target, &connection, invalid_capture, false);
        assert_eq!(capture_rejection(result), expected);
        assert!(observed.insert(format!("{expected:?}")), "{expected:?} must be distinct");
    }

    let mut unrepresentable = self::target();
    unrepresentable.pull_request.number = -1;
    let result = captured_review(&unrepresentable, &connection, capture(scope.clone()), false);
    assert_eq!(capture_rejection(result), ReviewCaptureRejection::NumberOutOfRange);
    assert!(captured_review(&target, &connection, capture(scope), false).is_ok());

    let mut reachable = observed;
    reachable.insert(format!("{:?}", ReviewCaptureRejection::NumberOutOfRange));
    reachable.insert(format!("{:?}", ReviewCaptureRejection::ConnectionAccountChanged));
    for (_, rejection, _) in provider_refusal_cases() {
        reachable.insert(format!("{rejection:?}"));
    }
    reachable.insert(format!("{:?}", ReviewCaptureRejection::LocalRepositoryRequired));
    reachable.insert(format!("{:?}", ReviewCaptureRejection::LocalComparisonUnavailable));
    assert_eq!(
        reachable.len(),
        source_variant_count(
            include_str!("../../../crates/shared-errors/src/review_capture.rs"),
            "ReviewCaptureRejection"
        ),
        "every typed rejection must be reachable from a real refusal path"
    );
}

#[test]
fn cached_inbox_rows_leave_unavailable_provider_signals_unset() {
    let mut target = target();
    target.account.provider_kind = StoredProviderKind::GitLab;
    target.account.host = ProviderHost::parse("gitlab.com").unwrap();
    target.pull_request.facts = store::PullRequestFacts {
        change_size_status: Some(
            shared_types::pull_request_change_size::ChangeSizeStatus::TooLarge,
        ),
        change_size_head_oid: Some(target.pull_request.head_oid.clone()),
        ..store::PullRequestFacts::default()
    };
    let account_id = target.account.id.clone();
    let mut connections = BTreeMap::new();
    connections.insert(account_id.clone(), "reconnected-account".to_owned());
    let listing = PullRequestInboxListing {
        rows: vec![PullRequestInboxRow {
            provider_account_id: account_id,
            provider_kind: StoredProviderKind::GitLab,
            provider_host: ProviderHost::parse("gitlab.com").expect("provider host"),
            bucket: PullRequestInboxBucket::Authored,
            is_draft: false,
            repository_remote_id: REMOTE_REPOSITORY_ID.to_owned(),
            repository_full_path: target.repository.full_path.clone(),
            pull_request: target.pull_request,
        }],
        authored_count: 1,
        review_requested_count: 0,
        all_count: 1,
        truncated: false,
        states: Vec::new(),
    };
    let mut inputs = BTreeMap::new();
    gitvane_core::review_analysis::inbox_rows(listing, &connections, None, &mut inputs).unwrap();
    assert_eq!(inputs.len(), 1, "one cached inbox row must become one ranking input");
    assert!(inputs.values().next().unwrap().row.change_size_too_large);
    let ranking = review_analysis::rank_pull_request_inbox(
        &inputs.into_values().collect::<Vec<_>>(),
        &review_analysis::InboxRankingContext {
            evaluated_at: 1,
            weights: review_analysis::InboxRankingWeights::default(),
            accounts: Vec::new(),
            truncated: false,
        },
    )
    .unwrap();
    assert_eq!(ranking.rows.len(), 1, "one cached ranking input must remain one result");
    let unavailable = ranking.rows[0]
        .score_breakdown
        .iter()
        .filter(|component| matches!(component.value, InboxSignalValue::Unavailable))
        .count();
    assert_eq!(unavailable, 6, "only draft is available without a provider read");
}

#[tokio::test]
async fn density_command_returns_the_value_reloaded_from_persistence_for_the_active_account() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target();
    let provider_account_id = target.account.id.as_str().to_owned();
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    let provider =
        connected_service(Arc::clone(&store), &target.account, connection(&scope())).await;
    let stored = set_review_density_impl(
        SetReviewDensityRequest {
            provider_account_id: provider_account_id.clone(),
            density: ReviewDensity::Ten,
        },
        &store,
        &provider,
    )
    .await
    .unwrap();
    assert_eq!(stored, ReviewDensity::Ten);
    assert_eq!(
        get_review_density_impl(provider_account_id, &store, &provider).await.unwrap(),
        Some(ReviewDensity::Ten)
    );
}

#[tokio::test]
async fn inactive_account_is_refused_before_preference_persistence() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let provider = ProviderService::new(Arc::clone(&store), Arc::clone(&store)).unwrap();
    let result = set_review_density_impl(
        SetReviewDensityRequest {
            provider_account_id: DISCONNECTED_ACCOUNT_ID.to_owned(),
            density: ReviewDensity::Ten,
        },
        &store,
        &provider,
    )
    .await;
    match result {
        Err(error) => assert!(error.message.contains("not connected")),
        Ok(_) => panic!("inactive account must not reach preference persistence"),
    }
    let scope = ReviewAnalysisScope {
        provider_kind: DtoProviderKind::GitHub,
        provider_account_id: DISCONNECTED_ACCOUNT_ID.to_owned(),
        provider_repository_id: "00000000000000000000000000".to_owned(),
        pull_request_id: "00000000000000000000000000".to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    let expansions = get_review_node_expansions_impl(scope, 0, &store, &provider).await;
    match expansions {
        Err(error) => assert!(error.message.contains("not connected")),
        Ok(_) => panic!("inactive account must not read expansions"),
    }
}

#[tokio::test]
async fn ranking_command_impl_uses_only_the_registered_cached_account_set() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let provider = ProviderService::new(Arc::clone(&store), Arc::clone(&store)).unwrap();
    let ranking = rank_pull_request_inbox_impl(&store, &provider).await.unwrap();
    assert!(ranking.rows.is_empty(), "an empty registered account set has no cached ranking rows");
    assert!(ranking.accounts.is_empty(), "an empty registered account set has no provider state");
}

fn rule_table_with_fanout(maximum_symbol_fanout: u32) -> ReviewOrderRuleTable {
    ReviewOrderRuleTable { maximum_symbol_fanout, ..ReviewOrderRuleTable::default() }
}

fn rules_with_repository_override(
    repository_remote_id: &str,
    table: ReviewOrderRuleTable,
) -> ReviewOrderRules {
    ReviewOrderRules {
        overrides: vec![ReviewOrderRuleOverride {
            repository_remote_id: repository_remote_id.to_owned(),
            table,
        }],
        ..ReviewOrderRules::default()
    }
}

fn settings_with_global_fanout(maximum_symbol_fanout: u32) -> AppSettings {
    AppSettings {
        review_order: ReviewOrderRules {
            global: rule_table_with_fanout(maximum_symbol_fanout),
            ..ReviewOrderRules::default()
        },
        ..AppSettings::default()
    }
}

fn ipc_order_rules_refusal(
    error: &IpcError,
) -> (IpcReviewOrderRuleSource, IpcReviewOrderRulesRefusal) {
    assert_eq!(error.code, IpcErrorCode::ReviewOrderRulesRejected);
    match error.refusal.as_ref() {
        Some(IpcRefusal::ReviewOrderRules { table_source, reason }) => (*table_source, *reason),
        ref other => panic!("expected a review order rules refusal payload, got {other:?}"),
    }
}

#[test]
fn the_effective_rule_table_prefers_a_repository_override_over_the_global_table() {
    let unconfigured = ReviewOrderRules::default();
    assert!(unconfigured.overrides.is_empty(), "the unconfigured table carries no override");
    let global_only = ReviewOrderRules {
        global: rule_table_with_fanout(DEFAULT_MAX_SYMBOL_FANOUT + 1),
        ..ReviewOrderRules::default()
    };
    let overridden = rules_with_repository_override(
        REMOTE_REPOSITORY_ID,
        rule_table_with_fanout(DEFAULT_MAX_SYMBOL_FANOUT + 2),
    );
    assert_eq!(overridden.overrides.len(), 1, "override resolution needs a populated override set");
    let cases = [
        (&unconfigured, DEFAULT_MAX_SYMBOL_FANOUT),
        (&global_only, DEFAULT_MAX_SYMBOL_FANOUT + 1),
        (&overridden, DEFAULT_MAX_SYMBOL_FANOUT + 2),
    ];
    assert_eq!(cases.len(), 3, "resolution must cover unconfigured, global and override tables");
    for (rules, expected_fanout) in cases {
        let (table, _source) = rules.resolve(REMOTE_REPOSITORY_ID);
        assert_eq!(table.maximum_symbol_fanout, expected_fanout);
    }
    let (unrelated_table, _source) = overridden.resolve(UNRELATED_REMOTE_REPOSITORY_ID);
    assert_eq!(
        unrelated_table.maximum_symbol_fanout, DEFAULT_MAX_SYMBOL_FANOUT,
        "an override must not reach a repository it does not name"
    );
}

#[test]
fn an_invalid_rule_table_refuses_and_names_the_source_it_came_from() {
    let cases = [
        (
            ReviewOrderRules { global: rule_table_with_fanout(0), ..ReviewOrderRules::default() },
            IpcReviewOrderRuleSource::Global,
        ),
        (
            rules_with_repository_override(REMOTE_REPOSITORY_ID, rule_table_with_fanout(0)),
            IpcReviewOrderRuleSource::RepositoryOverride,
        ),
    ];
    assert_eq!(
        cases.len(),
        source_variant_count(
            include_str!("../../../crates/shared-types/src/ipc_refusal.rs"),
            "IpcReviewOrderRuleSource"
        ),
        "every rule table source must have a refusal case"
    );
    for (rules, expected_source) in cases {
        let (table, source) = rules.resolve(REMOTE_REPOSITORY_ID);
        let rejection =
            table.validated(&source).expect_err("a table outside the fanout bounds must refuse");
        assert_eq!(
            ipc_order_rules_refusal(&IpcError::from(rejection)),
            (expected_source, IpcReviewOrderRulesRefusal::SymbolFanoutOutOfRange)
        );
    }
}

#[tokio::test]
async fn a_changed_rule_digest_recomputes_while_an_unchanged_one_serves_the_published_analysis() {
    let directory = tempfile::tempdir().unwrap();
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let (base, head) = committed_pair(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target_with_head(head.clone());
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;

    let capture_script = || {
        vec![
            response(github_repository_for_capture()),
            response(github_pull_for_capture(&head, 1)),
            response(json!({"merge_base_commit":{"sha":base}})),
            response(json!([github_changed_file()])),
            response(github_pull_for_capture(&head, 1)),
        ]
    };
    let capture_paths = vec![
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, head),
        "/repositories/42/pulls/7/files".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
    ];
    assert_eq!(capture_paths.len(), 5, "one capture must make every fenced request");
    let transport = ScriptedTransport::new(
        capture_script()
            .into_iter()
            .chain(capture_script())
            .chain(capture_script())
            .collect::<Vec<_>>(),
    );
    let account_scope = scope();
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&account_scope, Arc::clone(&transport)),
    )
    .await;
    let review = WorkspaceReview {
        connection_id: "fixture-connection".to_owned(),
        remote_id: REMOTE_REPOSITORY_ID.to_owned(),
        full_path: "fixture/repository".to_owned(),
        number: PULL_REQUEST_NUMBER as u64,
    };

    let published_manifest = analyze_pull_request_manifest_impl(
        review.clone(),
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await
    .unwrap();
    let published = load_analysis(&store, published_manifest.scope).await.unwrap().unwrap();
    assert_eq!(
        published.order_rule_digest,
        ReviewOrderRuleTable::default().digest(),
        "an unconfigured repository publishes under the default table digest"
    );
    let warm_manifest = analyze_pull_request_manifest_impl(
        review.clone(),
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await
    .unwrap();
    let warm = load_analysis(&store, warm_manifest.scope).await.unwrap().unwrap();
    assert_eq!(warm, published, "an unchanged digest must serve the published analysis");
    assert_eq!(
        transport.paths(),
        [capture_paths.clone(), capture_paths.clone()].concat(),
        "a cache hit must still be fenced against a fresh capture"
    );

    let changed = settings_with_global_fanout(DEFAULT_MAX_SYMBOL_FANOUT + 1);
    assert_ne!(
        changed.review_order.global.digest(),
        published.order_rule_digest,
        "the test settings must move the rule digest"
    );
    store::put_app_settings(&store, &changed).unwrap();
    assert_eq!(
        get_review_analysis_impl(
            review.clone(),
            &store,
            &provider,
            &ReviewRepositoryService::new(directory.path().join("app")),
            &Channel::new(|_| Ok(()))
        )
        .await
        .unwrap(),
        None,
        "a stale digest must not be served from the cache"
    );
    let recomputed_manifest = analyze_pull_request_manifest_impl(
        review,
        &store,
        &provider,
        &credentials(),
        &ReviewRepositoryService::new(directory.path().join("app")),
        &Channel::new(|_| Ok(())),
    )
    .await
    .unwrap();
    let recomputed = load_analysis(&store, recomputed_manifest.scope).await.unwrap().unwrap();
    assert_eq!(recomputed.order_rule_digest, changed.review_order.global.digest());
    assert_ne!(recomputed.order_rule_digest, published.order_rule_digest);
    let recompute_paths = [capture_paths.clone(), capture_paths.clone(), capture_paths].concat();
    assert_eq!(recompute_paths.len(), 15, "every analyze must repeat every fenced request");
    transport.assert_paths(&recompute_paths);
}

const MINIMUM_MANAGED_OBJECT_POPULATION: usize = 6;
const MINIMUM_MANAGED_FILE_POPULATION: usize = 1;
const EXPECTED_MANAGED_WANTS: usize = 2;
const EXPECTED_MANAGED_FETCHES: usize = 1;
const EXPECTED_MANAGED_CHANGED_FILES: u64 = 1;
const EXPECTED_CAPTURE_REQUESTS: usize = 5;
const EXPECTED_FAST_CAPTURE_REQUESTS: usize = 4;
const EXPECTED_STALE_HEAD_CAPTURE_REQUESTS: usize = EXPECTED_FAST_CAPTURE_REQUESTS + 2;
const EXPECTED_RETRY_CAPTURE_REQUESTS: usize =
    EXPECTED_FAST_CAPTURE_REQUESTS + EXPECTED_CAPTURE_REQUESTS;
const FIXTURE_TRANSFER_BYTES: usize = 128;
const MANAGED_FIXTURE_PATH: &str = "review-sandboxes-v1/github.com/42";
const SHARED_START_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
const LARGE_LINKED_START_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

#[test]
fn image_preview_uses_provider_specific_base_revision() {
    let mut captured = capture(scope());
    assert_eq!(image_provider_base_oid(&captured), captured.before.target_tip);
    captured.identity.provider_kind = ProviderKind::GitLab;
    assert_eq!(image_provider_base_oid(&captured), captured.comparison_candidate.oid);
}

#[tokio::test]
async fn unlinked_review_image_diff_uses_managed_comparison_without_analysis() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    fixture.prepare_image_capture();
    let diff = get_review_image_diff_impl(
        ReviewImageDiffInput {
            review: workspace_review(),
            base_oid: Some(TARGET_TIP_OID.to_owned()),
            head_oid: fixture.head.clone(),
            path: "src.rs".to_owned(),
            previous_path: None,
        },
        &fixture.provider,
        &fixture.service,
    )
    .await
    .expect("managed review diff")
    .expect("changed file");
    assert!(!diff.hunks.is_empty());
    assert_eq!(diff.hunks.len(), 1);
    assert_eq!(diff.old_path.as_deref(), Some("src.rs"));
    assert_eq!(diff.new_path.as_deref(), Some("src.rs"));
    assert_eq!(fixture.transport.paths().len(), EXPECTED_CAPTURE_REQUESTS);
}

#[tokio::test]
async fn review_image_diff_accepts_an_unspecified_base_with_a_fenced_head() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    fixture.prepare_image_capture();
    let diff = get_review_image_diff_impl(
        ReviewImageDiffInput {
            review: workspace_review(),
            base_oid: None,
            head_oid: fixture.head.clone(),
            path: "src.rs".to_owned(),
            previous_path: None,
        },
        &fixture.provider,
        &fixture.service,
    )
    .await
    .expect("managed review diff")
    .expect("changed file");
    assert!(diff.old_blob.is_some());
    assert!(diff.new_blob.is_some());
    assert!(diff.old_blob.as_ref().expect("old blob").bytes > 0);
    assert!(diff.new_blob.as_ref().expect("new blob").bytes > 0);
    let oid = diff.new_blob.expect("new blob").oid.expect("new object id");
    fixture.prepare_image_capture();
    let read = read_review_image_blob_impl(
        workspace_review(),
        None,
        fixture.head.clone(),
        oid,
        &fixture.provider,
        &fixture.service,
    )
    .await
    .expect("managed review blob read");
    assert!(matches!(read, ImageBlobRead::Unsupported { size } if size > 0));
}

#[tokio::test]
async fn review_image_diff_rejects_an_empty_present_base() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    fixture.prepare_image_capture();
    let result = get_review_image_diff_impl(
        ReviewImageDiffInput {
            review: workspace_review(),
            base_oid: Some(String::new()),
            head_oid: fixture.head.clone(),
            path: "src.rs".to_owned(),
            previous_path: None,
        },
        &fixture.provider,
        &fixture.service,
    )
    .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn unlinked_review_blob_read_uses_managed_repository_without_analysis() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    fixture.prepare_image_capture();
    let source = git2::Repository::open(&fixture.worktree).expect("source repository");
    let head = source.find_commit(fixture.head.parse().expect("head oid")).expect("head commit");
    let tree = head.tree().expect("head tree");
    let blob = tree.get_path(Path::new("src.rs")).expect("changed file blob");
    let result = read_review_image_blob_impl(
        workspace_review(),
        Some(TARGET_TIP_OID.to_owned()),
        fixture.head.clone(),
        blob.id().to_string(),
        &fixture.provider,
        &fixture.service,
    )
    .await
    .expect("managed review blob read");
    assert!(matches!(result, ImageBlobRead::Unsupported { size } if size > 0));
    assert_eq!(fixture.transport.paths().len(), EXPECTED_CAPTURE_REQUESTS);
}

#[tokio::test]
async fn shared_start_publishes_cached_review_without_analysis() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    assert!(
        fixture
            .store
            .current_review_analysis_scope(selector(&fixture.target))
            .await
            .expect("analysis scope")
            .is_none()
    );
    let manifest = gitvane_core::review_analysis_start::start_review_analysis(
        workspace_review(),
        fixture.directory.path().join("app"),
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
        gitvane_core::review_analysis_start::ReviewObservers {
            progress: Arc::new(|_| Ok(())),
            pages: None,
        },
        None,
    )
    .await
    .expect("shared analysis start");
    assert!(manifest.complete);
    assert_eq!(manifest.scope.head_oid, fixture.head);
    assert_eq!(manifest.scope.base_oid, fixture.base);
    assert!(!manifest.file_ids.is_empty());
}

#[tokio::test]
async fn shared_start_uses_complete_provider_inventory_when_linked_head_cannot_be_read() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    let _grant = link_admitted_repository(
        &fixture.store,
        fixture.target.repository.clone(),
        &fixture.worktree,
    )
    .await;
    let (prefix, suffix) = fixture.head.split_at(2);
    let object = fixture.worktree.join(".git/objects").join(prefix).join(suffix);
    assert!(object.is_file());
    std::fs::remove_file(&object).expect("remove linked head object");
    std::fs::write(&object, b"invalid commit object").expect("corrupt linked head");
    assert!(
        git_engine::review_head_commit_present(
            fixture.worktree.to_str().expect("linked path"),
            &fixture.head,
        )
        .is_err()
    );

    let manifest = gitvane_core::review_analysis_start::start_review_analysis(
        workspace_review(),
        fixture.directory.path().join("app"),
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
        gitvane_core::review_analysis_start::ReviewObservers {
            progress: Arc::new(|_| Ok(())),
            pages: None,
        },
        None,
    )
    .await
    .expect("complete provider inventory remains usable");
    assert!(manifest.complete);
    assert_eq!(manifest.scope.head_oid, fixture.head);
    assert_eq!(manifest.scope.base_oid, fixture.base);
    assert!(manifest.file_ids.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    fixture.assert_captured_requests();
}

#[tokio::test]
async fn shared_start_retries_complete_provider_inventory_when_linked_base_cannot_be_read() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    let _grant = link_admitted_repository(
        &fixture.store,
        fixture.target.repository.clone(),
        &fixture.worktree,
    )
    .await;
    let (prefix, suffix) = fixture.base.split_at(2);
    let object = fixture.worktree.join(".git/objects").join(prefix).join(suffix);
    assert!(object.is_file());
    std::fs::remove_file(&object).expect("remove linked base object");
    std::fs::write(&object, b"invalid commit object").expect("corrupt linked base");
    let linked_path = fixture.worktree.to_str().expect("linked path");
    assert!(
        git_engine::review_head_commit_present(linked_path, &fixture.head)
            .expect("linked head remains readable")
    );
    assert!(
        git_engine::review_commit_pair_present(linked_path, &fixture.base, &fixture.head).is_err()
    );
    *fixture.transport.replies.lock().unwrap() = vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&fixture.head, EXPECTED_MANAGED_CHANGED_FILES)),
        response(json!({"merge_base_commit":{"sha":fixture.base}})),
        response(github_pull_for_capture(&fixture.head, EXPECTED_MANAGED_CHANGED_FILES)),
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&fixture.head, EXPECTED_MANAGED_CHANGED_FILES)),
        response(json!({"merge_base_commit":{"sha":fixture.base}})),
        response(json!([github_changed_file()])),
        response(github_pull_for_capture(&fixture.head, EXPECTED_MANAGED_CHANGED_FILES)),
    ]
    .into();

    let manifest = gitvane_core::review_analysis_start::start_review_analysis(
        workspace_review(),
        fixture.directory.path().join("app"),
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
        gitvane_core::review_analysis_start::ReviewObservers {
            progress: Arc::new(|_| Ok(())),
            pages: None,
        },
        None,
    )
    .await
    .expect("complete provider inventory remains usable");
    assert!(manifest.complete);
    assert_eq!(manifest.scope.head_oid, fixture.head);
    assert_eq!(manifest.scope.base_oid, fixture.base);
    assert!(manifest.file_ids.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    let expected = [
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, fixture.head),
        "/repositories/42/pulls/7".to_owned(),
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, fixture.head),
        "/repositories/42/pulls/7/files".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
    ];
    let requests = fixture.transport.paths();
    assert_eq!(requests.len(), EXPECTED_RETRY_CAPTURE_REQUESTS);
    fixture.transport.assert_paths(&expected);
}

#[tokio::test]
async fn shared_start_uses_current_local_head_when_cached_head_is_stale() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).expect("worktree directory");
    let (base, head) = committed_pair(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).expect("store"));
    let target = target_with_head(HEAD_OID.to_owned());
    store.upsert_provider_account(target.account.clone()).await.expect("account");
    store.upsert_provider_repository(target.repository.clone()).await.expect("repository");
    store.upsert_pull_request(target.pull_request.clone()).await.expect("pull request");
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;
    let path = worktree.to_str().expect("linked path");
    assert!(!git_engine::review_head_commit_present(path, HEAD_OID).expect("cached head probe"));
    assert!(git_engine::review_head_commit_present(path, &head).expect("current head probe"));
    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, EXPECTED_MANAGED_CHANGED_FILES)),
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, EXPECTED_MANAGED_CHANGED_FILES)),
        response(json!({"merge_base_commit":{"sha":base}})),
        response(github_pull_for_capture(&head, EXPECTED_MANAGED_CHANGED_FILES)),
    ]);
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&scope(), Arc::clone(&transport)),
    )
    .await;
    let manifest = gitvane_core::review_analysis_start::start_review_analysis(
        workspace_review(),
        directory.path().join("app"),
        &store,
        &provider,
        crate::ipc::dispatch::repository_scope_handle(),
        gitvane_core::review_analysis_start::ReviewObservers {
            progress: Arc::new(|_| Ok(())),
            pages: None,
        },
        None,
    )
    .await
    .expect("local current head analysis");
    assert!(manifest.complete);
    assert_eq!(manifest.scope.head_oid, head);
    assert_eq!(manifest.scope.base_oid, base);
    assert!(manifest.file_ids.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    let paths = transport.paths();
    assert_eq!(paths.len(), EXPECTED_STALE_HEAD_CAPTURE_REQUESTS);
    transport.assert_paths(&[
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, head),
        "/repositories/42/pulls/7".to_owned(),
    ]);
    assert!(!directory.path().join("app").join(MANAGED_FIXTURE_PATH).exists());
}

#[tokio::test]
async fn gv_start_analyzes_cached_review_without_a_manifest() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    fixture.break_unrelated_managed_ref();
    let review = serde_json::to_string(&workspace_review()).expect("review payload");
    let output = gitvane_cli::commands::review_analysis::run_with_context(
        gitvane_cli::commands::review_analysis::AnalysisCommand::Start { review },
        fixture.directory.path().join("app"),
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
    )
    .await
    .expect("gv analysis start");
    assert_eq!(output.command, "review.analysis.start");
    assert_eq!(output.result["scope"]["headOid"], fixture.head);
    assert_eq!(output.result["complete"], true);
    assert!(
        output.result["summary"]
            .as_str()
            .expect("summary")
            .contains("Hotspot history unavailable:")
    );
    assert!(output.text.contains("files"));
    let json: Value = serde_json::from_str(
        &gitvane_cli::Reply::from_output(&output).to_json().expect("CLI start JSON"),
    )
    .expect("CLI start reply");
    assert_eq!(json["status"], "success");
    assert_eq!(json["result"], output.result);
    assert!(
        fixture
            .store
            .current_review_analysis_scope(selector(&fixture.target))
            .await
            .expect("current analysis scope")
            .is_some()
    );
}

#[tokio::test]
async fn gv_cached_review_manifest_page_diff_and_marks_have_human_and_json_results() {
    use gitvane_cli::commands::review_analysis::{AnalysisCommand, run_with_context};
    use gitvane_cli::commands::review_mark::{ReviewMarkCommand, run_with_context as run_mark};

    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = fixture.analyze().await.expect("review analyzed");
    assert!(!analysis.files.is_empty());
    let app_dir = fixture.directory.path().join("app");
    let review = serde_json::to_string(&workspace_review()).expect("review payload");
    let manifest = run_with_context(
        AnalysisCommand::Manifest { review: review.clone() },
        app_dir.clone(),
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
    )
    .await
    .expect("CLI manifest");
    assert_eq!(manifest.command, "review.analysis.manifest");
    assert_eq!(manifest.result["scope"]["headOid"], analysis.scope.head_oid);
    assert!(manifest.text.contains("files"));

    let page = run_with_context(
        AnalysisCommand::Page { review: review.clone(), ordinal: 0 },
        app_dir.clone(),
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
    )
    .await
    .expect("CLI page");
    assert_eq!(page.command, "review.analysis.page");
    assert!(!page.result["files"].as_array().expect("page files").is_empty());
    assert!(page.text.contains(&analysis.files[0].path));

    let scope = serde_json::to_string(&analysis.scope).expect("scope payload");
    let diff = run_with_context(
        AnalysisCommand::FileDiff { scope: scope.clone(), file_id: analysis.files[0].id.clone() },
        app_dir,
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
    )
    .await
    .expect("CLI diff");
    assert_eq!(diff.command, "review.analysis.file-diff");
    assert!(!diff.result.is_null());
    assert!(diff.text.contains(&analysis.files[0].path));

    let mark = shared_types::review_marks::ReviewMarkRequest {
        review: workspace_review(),
        scope: analysis.scope.clone(),
        node_id: ReviewNodeId::File { file_id: analysis.files[0].id.clone() },
    };
    let payload = serde_json::to_string(&mark).expect("mark payload");
    let set = run_mark(
        ReviewMarkCommand::Set { payload: payload.clone() },
        &fixture.store,
        &fixture.provider,
    )
    .await
    .expect("CLI mark set");
    assert_eq!(set.command, "review.mark.set");
    assert_eq!(set.result["current"].as_array().expect("current marks").len(), 1);
    assert_eq!(set.text, "1 review marks\n");
    let listed =
        run_mark(ReviewMarkCommand::List { review, scope }, &fixture.store, &fixture.provider)
            .await
            .expect("CLI mark list");
    assert_eq!(listed.result, set.result);
    assert!(!listed.text.is_empty());
    let cleared = run_mark(ReviewMarkCommand::Clear { payload }, &fixture.store, &fixture.provider)
        .await
        .expect("CLI mark clear");
    assert!(cleared.result["current"].as_array().expect("cleared marks").is_empty());
    assert_eq!(cleared.text, "0 review marks\n");
    for output in [&manifest, &page, &diff, &set, &listed, &cleared] {
        let json: Value = serde_json::from_str(
            &gitvane_cli::Reply::from_output(output).to_json().expect("CLI JSON"),
        )
        .expect("CLI reply");
        assert_eq!(json["status"], "success");
        assert_eq!(json["command"], output.command);
        assert_eq!(json["result"], output.result);
    }
}

#[tokio::test]
async fn managed_file_diff_survives_a_link_without_a_recorded_worktree() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = fixture.analyze().await.expect("review analyzed");
    assert!(!analysis.files.is_empty());
    let file_id = analysis.files[0].id.clone();
    let _grant = link_admitted_repository(
        &fixture.store,
        fixture.target.repository.clone(),
        &fixture.worktree,
    )
    .await;
    let link = fixture
        .store
        .find_repository_provider_link_by_provider_repository(fixture.target.repository.id.clone())
        .await
        .expect("repository link")
        .expect("linked repository");
    assert_eq!(
        fixture
            .store
            .list_worktrees(link.local_repository_id)
            .await
            .expect("recorded worktrees")
            .len(),
        0
    );
    let diff = gitvane_core::review_analysis::get_review_file_diff_for_review(
        analysis.scope.clone(),
        file_id.clone(),
        fixture.directory.path().join("app"),
        &fixture.store,
        &fixture.provider,
        Arc::new(workspace_runtime::repository_scope::RepositoryScope::default()),
        Arc::new(|| Ok(())),
    )
    .await
    .expect("managed review file diff");
    assert!(diff.is_some());
    let cli = gitvane_cli::commands::review_analysis::run_with_context(
        gitvane_cli::commands::review_analysis::AnalysisCommand::FileDiff {
            scope: serde_json::to_string(&analysis.scope).expect("scope payload"),
            file_id: file_id.clone(),
        },
        fixture.directory.path().join("app"),
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
    )
    .await
    .expect("CLI review file diff");
    assert_eq!(cli.command, "review.analysis.file-diff");
    let mut cli_diff = cli.result;
    let mut managed_diff = serde_json::to_value(&diff).expect("managed diff JSON");
    let cli_context = cli_diff["context"]["id"].as_str().expect("CLI context ID").to_owned();
    let managed_context =
        managed_diff["context"]["id"].as_str().expect("managed context ID").to_owned();
    assert!(!cli_context.is_empty());
    assert!(!managed_context.is_empty());
    assert_ne!(cli_context, managed_context);
    cli_diff["context"]["id"] = serde_json::Value::Null;
    managed_diff["context"]["id"] = serde_json::Value::Null;
    assert_eq!(cli_diff, managed_diff);
    let gui_diff = get_review_file_diff_impl(
        analysis.scope,
        file_id,
        JobId { query_key: "linked-without-worktree-record".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &Arc::new(ReviewRepositoryService::new(fixture.directory.path().join("app"))),
    )
    .await
    .expect("GUI review file diff");
    assert!(gui_diff.is_some());
    let mut gui_diff = serde_json::to_value(&gui_diff).expect("GUI diff JSON");
    let mut linked_diff = serde_json::to_value(&diff).expect("linked diff JSON");
    let gui_context = gui_diff["context"]["id"].as_str().expect("GUI context ID");
    let linked_context = linked_diff["context"]["id"].as_str().expect("linked context ID");
    assert!(!gui_context.is_empty());
    assert!(!linked_context.is_empty());
    gui_diff["context"]["id"] = serde_json::Value::Null;
    linked_diff["context"]["id"] = serde_json::Value::Null;
    assert_eq!(gui_diff, linked_diff);
}

#[tokio::test]
async fn missing_managed_repository_returns_unavailable_file_diff() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = fixture.analyze().await.expect("review analyzed");
    assert!(!analysis.files.is_empty());
    let file_id = analysis.files[0].id.clone();
    std::fs::remove_dir_all(fixture.sandbox()).expect("managed repository removed");
    let diff = gitvane_core::review_analysis::get_review_file_diff_for_review(
        analysis.scope.clone(),
        file_id.clone(),
        fixture.directory.path().join("app"),
        &fixture.store,
        &fixture.provider,
        Arc::new(workspace_runtime::repository_scope::RepositoryScope::default()),
        Arc::new(|| Ok(())),
    )
    .await
    .expect("missing repository is unavailable");
    assert!(diff.is_none());
    let gui_diff = get_review_file_diff_impl(
        analysis.scope,
        file_id,
        JobId { query_key: "missing-managed-review-file".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &Arc::new(ReviewRepositoryService::new(fixture.directory.path().join("app"))),
    )
    .await
    .expect("GUI missing repository is unavailable");
    assert!(gui_diff.is_none());
}

#[tokio::test]
async fn gui_precompute_uses_shared_start_for_managed_review() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    let queue = ReviewPrecomputeQueue::default();
    let review_id = fixture.target.pull_request.id.as_str().to_owned();
    let head_oid = fixture.head.clone();
    let provider = Arc::clone(&fixture.provider);
    let store = Arc::clone(&fixture.store);
    let service = Arc::new(ReviewRepositoryService::new(fixture.directory.path().join("app")));
    let mut status = queue
        .enqueue_with_subscription(
            fixture.target.account.id.as_str().to_owned(),
            review_id,
            head_oid,
            ReviewOrderRuleTable::default().digest(),
            move |sink, cancellation| {
                review_precompute_work(
                    workspace_review(),
                    sink,
                    cancellation,
                    store,
                    provider,
                    credentials(),
                    service,
                )
            },
        )
        .expect("precompute queued");
    tokio::time::timeout(SHARED_START_DEADLINE, async {
        loop {
            let update = status.borrow_and_update().clone();
            match update {
                ReviewPrecomputeStatus::Finished(result) => break result,
                ReviewPrecomputeStatus::Cancelled => panic!("precompute cancelled"),
                ReviewPrecomputeStatus::Progress(_) => status.changed().await.expect("status"),
            }
        }
    })
    .await
    .expect("precompute deadline")
    .expect("shared analysis published");
    let published = fixture
        .store
        .current_review_analysis_scope(selector(&fixture.target))
        .await
        .expect("current scope");
    assert!(published.is_some());
}

#[tokio::test]
async fn gui_precompute_uses_linked_inventory_without_provider_files() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).expect("worktree directory");
    let (base, head) = committed_large_pair(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).expect("store"));
    let target = target_with_head(head.clone());
    store.upsert_provider_account(target.account.clone()).await.expect("account");
    store.upsert_provider_repository(target.repository.clone()).await.expect("repository");
    store.upsert_pull_request(target.pull_request.clone()).await.expect("pull request");
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;
    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, LARGE_REVIEW_FILE_COUNT as u64)),
        response(json!({"merge_base_commit":{"sha":base}})),
        response(github_pull_for_capture(&head, LARGE_REVIEW_FILE_COUNT as u64)),
    ]);
    let provider = Arc::new(
        connected_service(
            Arc::clone(&store),
            &target.account,
            connection_with_transport(&scope(), Arc::clone(&transport)),
        )
        .await,
    );
    let queue = ReviewPrecomputeQueue::default();
    let service = Arc::new(ReviewRepositoryService::new(directory.path().join("app")));
    let work_store = Arc::clone(&store);
    let mut status = queue
        .enqueue_with_subscription(
            target.account.id.as_str().to_owned(),
            target.pull_request.id.as_str().to_owned(),
            head.clone(),
            ReviewOrderRuleTable::default().digest(),
            move |sink, cancellation| {
                review_precompute_work(
                    workspace_review(),
                    sink,
                    cancellation,
                    work_store,
                    provider,
                    credentials(),
                    service,
                )
            },
        )
        .expect("precompute queued");
    tokio::time::timeout(LARGE_LINKED_START_DEADLINE, async {
        loop {
            let current = status.borrow_and_update().clone();
            match current {
                ReviewPrecomputeStatus::Finished(result) => break result,
                ReviewPrecomputeStatus::Cancelled => panic!("precompute cancelled"),
                ReviewPrecomputeStatus::Progress(_) => status.changed().await.expect("status"),
            }
        }
    })
    .await
    .expect("precompute deadline")
    .expect("linked analysis published");
    let scope = ReviewAnalysisScope {
        provider_kind: DtoProviderKind::GitHub,
        provider_account_id: target.account.id.as_str().to_owned(),
        provider_repository_id: target.repository.id.as_str().to_owned(),
        pull_request_id: target.pull_request.id.as_str().to_owned(),
        base_oid: base,
        head_oid: head.clone(),
    };
    let manifest =
        store.get_review_analysis_manifest(scope).await.expect("manifest").expect("published");
    assert!(manifest.complete);
    assert!(manifest.file_ids.len() >= MINIMUM_LARGE_REVIEW_FILES);
    assert_eq!(manifest.file_ids.len(), LARGE_REVIEW_FILE_COUNT);
    let paths = transport.paths();
    assert_eq!(paths.len(), EXPECTED_FAST_CAPTURE_REQUESTS);
    transport.assert_paths(&[
        "/repos/fixture/repository".to_owned(),
        "/repositories/42/pulls/7".to_owned(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, head),
        "/repositories/42/pulls/7".to_owned(),
    ]);
    assert!(!directory.path().join("app").join(MANAGED_FIXTURE_PATH).exists());
}

#[test]
fn absent_review_manifest_is_a_typed_empty_result() {
    let absent = optional_review_analysis_manifest(Err(IpcError::not_found("no plan")));
    assert!(matches!(absent, Ok(None)));
    let failure = optional_review_analysis_manifest(Err(IpcError::from(Error::Ipc {
        detail: "store unavailable".to_owned(),
    })));
    assert!(matches!(failure, Err(IpcError { code: IpcErrorCode::Ipc, .. })));
}

struct ManagedCommandFixture {
    directory: tempfile::TempDir,
    worktree: std::path::PathBuf,
    store: Arc<store::SqlStore>,
    provider: Arc<ProviderService>,
    target: ResolvedReviewTarget,
    service: Arc<ReviewRepositoryService>,
    transport: Arc<ScriptedTransport>,
    wants: Arc<Mutex<Vec<Vec<git2::Oid>>>>,
    base: String,
    head: String,
}

impl ManagedCommandFixture {
    fn prepare_image_capture(&self) {
        *self.transport.replies.lock().unwrap() = vec![
            response(github_repository_for_capture()),
            response(github_repository_for_capture()),
            response(github_pull_for_capture(&self.head, EXPECTED_MANAGED_CHANGED_FILES)),
            response(json!({"merge_base_commit":{"sha":self.base}})),
            response(github_pull_for_capture(&self.head, EXPECTED_MANAGED_CHANGED_FILES)),
        ]
        .into();
    }

    fn break_unrelated_managed_ref(&self) {
        let reference = self.sandbox().join("refs/heads/broken");
        std::fs::create_dir_all(reference.parent().expect("reference parent"))
            .expect("reference directory");
        std::fs::write(reference, format!("{HEAD_OID}\n")).expect("broken unrelated ref");
        assert!(
            git_engine::get_commit_graph(self.sandbox().to_str().expect("sandbox path")).is_err()
        );
    }

    async fn prepare_managed_repository(&self) {
        let connection = self
            .provider
            .review_capture_connection(&workspace_review().connection_id)
            .await
            .expect("review connection");
        let identity = managed_identity(&connection, &self.target.account, &self.target.repository)
            .expect("managed identity");
        let scope = ReviewAnalysisScope {
            provider_kind: DtoProviderKind::GitHub,
            provider_account_id: self.target.account.id.as_str().to_owned(),
            provider_repository_id: self.target.repository.id.as_str().to_owned(),
            pull_request_id: self.target.pull_request.id.as_str().to_owned(),
            base_oid: self.base.clone(),
            head_oid: self.head.clone(),
        };
        let request =
            managed_request(&identity, &scope, workspace_review().number).expect("managed request");
        self.service
            .prepare(request, scope, Arc::new(FixtureCredentials), None)
            .await
            .expect("review repository prepared");
    }

    async fn new(stale: bool, offline: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let worktree = directory.path().join("fixture-remote");
        std::fs::create_dir(&worktree).unwrap();
        let (base, head) = committed_pair(&worktree);
        let source = git2::Repository::open(&worktree).unwrap();
        let mut population = 0;
        source
            .odb()
            .unwrap()
            .foreach(|_| {
                population += 1;
                true
            })
            .unwrap();
        assert!(population >= MINIMUM_MANAGED_OBJECT_POPULATION);
        let app = directory.path().join("app");
        let store = Arc::new(store::open_app_sql_store(&app).unwrap());
        let mut target = target_with_head(if stale { HEAD_OID.to_owned() } else { head.clone() });
        target.pull_request.base_oid = Some(CommitOid::parse(TARGET_TIP_OID).unwrap());
        store.upsert_provider_account(target.account.clone()).await.unwrap();
        store.upsert_provider_repository(target.repository.clone()).await.unwrap();
        store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
        let transport = ScriptedTransport::new(vec![
            response(github_repository_for_capture()),
            response(github_pull_for_capture(&head, EXPECTED_MANAGED_CHANGED_FILES)),
            response(json!({"merge_base_commit":{"sha":base}})),
            response(json!([github_changed_file()])),
            response(github_pull_for_capture(&head, EXPECTED_MANAGED_CHANGED_FILES)),
        ]);
        let provider = Arc::new(
            connected_service(
                Arc::clone(&store),
                &target.account,
                connection_with_transport(&scope(), Arc::clone(&transport)),
            )
            .await,
        );
        let source_path = worktree.clone();
        let wants = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&wants);
        let service = Arc::new(ReviewRepositoryService::with_preparer(
            app,
            Arc::new(move |root, request, control| {
                git_engine::managed_review::ensure_managed_review_repository_with_driver(
                    root,
                    request,
                    control,
                    &|destination, wanted, control| {
                        observed.lock().unwrap().push(wanted.to_vec());
                        if offline {
                            return Err(repository_refused(ReviewRepositoryRejection::Offline));
                        }
                        let source = git2::Repository::open(&source_path).unwrap();
                        assert!(!wanted.is_empty());
                        assert!(wanted.len() <= EXPECTED_MANAGED_WANTS);
                        let odb = source.odb().unwrap();
                        for oid in wanted {
                            let commit = source.find_commit(*oid).unwrap();
                            let tree = commit.tree().unwrap();
                            assert!(!tree.is_empty());
                            let mut objects = vec![*oid, tree.id()];
                            objects.extend(tree.iter().map(|entry| entry.id()));
                            for object_id in objects {
                                let object = odb.read(object_id).unwrap();
                                assert_eq!(
                                    destination
                                        .odb()
                                        .unwrap()
                                        .write(object.kind(), object.data())
                                        .unwrap(),
                                    object_id
                                );
                            }
                        }
                        control.check_progress(FIXTURE_TRANSFER_BYTES, wanted.len())
                    },
                )
            }),
        ));
        Self { directory, worktree, store, provider, target, service, transport, wants, base, head }
    }

    async fn analyze(&self) -> Result<ReviewAnalysis, IpcError> {
        let manifest = analyze_pull_request_manifest_impl(
            workspace_review(),
            &self.store,
            &self.provider,
            &credentials(),
            &self.service,
            &Channel::new(|_| Ok(())),
        )
        .await?;
        load_analysis(&self.store, manifest.scope)
            .await
            .map_err(IpcError::from)?
            .ok_or_else(|| IpcError::not_found(MISSING_FIXTURE_ANALYSIS))
    }

    fn sandbox(&self) -> std::path::PathBuf {
        self.directory.path().join("app").join(MANAGED_FIXTURE_PATH)
    }

    fn assert_captured_requests(&self) {
        let requests = self.transport.paths();
        assert!(requests.len() >= EXPECTED_CAPTURE_REQUESTS);
        assert_eq!(requests.len(), EXPECTED_CAPTURE_REQUESTS);
        self.transport.assert_paths(&[
            "/repos/fixture/repository".to_owned(),
            "/repositories/42/pulls/7".to_owned(),
            format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, self.head),
            "/repositories/42/pulls/7/files".to_owned(),
            "/repositories/42/pulls/7".to_owned(),
        ]);
    }
}

#[tokio::test]
async fn no_link_analysis_and_cached_lookup_use_sandbox() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    assert!(
        fixture
            .store
            .find_repository_provider_link_by_provider_repository(
                fixture.target.repository.id.clone()
            )
            .await
            .unwrap()
            .is_none()
    );
    let analysis = fixture.analyze().await.unwrap();
    assert!(analysis.files.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    assert!(git2::Repository::open_bare(fixture.sandbox()).unwrap().is_bare());
    let unverified = match Arc::try_unwrap(connection(&scope())) {
        Ok(connected) => Connection::new(connected.account, connected.adapter, false),
        Err(_) => panic!("fixture connection must have a single owner"),
    };
    fixture
        .provider
        .install_test_connection(Arc::new(unverified), fixture.target.account.id.clone())
        .await;
    let offline = ReviewRepositoryService::with_preparer(
        fixture.directory.path().join("app"),
        Arc::new(|_, _, _| panic!("cached snapshot must never fetch")),
    );
    let cached = get_review_analysis_impl(
        workspace_review(),
        &fixture.store,
        &fixture.provider,
        &offline,
        &Channel::new(|_| Ok(())),
    )
    .await
    .unwrap();
    assert_eq!(cached, Some(analysis));
    assert_eq!(fixture.wants.lock().unwrap().len(), EXPECTED_MANAGED_FETCHES);
    fixture.assert_captured_requests();
    assert!(
        fixture
            .store
            .find_repository_provider_link_by_provider_repository(
                fixture.target.repository.id.clone()
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn manifest_and_page_lookup_read_published_chunks() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    fixture.prepare_managed_repository().await;
    fixture.break_unrelated_managed_ref();
    let analysis = fixture.analyze().await.unwrap();
    assert!(analysis.summary.contains("Hotspot history unavailable:"));
    let phases = Arc::new(Mutex::new(Vec::new()));
    let captured_phases = Arc::clone(&phases);
    let progress = Channel::new(move |body| {
        let update: ReviewRepositoryProgress = match body {
            tauri::ipc::InvokeResponseBody::Json(json) => serde_json::from_str(&json)?,
            tauri::ipc::InvokeResponseBody::Raw(bytes) => serde_json::from_slice(&bytes)?,
        };
        captured_phases.lock().unwrap().push(update.phase);
        Ok(())
    });
    let manifest = get_review_analysis_manifest_with_progress(
        workspace_review(),
        &fixture.store,
        &fixture.provider,
        &fixture.service,
        &progress,
        false,
    )
    .await
    .unwrap();
    assert_eq!(*phases.lock().unwrap(), vec![ReviewRepositoryPhase::Complete]);
    assert!(!analysis.stacks.is_empty());
    assert_eq!(manifest.stack_ids.len(), analysis.stacks.len());
    assert_eq!(manifest.scope, analysis.scope);
    assert_eq!(manifest.summary, analysis.summary);
    for (ordinal, stack) in analysis.stacks.iter().enumerate() {
        let page = get_review_analysis_page_impl(
            workspace_review(),
            u32::try_from(ordinal).unwrap(),
            &fixture.store,
            &fixture.provider,
            &fixture.service,
            &Channel::new(|_| Ok(())),
        )
        .await
        .unwrap();
        assert_eq!(page.stack, *stack);
        assert_eq!(page.ordinal, u32::try_from(ordinal).unwrap());
        let expected_next = if ordinal + 1 < analysis.stacks.len() {
            Some(u32::try_from(ordinal + 1).unwrap())
        } else {
            None
        };
        assert_eq!(page.next_ordinal, expected_next);
    }
    let missing = get_review_analysis_page_impl(
        workspace_review(),
        u32::try_from(analysis.stacks.len()).unwrap(),
        &fixture.store,
        &fixture.provider,
        &fixture.service,
        &Channel::new(|_| Ok(())),
    )
    .await;
    assert!(missing.is_err());
}

#[tokio::test]
async fn changed_review_rules_reject_manifest_and_page_lookups() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = fixture.analyze().await.unwrap();
    let review = workspace_review();
    let progress = Channel::new(|_| Ok(()));
    let manifest = get_review_analysis_manifest_with_progress(
        review.clone(),
        &fixture.store,
        &fixture.provider,
        &fixture.service,
        &progress,
        true,
    )
    .await
    .unwrap();
    assert_eq!(manifest.scope, analysis.scope);
    assert!(!manifest.stack_ids.is_empty());
    let changed = settings_with_global_fanout(DEFAULT_MAX_SYMBOL_FANOUT + 1);
    assert_ne!(changed.review_order.global.digest(), manifest.order_rule_digest);
    store::put_app_settings(&fixture.store, &changed).unwrap();
    let manifest_error = get_review_analysis_manifest_with_progress(
        review.clone(),
        &fixture.store,
        &fixture.provider,
        &fixture.service,
        &progress,
        true,
    )
    .await
    .expect_err("changed rules reject the manifest");
    let page_error = get_review_analysis_page_impl(
        review,
        0,
        &fixture.store,
        &fixture.provider,
        &fixture.service,
        &progress,
    )
    .await
    .expect_err("changed rules reject the page");
    assert_eq!(manifest_error.code, IpcErrorCode::NotFound);
    assert_eq!(page_error.code, manifest_error.code);
    assert_eq!(page_error.message, manifest_error.message);
    assert!(!analysis.files.is_empty());
    let file_id = analysis.files[0].id.clone();
    let mark_error = gitvane_core::review_analysis::validate_review_mark_scope(
        &workspace_review(),
        &analysis.scope,
        Some(&ReviewNodeId::File { file_id: file_id.clone() }),
        &fixture.store,
        &fixture.provider,
    )
    .await
    .map_err(IpcError::from)
    .expect_err("changed rules reject the file mark");
    assert_eq!(mark_error.code, manifest_error.code);
    let section_id =
        analysis.files[0].section_tree.as_ref().expect("analyzed file has sections").sections[0]
            .id
            .clone();
    let section_error = gitvane_core::review_analysis::validate_review_mark_scope(
        &workspace_review(),
        &analysis.scope,
        Some(&ReviewNodeId::Section { file_id: file_id.clone(), section_id }),
        &fixture.store,
        &fixture.provider,
    )
    .await
    .map_err(IpcError::from)
    .expect_err("changed rules reject the section mark");
    assert_eq!(section_error.code, manifest_error.code);
    let diff_error = get_review_file_diff_impl(
        analysis.scope,
        file_id,
        JobId { query_key: "stale-rule-diff".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    )
    .await
    .expect_err("changed rules reject the file diff");
    assert_eq!(diff_error.code, manifest_error.code);
}

#[tokio::test]
async fn linked_clone_is_preferred_without_creating_sandbox() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let _grant = link_admitted_repository(
        &fixture.store,
        fixture.target.repository.clone(),
        &fixture.worktree,
    )
    .await;
    let analysis = fixture.analyze().await.unwrap();
    assert!(analysis.files.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    assert!(!fixture.sandbox().exists());
    fixture.assert_captured_requests();
    assert!(fixture.wants.lock().unwrap().is_empty());
}

#[tokio::test]
async fn managed_analysis_file_diff_uses_same_scope() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = fixture.analyze().await.unwrap();
    assert!(analysis.files.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    let file = analysis.files.first().unwrap();
    let diff = get_review_file_diff_impl(
        analysis.scope.clone(),
        file.id.clone(),
        JobId { query_key: "managed-review-file".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    )
    .await
    .unwrap()
    .unwrap();
    let shared_types::DiffTarget::TreeToTree { old_sha, new_sha } = diff.context.unwrap().target
    else {
        panic!("managed projection must be tree-to-tree");
    };
    assert_eq!(old_sha, analysis.scope.base_oid);
    assert_eq!(new_sha, analysis.scope.head_oid);
    assert_eq!(fixture.wants.lock().unwrap().len(), EXPECTED_MANAGED_FETCHES);
    fixture.assert_captured_requests();
}

#[tokio::test]
async fn moved_capture_fence_prepares_only_healed_oids() {
    let fixture = ManagedCommandFixture::new(true, false).await;
    let analysis = fixture.analyze().await.unwrap();
    assert!(analysis.files.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    let wants = fixture.wants.lock().unwrap();
    assert!(!wants.is_empty());
    assert_eq!(wants.len(), EXPECTED_MANAGED_FETCHES);
    let requested: BTreeSet<_> = wants.first().unwrap().iter().map(ToString::to_string).collect();
    assert_eq!(requested.len(), EXPECTED_MANAGED_WANTS);
    assert_eq!(requested, BTreeSet::from([fixture.base.clone(), fixture.head.clone()]));
    assert!(!requested.contains(HEAD_OID));
    assert!(!requested.contains(TARGET_TIP_OID));
    assert_eq!(analysis.scope.head_oid, fixture.head);
    fixture.assert_captured_requests();
}

#[tokio::test]
async fn dangling_link_without_a_session_uses_managed_resolution() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let grant = link_admitted_repository(
        &fixture.store,
        fixture.target.repository.clone(),
        &fixture.worktree,
    )
    .await;
    let linked = resolve_review_target(&workspace_review(), &fixture.store, &fixture.provider)
        .await
        .unwrap();
    assert!(matches!(
        linked.repository_access.unwrap().as_ref(),
        ResolvedReviewRepository::Linked { .. }
    ));
    drop(grant);
    assert!(
        fixture
            .store
            .find_repository_provider_link_by_provider_repository(
                fixture.target.repository.id.clone()
            )
            .await
            .unwrap()
            .is_some()
    );
    let resolved = resolve_review_target(&workspace_review(), &fixture.store, &fixture.provider)
        .await
        .expect("managed resolution remains available");
    assert!(resolved.repository_access.is_none());
    assert!(!fixture.sandbox().exists());
}

#[tokio::test]
async fn offline_preparation_retains_link_local_recovery() {
    let fixture = ManagedCommandFixture::new(false, true).await;
    let error = fixture.analyze().await.expect_err("offline fetch must not publish readiness");
    assert!(matches!(
        error.refusal,
        Some(IpcRefusal::ReviewRepository {
            reason: crate::error::refusal::IpcReviewRepositoryRefusal::Offline
        })
    ));
    assert_eq!(fixture.wants.lock().unwrap().len(), EXPECTED_MANAGED_FETCHES);
    fixture.assert_captured_requests();
    assert!(
        fixture
            .store
            .current_review_analysis_scope(selector(&fixture.target))
            .await
            .unwrap()
            .is_none()
    );
    let _grant = link_admitted_repository(
        &fixture.store,
        fixture.target.repository.clone(),
        &fixture.worktree,
    )
    .await;
    let resolved = resolve_review_target(&workspace_review(), &fixture.store, &fixture.provider)
        .await
        .unwrap();
    assert!(matches!(
        resolved.repository_access.unwrap().as_ref(),
        ResolvedReviewRepository::Linked { .. }
    ));
}

#[tokio::test]
async fn precompute_failure_retains_link_local_repository_refusal() {
    const PRECOMPUTE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
    let fixture = ManagedCommandFixture::new(false, true).await;
    let queue = ReviewPrecomputeQueue::default();
    let key = fixture.target.pull_request.id.as_str().to_owned();
    let head = fixture.target.pull_request.head_oid.as_str().to_owned();
    queue
        .enqueue_with_progress(
            fixture.target.account.id.as_str().to_owned(),
            key.clone(),
            head.clone(),
            "fixture-order-rules".to_owned(),
            |sink, cancellation| {
                review_precompute_work(
                    workspace_review(),
                    sink,
                    cancellation,
                    Arc::clone(&fixture.store),
                    Arc::clone(&fixture.provider),
                    credentials(),
                    Arc::clone(&fixture.service),
                )
            },
        )
        .expect("admit precompute");
    let retained = tokio::time::timeout(PRECOMPUTE_DEADLINE, async {
        loop {
            if let Some(error) = queue.failure(&key, &head).expect("failure state") {
                break error;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("precompute settles");
    assert!(matches!(
        &retained,
        Error::ReviewPrecomputeFailed { source, .. }
            if matches!(source.as_ref(), Error::ReviewRepository { reason: ReviewRepositoryRejection::Offline })
    ));
    let ipc = IpcError::from(retained);
    assert!(matches!(
        ipc.refusal,
        Some(IpcRefusal::ReviewRepository {
            reason: crate::error::refusal::IpcReviewRepositoryRefusal::Offline
        })
    ));
}

#[tokio::test]
async fn failed_precompute_manifest_polls_preserve_failure_without_reenqueue() {
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
    const ACCOUNT: &str = "account";
    const REVIEW: &str = "review";
    const HEAD: &str = "head";
    const DIGEST: &str = "rules";
    const NEXT_DIGEST: &str = "new-rules";
    const FAILURE: &str = "precompute failed";
    const EXPECTED_POLLS: usize = 2;
    const EXPECTED_ENQUEUES: usize = 1;
    let queue = ReviewPrecomputeQueue::default();
    let enqueues = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let attempts = Arc::clone(&enqueues);
    let missing = Err(IpcError::not_found(MISSING_FIXTURE_ANALYSIS));
    assert!(
        manifest_poll_needs_precompute(&queue, REVIEW, HEAD, DIGEST, false, &missing)
            .expect("missing manifest schedules precompute")
    );
    queue
        .enqueue_with_progress(
            ACCOUNT.to_owned(),
            REVIEW.to_owned(),
            HEAD.to_owned(),
            DIGEST.to_owned(),
            |_, _| async move {
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(Error::Validation { reason: FAILURE.to_owned() })
            },
        )
        .expect("precompute admitted");
    tokio::time::timeout(DEADLINE, async {
        loop {
            if queue.failure(REVIEW, HEAD).expect("failure state").is_some() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("precompute settles");
    let errors = (0..EXPECTED_POLLS)
        .map(|_| {
            manifest_poll_needs_precompute(&queue, REVIEW, HEAD, DIGEST, false, &missing)
                .expect_err("failed precompute remains visible")
        })
        .collect::<Vec<_>>();
    assert_eq!(enqueues.load(std::sync::atomic::Ordering::SeqCst), EXPECTED_ENQUEUES);
    assert!(errors.len() > enqueues.load(std::sync::atomic::Ordering::SeqCst));
    assert!(errors.iter().all(|error| error.code == IpcErrorCode::ReviewPrecomputeFailed));
    assert!(errors.iter().all(|error| error.message.contains(FAILURE)));
    assert!(
        manifest_poll_needs_precompute(&queue, REVIEW, HEAD, NEXT_DIGEST, false, &missing)
            .expect("new input revision may retry")
    );
}

#[tokio::test]
async fn head_change_interrupts_managed_preparation_before_replacement_starts() {
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
    const DRIVER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
    const POLL: std::time::Duration = std::time::Duration::from_millis(1);
    let fixture = ManagedCommandFixture::new(false, false).await;
    let (entered, mut preparation_started) = tokio::sync::mpsc::unbounded_channel();
    let (cancelled, mut preparation_cancelled) = tokio::sync::mpsc::unbounded_channel();
    let (stopped, mut preparation_stopped) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_release = Arc::clone(&release);
    let service = Arc::new(ReviewRepositoryService::with_preparer(
        fixture.directory.path().join("app"),
        Arc::new(move |_, _, control| {
            entered.send(()).expect("preparation starts");
            let deadline = std::time::Instant::now() + DRIVER_DEADLINE;
            loop {
                match control.check() {
                    Ok(()) => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "preparation was not cancelled"
                        );
                        std::thread::sleep(POLL);
                    }
                    Err(error) => {
                        cancelled.send(()).expect("preparation observes cancellation");
                        while !worker_release.load(std::sync::atomic::Ordering::SeqCst) {
                            std::thread::sleep(POLL);
                        }
                        stopped.send(()).expect("preparation stops");
                        return Err(error);
                    }
                }
            }
        }),
    ));
    let queue = ReviewPrecomputeQueue::default();
    let account = fixture.target.account.id.as_str().to_owned();
    let key = fixture.target.pull_request.id.as_str().to_owned();
    let store = Arc::clone(&fixture.store);
    let provider = Arc::clone(&fixture.provider);
    queue
        .enqueue_with_progress(
            account.clone(),
            key.clone(),
            fixture.head.clone(),
            ReviewOrderRuleTable::default().digest(),
            move |sink, cancellation| {
                review_precompute_work(
                    workspace_review(),
                    sink,
                    cancellation,
                    store,
                    provider,
                    credentials(),
                    service,
                )
            },
        )
        .expect("enqueue original analysis");
    assert_eq!(
        tokio::time::timeout(DEADLINE, preparation_started.recv())
            .await
            .expect("preparation begins"),
        Some(())
    );
    let (replacement_started, mut replacement_received) = tokio::sync::mpsc::unbounded_channel();
    queue
        .enqueue_with_progress(
            account,
            key,
            HEAD_OID.to_owned(),
            ReviewOrderRuleTable::default().digest(),
            move |_, _| async move {
                replacement_started.send(()).expect("replacement starts");
                Ok(())
            },
        )
        .expect("enqueue replacement analysis");
    assert_eq!(
        tokio::time::timeout(DEADLINE, preparation_cancelled.recv())
            .await
            .expect("managed preparation observes cancellation"),
        Some(())
    );
    assert!(replacement_received.try_recv().is_err());
    release.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        tokio::time::timeout(DEADLINE, preparation_stopped.recv())
            .await
            .expect("managed preparation exits"),
        Some(())
    );
    assert_eq!(
        tokio::time::timeout(DEADLINE, replacement_received.recv())
            .await
            .expect("replacement gets account slot"),
        Some(())
    );
    queue.shutdown_and_drain().await.expect("drain jobs");
}

#[tokio::test]
async fn cancelled_managed_preparation_joins_worker_and_returns_cancellation() {
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
    const POLL: std::time::Duration = std::time::Duration::from_millis(1);
    let fixture = ManagedCommandFixture::new(false, false).await;
    let review_scope = cached_scope(&fixture.target).expect("review scope");
    let connection = connection(&scope());
    let identity =
        managed_identity(&connection, &fixture.target.account, &fixture.target.repository)
            .expect("managed identity");
    let request = managed_request(&identity, &review_scope, PULL_REQUEST_NUMBER as u64)
        .expect("managed request");
    let (started, mut worker_started) = tokio::sync::mpsc::unbounded_channel();
    let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_exited = Arc::clone(&exited);
    let service = ReviewRepositoryService::with_preparer(
        fixture.directory.path().join("app"),
        Arc::new(move |_, _, control| {
            started.send(()).expect("worker starts");
            loop {
                match control.check() {
                    Ok(()) => std::thread::sleep(POLL),
                    Err(error) => {
                        worker_exited.store(true, std::sync::atomic::Ordering::SeqCst);
                        return Err(error);
                    }
                }
            }
        }),
    );
    let (completed, mut result_received) = tokio::sync::mpsc::unbounded_channel();
    let queue = ReviewPrecomputeQueue::default();
    queue
        .enqueue_with_progress(
            fixture.target.account.id.as_str().to_owned(),
            fixture.target.pull_request.id.as_str().to_owned(),
            review_scope.head_oid.clone(),
            ReviewOrderRuleTable::default().digest(),
            move |_, cancellation| async move {
                let result = service
                    .prepare(
                        request,
                        review_scope,
                        Arc::new(FixtureCredentials),
                        Some(&cancellation),
                    )
                    .await;
                completed.send(result.map(|_| ())).expect("preparation returns");
                Ok(())
            },
        )
        .expect("enqueue preparation");
    assert_eq!(
        tokio::time::timeout(DEADLINE, worker_started.recv())
            .await
            .expect("worker starts promptly"),
        Some(())
    );
    queue.cancel(fixture.target.pull_request.id.as_str()).expect("cancel preparation");
    let result = tokio::time::timeout(DEADLINE, result_received.recv())
        .await
        .expect("worker exits promptly")
        .expect("preparation result arrives");
    assert!(matches!(result, Err(error) if error.code == crate::error::IpcErrorCode::JobCancelled));
    assert!(exited.load(std::sync::atomic::Ordering::SeqCst));
    queue.shutdown_and_drain().await.expect("drain jobs");
}

#[tokio::test]
async fn stale_manifest_enqueue_reports_stale_head_without_replacing_synced_job() {
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);
    let directory = tempfile::tempdir().expect("temporary store");
    let store = store::open_app_sql_store(&directory.path().join("app")).expect("open store");
    let mut target = target();
    store.upsert_provider_account(target.account.clone()).await.expect("account");
    store.upsert_provider_repository(target.repository.clone()).await.expect("repository");
    store.upsert_pull_request(target.pull_request.clone()).await.expect("pull request");
    let rows = store
        .list_pull_requests(target.repository.id.clone())
        .await
        .expect("pull request population");
    assert_eq!(rows.len(), 1);
    let stale_head = target.pull_request.head_oid.as_str().to_owned();
    let new_head = TARGET_TIP_OID.to_owned();
    let key = target.pull_request.id.as_str().to_owned();
    let account_id = target.account.id.as_str().to_owned();
    let digest = ReviewOrderRuleTable::default().digest();
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let wait = Arc::clone(&release);
    queue
        .with_sync_admission(async {
            target.pull_request.head_oid = CommitOid::parse(&new_head).expect("new head");
            store.upsert_pull_request(target.pull_request.clone()).await.expect("sync new head");
            queue
                .enqueue_with_progress(
                    account_id.clone(),
                    key.clone(),
                    new_head.clone(),
                    digest.clone(),
                    move |_, _| async move {
                        started.send(()).expect("new job starts");
                        wait.notified().await;
                        Ok(())
                    },
                )
                .expect("schedule new head");
        })
        .await;
    tokio::time::timeout(DEADLINE, received.recv()).await.expect("new job starts");
    let stale_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = Arc::clone(&stale_started);
    let error = queue
        .enqueue_current_with_subscription(
            &store,
            account_id,
            key.clone(),
            stale_head.clone(),
            digest.clone(),
            move |_, _| async move {
                observed.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .err()
        .expect("stale head is rejected");
    assert!(!stale_started.load(std::sync::atomic::Ordering::SeqCst));
    assert!(matches!(error, Error::ReviewAnalysisStale { .. }));
    assert!(queue.has_job(&key, &new_head, &digest).expect("new job retained"));
    assert!(!queue.has_job(&key, &stale_head, &digest).expect("old job absent"));
    release.notify_one();
    queue.shutdown_and_drain().await.expect("drain");
}

#[tokio::test]
async fn stale_manifest_digest_reports_stale_rules_without_replacing_job() {
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);
    let directory = tempfile::tempdir().expect("temporary store");
    let store = store::open_app_sql_store(&directory.path().join("app")).expect("open store");
    let target = target();
    store.upsert_provider_account(target.account.clone()).await.expect("account");
    store.upsert_provider_repository(target.repository.clone()).await.expect("repository");
    store.upsert_pull_request(target.pull_request.clone()).await.expect("pull request");
    let rows = store
        .list_pull_requests(target.repository.id.clone())
        .await
        .expect("pull request population");
    assert_eq!(rows.len(), 1);
    let head = target.pull_request.head_oid.as_str().to_owned();
    let key = target.pull_request.id.as_str().to_owned();
    let account_id = target.account.id.as_str().to_owned();
    let old_digest = ReviewOrderRuleTable::default().digest();
    let changed = settings_with_global_fanout(DEFAULT_MAX_SYMBOL_FANOUT + 1);
    let new_digest = changed.review_order.global.digest();
    assert_ne!(old_digest, new_digest);
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let wait = Arc::clone(&release);
    queue
        .with_sync_admission(async {
            store::put_app_settings(&store, &changed).expect("change order rules");
            queue
                .enqueue_with_progress(
                    account_id.clone(),
                    key.clone(),
                    head.clone(),
                    new_digest.clone(),
                    move |_, _| async move {
                        started.send(()).expect("new job starts");
                        wait.notified().await;
                        Ok(())
                    },
                )
                .expect("schedule new rules");
        })
        .await;
    tokio::time::timeout(DEADLINE, received.recv()).await.expect("new job starts");
    let stale_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = Arc::clone(&stale_started);
    let error = queue
        .enqueue_current_with_subscription(
            &store,
            account_id,
            key.clone(),
            head.clone(),
            old_digest.clone(),
            move |_, _| async move {
                observed.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .err()
        .expect("stale digest is rejected");
    assert!(!stale_started.load(std::sync::atomic::Ordering::SeqCst));
    assert!(matches!(error, Error::ReviewAnalysisStale { .. }));
    assert!(queue.has_job(&key, &head, &new_digest).expect("new job retained"));
    assert!(!queue.has_job(&key, &head, &old_digest).expect("old job absent"));
    release.notify_one();
    queue.shutdown_and_drain().await.expect("drain");
}

#[test]
fn managed_identity_normalizes_default_https_port_before_validation() {
    let target = target();
    let connection = connection(&scope());
    let identity = managed_identity(&connection, &target.account, &target.repository).unwrap();
    assert_eq!(identity.remote().url(), "https://github.com/fixture/repository.git");
    assert_eq!(identity.key().host(), "github.com");
    assert_eq!(identity.key().remote_id(), REMOTE_REPOSITORY_ID);
    assert_eq!(identity.scope(), connection.adapter.scope());
}

#[test]
fn managed_identity_rejects_foreign_account_before_preparation() {
    let mut target = target();
    target.account.remote_account_id = "foreign-account".to_owned();
    let connection = connection(&scope());
    let error = managed_identity(&connection, &target.account, &target.repository)
        .map(|_| ())
        .expect_err("foreign account must not receive a managed repository capability");
    assert!(matches!(
        error,
        Error::ReviewRepository { reason: ReviewRepositoryRejection::IdentityMismatch }
    ));
}

#[tokio::test]
async fn managed_card_diff_aborts_when_checkpoint_cancels_projection() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = fixture.analyze().await.unwrap();
    assert!(analysis.files.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let error = gitvane_core::review_analysis::get_review_file_diff_for_review(
        analysis.scope,
        analysis.files[0].id.clone(),
        fixture.directory.path().join("app"),
        &fixture.store,
        &fixture.provider,
        crate::ipc::dispatch::repository_scope_handle(),
        Arc::new(move || {
            if observed.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(())
            } else {
                Err(Error::ReviewAnalysisCancelled)
            }
        }),
    )
    .await
    .expect_err("projection must observe cancellation after its initial checkpoint");
    assert!(matches!(error, Error::ReviewAnalysisCancelled));
    assert!(calls.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn disconnected_account_card_read_is_recorded_as_failed() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = fixture.analyze().await.unwrap();
    assert!(analysis.files.len() >= MINIMUM_MANAGED_FILE_POPULATION);
    let mut scope = analysis.scope;
    scope.provider_account_id = DISCONNECTED_ACCOUNT_ID.to_owned();
    let job = JobId { query_key: "failed-card-read".to_owned(), sequence: 1 };
    let error = get_review_file_diff_impl(
        scope,
        analysis.files[0].id.clone(),
        job.clone(),
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    )
    .await
    .expect_err("disconnected account must fail the card read");
    let expected = Error::Validation {
        reason: gitvane_core::provider_service::PROVIDER_ACCOUNT_NOT_CONNECTED.to_owned(),
    };
    assert_eq!(error, IpcError::from(&expected));
    match scheduler().unwrap().poll(&job).unwrap().phase {
        shared_types::JobPhase::Failed { detail, code } => {
            assert_eq!(detail, expected.to_string());
            assert_eq!(code.as_deref(), Some(expected.code()));
        }
        phase => panic!("failed card read was recorded as {phase:?}"),
    }
}

const CARD_BUDGET: std::time::Duration = std::time::Duration::from_millis(80);
const CARD_LINE_LIMIT: usize = 400;
const TICKET_FILE_COUNT: usize = 1983;
const MINIMUM_DISTINCT_CARD_BLOBS: usize = 2000;
const CARD_FIXTURE_MODE: i32 = 0o100644;
const CARD_FIXTURE_TIMESTAMP: i64 = 1_790_000_000;
const CARD_FIXTURE_TIMEZONE: i32 = 0;
const CARD_LOAD_COUNT_FILES: usize = 2;
const LARGE_REVIEW_FILE_COUNT: usize = 3_145;
const LARGE_REVIEW_STACK_COUNT: usize = 300;

async fn publish_card_fixture(
    fixture: &ManagedCommandFixture,
    file_count: usize,
    revision: &str,
) -> ReviewAnalysis {
    publish_card_fixture_with_stacks(fixture, file_count, revision, None).await
}

async fn publish_card_fixture_with_stacks(
    fixture: &ManagedCommandFixture,
    file_count: usize,
    revision: &str,
    stack_count: Option<usize>,
) -> ReviewAnalysis {
    assert!(file_count > 0);
    let source = git2::Repository::open(&fixture.worktree).unwrap();
    let mut base_tree = source.treebuilder(None).unwrap();
    let mut head_tree = source.treebuilder(None).unwrap();
    let mut captured = capture(scope());
    let template = captured.files[0].clone();
    captured.files.clear();
    for index in 0..file_count {
        let path = format!("card-{index:04}.txt");
        let before = source.blob(format!("before {index}\n").as_bytes()).unwrap();
        let after = source.blob(format!("after {index}\n").as_bytes()).unwrap();
        base_tree.insert(&path, before, CARD_FIXTURE_MODE).unwrap();
        head_tree.insert(&path, after, CARD_FIXTURE_MODE).unwrap();
        let mut file = template.clone();
        file.collector_id = format!("{index}:{path}");
        file.file.path = path;
        captured.files.push(file);
    }
    let signature = git2::Signature::new(
        "fixture",
        "fixture@example.test",
        &git2::Time::new(CARD_FIXTURE_TIMESTAMP, CARD_FIXTURE_TIMEZONE),
    )
    .unwrap();
    let base_tree = source.find_tree(base_tree.write().unwrap()).unwrap();
    let head_tree = source.find_tree(head_tree.write().unwrap()).unwrap();
    let base = source.commit(None, &signature, &signature, "base", &base_tree, &[]).unwrap();
    let parent = source.find_commit(base).unwrap();
    let head =
        source.commit(None, &signature, &signature, revision, &head_tree, &[&parent]).unwrap();
    captured.before.head_oid = head.to_string();
    captured.after.head_oid = head.to_string();
    captured.comparison_candidate.oid = base.to_string();
    captured.inventory_provenance.expected_file_count = file_count;
    captured.inventory_provenance.observed_file_count = file_count;
    let mut target = ResolvedReviewTarget {
        account: fixture.target.account.clone(),
        repository: fixture.target.repository.clone(),
        pull_request: fixture.target.pull_request.clone(),
        repository_access: None,
    };
    target.pull_request.head_oid = CommitOid::parse(&head.to_string()).unwrap();
    target.pull_request.base_oid = Some(CommitOid::parse(&base.to_string()).unwrap());
    fixture.store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let connection = connection(&scope());
    let (capture, mut comparison) = captured_review(&target, &connection, captured, false).unwrap();
    let identity = managed_identity(&connection, &target.account, &target.repository).unwrap();
    let request = managed_request(&identity, &capture.scope, PULL_REQUEST_NUMBER as u64).unwrap();
    let access = fixture
        .service
        .prepare(request, capture.scope.clone(), Arc::new(FixtureCredentials), None)
        .await
        .unwrap();
    let reconciled = reconcile_review_capture(fixture.worktree.to_str().unwrap(), capture).unwrap();
    let (mut analysis, _) = review_analysis::analyze_pull_request_with_rules_and_phase_durations(
        fixture.worktree.to_str().unwrap(),
        &reconciled.inventory,
        &ReviewOrderRuleTable::default(),
        &shared_errors::ReviewOrderRuleSource::Global,
    )
    .unwrap();
    if let Some(stack_count) = stack_count {
        assert!(stack_count > 0);
        assert!(analysis.files.len() >= stack_count);
        analysis.relations.clear();
        analysis.stacks.clear();
        analysis.file_tree.clear();
        for stack_index in 0..stack_count {
            let start = stack_index * analysis.files.len() / stack_count;
            let end = (stack_index + 1) * analysis.files.len() / stack_count;
            let stack_id = format!("fixture-stack-{stack_index:04}");
            let mut file_ids = Vec::new();
            for (rank, file) in analysis.files[start..end].iter_mut().enumerate() {
                file.ranking = shared_types::ReviewNodeRanking::unmeasured(
                    u32::try_from(rank).unwrap(),
                    &ReviewOrderRuleTable::default(),
                );
                if let Some(tree) = &mut file.section_tree {
                    for (section_rank, section) in tree.sections.iter_mut().enumerate() {
                        section.ranking = shared_types::ReviewNodeRanking::unmeasured(
                            u32::try_from(section_rank).unwrap(),
                            &ReviewOrderRuleTable::default(),
                        );
                    }
                }
                file_ids.push(file.id.clone());
            }
            let root = file_ids.first().unwrap().clone();
            let branches = file_ids
                .iter()
                .skip(1)
                .enumerate()
                .map(|(order, child_id)| shared_types::ReviewBranch {
                    parent_id: root.clone(),
                    child_id: child_id.clone(),
                    order: u32::try_from(order).unwrap(),
                    explanation: "Related change".to_owned(),
                })
                .collect();
            analysis.stacks.push(shared_types::ReviewStack {
                id: stack_id.clone(),
                title: format!("Fixture stack {stack_index}"),
                explanation: format!("Fixture stack {stack_index}"),
                file_ids,
                cohesion: shared_types::ReviewStackCohesion::PathAffinity {
                    shared_prefix: "card".to_owned(),
                },
            });
            analysis.file_tree.push(shared_types::ReviewStackTree {
                stack_id,
                tree: shared_types::ReviewTree { branches },
            });
        }
        analysis.validated_against(&reconciled.inventory).unwrap();
    }
    comparison.reconciliation_digest = reconciled.proof.digest;
    let baseline = fixture.store.snapshot_review_publication(selector(&target)).await.unwrap();
    fixture
        .store
        .publish_review_analysis(
            baseline,
            analysis.clone(),
            reconciled.inventory,
            comparison,
            current_time().unwrap(),
        )
        .await
        .unwrap();
    assert!(access.path().is_dir());
    assert_eq!(analysis.files.len(), file_count);
    analysis
}

#[tokio::test]
async fn large_repository_review_reads_stay_within_page_and_cache_byte_budgets() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = publish_card_fixture_with_stacks(
        &fixture,
        LARGE_REVIEW_FILE_COUNT,
        "large-review",
        Some(LARGE_REVIEW_STACK_COUNT),
    )
    .await;
    assert_eq!(analysis.files.len(), LARGE_REVIEW_FILE_COUNT);
    assert_eq!(analysis.stacks.len(), LARGE_REVIEW_STACK_COUNT);
    let last_file_id = analysis.files.last().unwrap().id.clone();
    let scope = analysis.scope.clone();
    drop(analysis);
    let initial_loads = fixture.store.review_analysis_load_count();
    let manifest = get_review_analysis_manifest_with_progress(
        workspace_review(),
        &fixture.store,
        &fixture.provider,
        &fixture.service,
        &Channel::new(|_| Ok(())),
        true,
    )
    .await
    .unwrap();
    assert_eq!(manifest.file_ids.len(), LARGE_REVIEW_FILE_COUNT);
    assert_eq!(manifest.stack_ids.len(), LARGE_REVIEW_STACK_COUNT);
    assert!(!manifest.generation.is_empty());
    assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
    let mut page_files = 0usize;
    let mut largest_page_bytes = 0usize;
    let mut page_file_ids = Vec::with_capacity(LARGE_REVIEW_STACK_COUNT);
    for ordinal in 0..manifest.stack_ids.len() {
        let page = get_review_analysis_page_impl(
            workspace_review(),
            u32::try_from(ordinal).unwrap(),
            &fixture.store,
            &fixture.provider,
            &fixture.service,
            &Channel::new(|_| Ok(())),
        )
        .await
        .unwrap();
        assert_eq!(page.generation, manifest.generation);
        assert_eq!(page.stack.id, manifest.stack_ids[ordinal]);
        let page_bytes = serde_json::to_vec(&page).unwrap().len();
        largest_page_bytes = largest_page_bytes.max(page_bytes);
        assert!(page_bytes <= MAX_REVIEW_ANALYSIS_CHUNK_BYTES);
        page_files += page.files.len();
        page_file_ids.push(page.files.first().unwrap().id.clone());
    }
    assert!(largest_page_bytes > 0);
    assert_eq!(page_files, manifest.file_ids.len());
    assert_eq!(page_file_ids.len(), LARGE_REVIEW_STACK_COUNT);
    assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
    let initial_decodes = fixture.store.review_analysis_page_decode_count().unwrap();
    let cache_budget = fixture.store.review_analysis_page_cache_budget_bytes();
    let mut peak_cached_bytes = 0usize;
    for file_id in page_file_ids {
        assert!(
            fixture.store.get_review_analysis_file(scope.clone(), file_id).await.unwrap().is_some()
        );
        let cached_bytes = fixture.store.review_analysis_page_cache_bytes().unwrap();
        peak_cached_bytes = peak_cached_bytes.max(cached_bytes);
        assert!(cached_bytes <= cache_budget);
    }
    assert!(peak_cached_bytes > 0);
    assert_eq!(
        fixture.store.review_analysis_page_decode_count().unwrap() - initial_decodes,
        LARGE_REVIEW_STACK_COUNT
    );
    assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
    let diff = get_review_file_diff_impl(
        scope,
        last_file_id,
        JobId { query_key: "large-review-file-page".to_owned(), sequence: 1 },
        &fixture.store,
        &fixture.provider,
        &fixture.service,
    )
    .await
    .unwrap();
    assert!(diff.is_some());
    assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
    assert!(fixture.store.review_analysis_page_cache_bytes().unwrap() <= cache_budget);
}

#[tokio::test]
async fn card_reads_do_not_load_full_analysis_across_heads() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let first = publish_card_fixture(&fixture, CARD_LOAD_COUNT_FILES, "first").await;
    let initial_loads = fixture.store.review_analysis_load_count();
    for (index, file) in first.files.iter().enumerate() {
        assert!(
            get_review_file_diff_impl(
                first.scope.clone(),
                file.id.clone(),
                JobId {
                    query_key: "card-analysis-load-count".to_owned(),
                    sequence: index as u32 + 1
                },
                &fixture.store,
                &fixture.provider,
                &fixture.service,
            )
            .await
            .unwrap()
            .is_some()
        );
    }
    assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
    let second = publish_card_fixture(&fixture, CARD_LOAD_COUNT_FILES, "second").await;
    assert_ne!(first.scope.head_oid, second.scope.head_oid);
    assert!(
        get_review_file_diff_impl(
            second.scope.clone(),
            second.files[0].id.clone(),
            JobId { query_key: "card-analysis-load-count".to_owned(), sequence: 3 },
            &fixture.store,
            &fixture.provider,
            &fixture.service,
        )
        .await
        .unwrap()
        .is_some()
    );
    assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
}

#[tokio::test]
async fn ipc_card_reads_only_file_pages_with_ticket_sized_analysis() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = publish_card_fixture(&fixture, TICKET_FILE_COUNT, "large-review").await;
    let source = git2::Repository::open(&fixture.worktree).unwrap();
    let base = source
        .find_commit(git2::Oid::from_str(&analysis.scope.base_oid).unwrap())
        .unwrap()
        .tree()
        .unwrap();
    let head = source
        .find_commit(git2::Oid::from_str(&analysis.scope.head_oid).unwrap())
        .unwrap()
        .tree()
        .unwrap();
    let blobs: BTreeSet<_> = base.iter().chain(head.iter()).map(|entry| entry.id()).collect();
    assert!(blobs.len() >= MINIMUM_DISTINCT_CARD_BLOBS);
    assert_eq!(blobs.len(), base.len() + head.len());
    let managed_path = fixture.directory.path().join("app").join(MANAGED_FIXTURE_PATH);
    let verification_count =
        git_engine::managed_review::managed_review_repository_verification_count(&managed_path)
            .unwrap();
    assert!(verification_count > 0);
    let initial_loads = fixture.store.review_analysis_load_count();
    for (sequence, index) in [(1, 0), (2, 0), (3, TICKET_FILE_COUNT - 1)] {
        let diff = get_review_file_diff_impl(
            analysis.scope.clone(),
            analysis.files[index].id.clone(),
            JobId { query_key: "ipc-card-budget".to_owned(), sequence },
            &fixture.store,
            &fixture.provider,
            &fixture.service,
        )
        .await
        .unwrap()
        .unwrap();
        let lines: usize = diff.hunks.iter().map(|hunk| hunk.lines.len()).sum();
        assert!(lines > 0 && lines < CARD_LINE_LIMIT);
        assert_eq!(
            git_engine::managed_review::managed_review_repository_verification_count(&managed_path)
                .unwrap(),
            verification_count,
            "card reads must never verify the commit pair"
        );
    }
    assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
}

#[tokio::test]
#[ignore = "NGG-939: opt-in card-read timing measurement"]
async fn measures_ipc_card_read_budget_with_ticket_sized_analysis() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let analysis = publish_card_fixture(&fixture, TICKET_FILE_COUNT, "large-review").await;
    let source = git2::Repository::open(&fixture.worktree).unwrap();
    let base = source
        .find_commit(git2::Oid::from_str(&analysis.scope.base_oid).unwrap())
        .unwrap()
        .tree()
        .unwrap();
    let head = source
        .find_commit(git2::Oid::from_str(&analysis.scope.head_oid).unwrap())
        .unwrap()
        .tree()
        .unwrap();
    let blobs: BTreeSet<_> = base.iter().chain(head.iter()).map(|entry| entry.id()).collect();
    assert!(blobs.len() >= MINIMUM_DISTINCT_CARD_BLOBS);
    assert_eq!(blobs.len(), base.len() + head.len());
    let managed_path = fixture.directory.path().join("app").join(MANAGED_FIXTURE_PATH);
    let verification_count =
        git_engine::managed_review::managed_review_repository_verification_count(&managed_path)
            .unwrap();
    assert!(verification_count > 0);
    let initial_loads = fixture.store.review_analysis_load_count();
    for (sequence, index) in [(1, 0), (2, 0), (3, TICKET_FILE_COUNT - 1)] {
        let started = std::time::Instant::now();
        let diff = get_review_file_diff_impl(
            analysis.scope.clone(),
            analysis.files[index].id.clone(),
            JobId { query_key: "ipc-card-budget".to_owned(), sequence },
            &fixture.store,
            &fixture.provider,
            &fixture.service,
        )
        .await
        .unwrap()
        .unwrap();
        let elapsed = started.elapsed();
        let lines: usize = diff.hunks.iter().map(|hunk| hunk.lines.len()).sum();
        assert!(lines > 0 && lines < CARD_LINE_LIMIT);
        assert!(elapsed <= CARD_BUDGET, "IPC card read {sequence}: {elapsed:?}");
        assert_eq!(
            git_engine::managed_review::managed_review_repository_verification_count(&managed_path)
                .unwrap(),
            verification_count,
            "card reads must never verify the commit pair"
        );
    }
    assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
}

#[tokio::test]
async fn republished_same_head_keeps_file_reads_current() {
    let fixture = ManagedCommandFixture::new(false, false).await;
    let first = publish_card_fixture(&fixture, CARD_LOAD_COUNT_FILES, "republish").await;
    let initial_loads = fixture.store.review_analysis_load_count();
    for sequence in 1..=2 {
        if sequence == 2 {
            let replacement =
                publish_card_fixture(&fixture, CARD_LOAD_COUNT_FILES, "republish").await;
            assert_eq!(replacement.scope, first.scope);
        }
        assert!(
            get_review_file_diff_impl(
                first.scope.clone(),
                first.files[0].id.clone(),
                JobId { query_key: "republished-card-analysis".to_owned(), sequence },
                &fixture.store,
                &fixture.provider,
                &fixture.service,
            )
            .await
            .unwrap()
            .is_some()
        );
        assert_eq!(fixture.store.review_analysis_load_count(), initial_loads);
    }
}

#[path = "review_card_pages.rs"]
mod review_card_pages;

#[test]
fn review_repository_analysis_uses_background_lane() {
    assert_eq!(
        crate::review_repository::REVIEW_REPOSITORY_JOB_KIND.lane(),
        workspace_runtime::jobs::JobLane::Background,
    );
}
