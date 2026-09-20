use std::collections::{BTreeMap, VecDeque};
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
    ReviewComparisonCandidate, ReviewInventoryCompleteness, ReviewInventoryCountProvenance,
    ReviewInventoryProvenance, ReviewPatchCoverage, ReviewPatchProvenance,
};
use providers::transport::{
    origin::InstanceOrigin, ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult,
};
use reqwest::{header::HeaderMap, Request, StatusCode};
use serde_json::{json, Value};
use shared_errors::Error;
use shared_types::{
    provider::{ProviderAccount, ProviderDeployment, ProviderKind as DtoProviderKind},
    InboxSignalValue, ReviewAnalysisScope, ReviewDensity, ReviewNodeId, SetReviewDensityRequest,
    SetReviewNodeExpandedRequest,
};
use store::{
    CommitOid, CredentialReference, LocalDirectoryPath, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, PullRequestInboxBucket, PullRequestInboxListing, PullRequestInboxRow,
    PullRequestRecord, PullRequestState, RecordId, RepositoryRecord, StoredDeployment,
    StoredProviderKind,
};

use crate::ipc::dispatch::{
    grant_repository_identity, remove_repository_grant, repository_identity_from_directory,
    GrantSource,
};

use crate::provider_commands::{Adapter, Connection};

const ACCOUNT_ID: &str = "fixture-account";
const REMOTE_REPOSITORY_ID: &str = "42";
const REMOTE_PULL_REQUEST_ID: &str = "900";
const REMOTE_PULL_REQUEST_NUMERIC_ID: u64 = 900;
const PULL_REQUEST_NUMBER: i32 = 7;
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TARGET_TIP_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";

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

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<String>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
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
        },
        local_repo_path: "/fixture/repository".to_owned(),
    }
}

fn target_with_head(head_oid: String) -> ResolvedReviewTarget {
    let mut target = target();
    target.pull_request.head_oid = CommitOid::parse(&head_oid).unwrap();
    target
}

fn committed_repository(directory: &Path) -> String {
    let repository = git2::Repository::init(directory).unwrap();
    std::fs::write(directory.join("src.rs"), "before\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("src.rs")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .unwrap()
        .to_string()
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

async fn link_admitted_repository(
    store: &store::SqlStore,
    repository: ProviderRepositoryRecord,
    directory: &Path,
) -> FixtureRepositoryGrant {
    let canonical = directory.canonicalize().unwrap();
    let identity = repository_identity_from_directory(&canonical).unwrap();
    grant_repository_identity(identity.clone(), &canonical, GrantSource::UserDialog).unwrap();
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

fn capture(scope: AccountScope) -> CapturedReview {
    let repository_id = RemoteRepositoryId::new(REMOTE_REPOSITORY_ID).unwrap();
    let tuple = ReviewCaptureTuple {
        target_repository_id: repository_id.clone(),
        target_ref: "main".to_owned(),
        target_tip: TARGET_TIP_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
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
        inventory_completeness: ReviewInventoryCompleteness::Complete,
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

#[test]
fn refusal_is_rejected_before_capture_can_reach_local_reconciliation() {
    let result = accepted_capture(ReviewCaptureOutcome::Refused(
        ReviewCaptureRefusal::CandidateBaseUnavailable,
    ));
    match result {
        Err(Error::Validation { reason }) => assert!(reason.contains(REVIEW_CAPTURE_REFUSED)),
        Err(other) => panic!("expected capture refusal validation error, got {other:?}"),
        Ok(_) => panic!("refused provider capture must not enter reconciliation"),
    }
}

#[tokio::test]
async fn provider_refusal_creates_no_comparison_or_analysis_rows() {
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(&directory.path().join("app")).unwrap();
    let target = target();
    let selector = selector(&target);
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let baseline = store.snapshot_review_publication(selector.clone()).await.unwrap();
    let result = publish_captured_review(
        target,
        baseline,
        connection(&scope()),
        ReviewCaptureOutcome::Refused(ReviewCaptureRefusal::CandidateBaseUnavailable),
        &store,
    )
    .await;
    match result {
        Err(error) => assert!(error.message.contains(REVIEW_CAPTURE_REFUSED)),
        Ok(_) => panic!("refused provider capture must not publish an analysis"),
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
    let result = get_review_analysis_impl(workspace_review(), &store, &provider).await;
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
    let result = get_review_analysis_impl(workspace_review(), &store, &provider).await;
    match result {
        Err(error) => assert!(error.message.contains("not connected")),
        Ok(_) => panic!("mismapped connection must not read the review cache"),
    }
}

#[tokio::test]
async fn analyze_command_refusal_uses_the_registered_adapter_and_writes_no_analysis() {
    let directory = tempfile::tempdir().unwrap();
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let head = committed_repository(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target_with_head(head.clone());
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;

    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, 2_001)),
        response(json!({"merge_base_commit":{"sha":head}})),
    ]);
    let account_scope = scope();
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&account_scope, Arc::clone(&transport)),
    )
    .await;
    let result = analyze_pull_request_impl(
        WorkspaceReview {
            connection_id: "fixture-connection".to_owned(),
            remote_id: REMOTE_REPOSITORY_ID.to_owned(),
            full_path: "fixture/repository".to_owned(),
            number: PULL_REQUEST_NUMBER as u64,
        },
        &store,
        &provider,
    )
    .await;
    match result {
        Err(error) => assert!(error.message.contains(REVIEW_CAPTURE_REFUSED)),
        Ok(_) => panic!("provider inventory refusal must not publish an analysis"),
    }
    assert_eq!(store.current_review_analysis_scope(selector(&target)).await.unwrap(), None);
    transport.assert_paths(&vec![
        "/repos/fixture/repository".into(),
        "/repositories/42/pulls/7".into(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, head),
    ]);
}

#[tokio::test]
async fn analyze_command_capture_head_mismatch_writes_no_analysis() {
    let directory = tempfile::tempdir().unwrap();
    let worktree = directory.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let head = committed_repository(&worktree);
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let target = target_with_head(head.clone());
    store.upsert_provider_account(target.account.clone()).await.unwrap();
    store.upsert_provider_repository(target.repository.clone()).await.unwrap();
    store.upsert_pull_request(target.pull_request.clone()).await.unwrap();
    let _grant = link_admitted_repository(&store, target.repository.clone(), &worktree).await;

    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(TARGET_TIP_OID, 1)),
        response(json!({"merge_base_commit":{"sha":head}})),
        response(github_repository_for_capture()),
        response(json!([github_changed_file()])),
        response(github_repository_for_capture()),
        response(github_pull_for_capture(TARGET_TIP_OID, 1)),
    ]);
    let account_scope = scope();
    let provider = connected_service(
        Arc::clone(&store),
        &target.account,
        connection_with_transport(&account_scope, Arc::clone(&transport)),
    )
    .await;
    let result = analyze_pull_request_impl(
        WorkspaceReview {
            connection_id: "fixture-connection".to_owned(),
            remote_id: REMOTE_REPOSITORY_ID.to_owned(),
            full_path: "fixture/repository".to_owned(),
            number: PULL_REQUEST_NUMBER as u64,
        },
        &store,
        &provider,
    )
    .await;
    match result {
        Err(error) => assert!(error.message.contains(REVIEW_CAPTURE_MISMATCH)),
        Ok(_) => panic!("capture head mismatch must not publish an analysis"),
    }
    assert_eq!(store.current_review_analysis_scope(selector(&target)).await.unwrap(), None);
    transport.assert_paths(&vec![
        "/repos/fixture/repository".into(),
        "/repositories/42/pulls/7".into(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, TARGET_TIP_OID),
        "/repos/fixture/repository".into(),
        "/repositories/42/pulls/7/files".into(),
        "/repos/fixture/repository".into(),
        "/repositories/42/pulls/7".into(),
    ]);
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

    let transport = ScriptedTransport::new(vec![
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, 1)),
        response(json!({"merge_base_commit":{"sha":base}})),
        response(github_repository_for_capture()),
        response(json!([github_changed_file()])),
        response(github_repository_for_capture()),
        response(github_pull_for_capture(&head, 1)),
    ]);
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
    let analysis = analyze_pull_request_impl(review.clone(), &store, &provider).await.unwrap();
    assert_eq!(analysis.scope.base_oid, base);
    assert_eq!(analysis.scope.head_oid, head);
    assert_ne!(analysis.scope.base_oid, TARGET_TIP_OID);
    transport.assert_paths(&vec![
        "/repos/fixture/repository".into(),
        "/repositories/42/pulls/7".into(),
        format!("/repos/fixture/repository/compare/{}...{}", TARGET_TIP_OID, head),
        "/repos/fixture/repository".into(),
        "/repositories/42/pulls/7/files".into(),
        "/repos/fixture/repository".into(),
        "/repositories/42/pulls/7".into(),
    ]);
    assert_eq!(
        get_review_analysis_impl(review, &store, &provider).await.unwrap(),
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
        vec![node.clone()]
    );
    assert_eq!(
        get_review_node_expansions_impl(analysis.scope.clone(), &store, &provider).await.unwrap(),
        Some(vec![node.clone()])
    );
    assert_eq!(
        set_review_node_expanded_impl(
            SetReviewNodeExpandedRequest {
                scope: analysis.scope.clone(),
                node_id: node,
                expanded: false
            },
            &store,
            &provider,
        )
        .await
        .unwrap(),
        Vec::<ReviewNodeId>::new()
    );
    assert!(get_review_file_diff_impl(
        analysis.scope.clone(),
        "missing-file".to_owned(),
        &store,
        &provider,
    )
    .await
    .unwrap()
    .is_none());
    let projected = get_review_file_diff_impl(
        analysis.scope.clone(),
        analysis.files[0].id.clone(),
        &store,
        &provider,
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
        captured_review(&target, &connection(&scope), capture(scope)).unwrap();
    assert_ne!(TARGET_TIP_OID, BASE_OID);
    assert_eq!(review_capture.scope.base_oid, BASE_OID);
    assert_eq!(comparison.effective_base_oid, BASE_OID);
    assert_eq!(comparison.target_tip_oid, TARGET_TIP_OID);
}

#[test]
fn remote_pr_and_head_mismatches_are_rejected_before_scheduler_or_publication() {
    let scope = scope();
    let target = target();
    let connection = connection(&scope);
    let mut wrong_remote_pr = capture(scope.clone());
    wrong_remote_pr.identity.change_request_id = "wrong-pr".to_owned();
    let mut wrong_head = capture(scope);
    wrong_head.before.head_oid = BASE_OID.to_owned();
    wrong_head.after.head_oid = BASE_OID.to_owned();
    for invalid_capture in [wrong_remote_pr, wrong_head] {
        let result = captured_review(&target, &connection, invalid_capture);
        match result {
            Err(Error::Validation { reason }) => assert_eq!(reason, REVIEW_CAPTURE_MISMATCH),
            Err(other) => panic!("expected capture mismatch validation error, got {other:?}"),
            Ok(_) => panic!("mismatched provider capture must not enter reconciliation"),
        }
    }
}

#[test]
fn cached_inbox_rows_leave_unavailable_provider_signals_unset() {
    let target = target();
    let account_id = target.account.id.clone();
    let mut connections = BTreeMap::new();
    connections.insert(account_id.clone(), "reconnected-account".to_owned());
    let listing = PullRequestInboxListing {
        rows: vec![PullRequestInboxRow {
            provider_account_id: account_id,
            bucket: PullRequestInboxBucket::Authored,
            is_draft: false,
            repository_remote_id: REMOTE_REPOSITORY_ID.to_owned(),
            repository_full_path: target.repository.full_path.clone(),
            pull_request: target.pull_request,
        }],
        authored_count: 1,
        review_requested_count: 0,
        truncated: false,
        states: Vec::new(),
    };
    let mut inputs = BTreeMap::new();
    inbox_rows(listing, &connections, None, &mut inputs).unwrap();
    assert_eq!(inputs.len(), 1, "one cached inbox row must become one ranking input");
    let ranking = rank_cached_pull_request_inbox(
        &inputs.into_values().collect::<Vec<_>>(),
        &InboxRankingContext {
            evaluated_at: 1,
            weights: InboxRankingWeights::default(),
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
            provider_account_id: "00000000000000000000000000".to_owned(),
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
        provider_account_id: "00000000000000000000000000".to_owned(),
        provider_repository_id: "00000000000000000000000000".to_owned(),
        pull_request_id: "00000000000000000000000000".to_owned(),
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    let expansions = get_review_node_expansions_impl(scope, &store, &provider).await;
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
