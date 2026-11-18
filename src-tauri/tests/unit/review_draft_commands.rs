use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::auth::ApiToken;
use providers::contract::time::Clock;
use providers::contract::{
    auth::{AuthScheme, BoundCredential},
    identity,
};
use reqwest::header::{DATE, HeaderMap, HeaderValue};
use reqwest::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tauri::Manager;
use tokio::sync::watch;

use super::*;

use crate::error::IpcErrorCode;
use gitvane_core::provider_adapter::Adapter;
use gitvane_core::review_drafts::{
    AnchorReconciliationPlan, apply_review_draft_anchors, confirm_review_draft_submission_impl,
    delete_draft_comment_impl, discard_review_draft_impl, plan_review_draft_anchors,
    reconcile_review_draft_submission_impl, reopen_unconfirmed_review_draft_impl,
    save_review_draft_impl, submit_review_draft_impl, submit_review_draft_within,
    validate_review_draft_anchor_resolutions,
};
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::{ApiClient, origin::InstanceOrigin};
use providers::transport::{HttpResponse, ResponseFuture, TransportFault, TransportResult};
use shared_types::review_draft_ipc::{
    AnchorStateDto, DraftCommentAnchorOutcome, DraftCommentDto,
    ReconcileReviewDraftSubmissionOutcome, ReviewDraftReconciliationStatus, ReviewDraftVerdictDto,
    SaveReviewDraftRequest, SubmitReviewDraftRequest,
};
use store::{RecordId, SqlStore};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SEEDED_COMMON: &str = "/workspace/ngg/.git";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const BASE_TIMESTAMP: i64 = 1_700_000_000;
const CREATED: &str = "2026-09-06T12:00:00Z";
const TWO_COMMENTS: usize = 2;
const PARTIAL_SUBMIT_REQUESTS: usize = 10;
const SUBMIT_SERVER_DATE: &str = "Sun, 06 Sep 2026 11:59:30 GMT";
const SUBMIT_SERVER_TIMESTAMP: i64 = 1_788_695_970;
const RECONCILING_USERNAME: &str = "reviewer";
const THREE_COMMENTS: usize = 3;
const EXPECTED_FIRST_SUBMIT_PROVIDER_CALLS: usize = 4;
const MISMATCHED_PULL_REQUEST_NUMBER: u64 = 999;
const MISMATCHED_REMOTE_REPOSITORY_ID: &str = "other-repository";
const SEEDED_PROVIDER_ACCOUNT_ID: &str = "12345";
const ACCOUNT_LOGIN: &str = "octocat";
const SEEDED_PROVIDER_ACCOUNT_HOST: &str = "github.com";
const GITLAB_PROVIDER_ACCOUNT_HOST: &str = "gitlab.com";
const MISMATCHED_CONNECTION_ACCOUNT_ID: &str = "67890";
const MISMATCHED_ACCOUNT_ORIGINS: [&str; 2] =
    ["https://github.com:8443", "https://github.com/enterprise"];
const EXPECTED_REFUSED_ORIGINS: usize = 2;
const MOVED_LINE_COUNT: i32 = 6;
const MOVED_LINE_SHIFT: i64 = 2;
const TARGET_LINE: &str = "    let three = 3;";
const UNCHANGED_PATH: &str = "unchanged.txt";
const MOVED_PATH: &str = "moved.txt";
const DELETED_PATH: &str = "deleted.txt";
const HUNG_SUBMIT_TIMEOUT: Duration = Duration::from_millis(50);
const HUNG_SUBMIT_TEST_CEILING: Duration = Duration::from_secs(10);
const GENEROUS_SUBMIT_TIMEOUT: Duration = Duration::from_secs(30);
const GUI_COMMAND_TEST_ENV: &str = "NGG_1643_GUI_COMMAND_TEST";
const GUI_RECOVERY_TEST: &str = "provider_commands::review_draft_command_tests::gui_command_recovers_an_interrupted_cli_draft_before_discarding";
const GUI_OVERLAP_TEST: &str = "provider_commands::review_draft_command_tests::gui_recovery_waits_for_provider_submission_receipt";
const GUI_RECOVERY_WAIT: Duration = Duration::from_millis(100);
const GUI_SINGLE_TEST_POPULATION: &str = "running 1 test";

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

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

struct PausedReviewTransport {
    scripted: Arc<ScriptedTransport>,
    started: watch::Sender<bool>,
    release: watch::Receiver<bool>,
}

impl HttpTransport for PausedReviewTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            if request.method() == Method::POST {
                self.started.send_replace(true);
                let mut release = self.release.clone();
                loop {
                    if *release.borrow_and_update() {
                        break;
                    }
                    release.changed().await.expect("provider write released");
                }
            }
            self.scripted.send(request).await
        })
    }
}

fn isolated_gui_command_test(name: &str) -> bool {
    if std::env::var(GUI_COMMAND_TEST_ENV).is_ok_and(|selected| selected == name) {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(GUI_COMMAND_TEST_ENV, name)
        .output()
        .expect("isolated GUI command test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name} failed: {stdout}\n{stderr}");
    assert!(stdout.contains(GUI_SINGLE_TEST_POPULATION), "{name} did not run: {stdout}");
    true
}

struct HangingTransport {
    replies: Mutex<VecDeque<Option<TransportResult>>>,
    requests: Mutex<Vec<Request>>,
}

impl HangingTransport {
    fn new(replies: Vec<Option<TransportResult>>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }
}

impl HttpTransport for HangingTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            let reply =
                self.replies.lock().unwrap().pop_front().expect("unexpected provider request");
            match reply {
                Some(result) => result,
                None => std::future::pending::<TransportResult>().await,
            }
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

fn response_dated(value: Value, date: &'static str) -> TransportResult {
    let mut headers = HeaderMap::new();
    headers.insert(DATE, HeaderValue::from_static(date));
    Ok(HttpResponse { status: StatusCode::OK, headers, body: serde_json::to_vec(&value).unwrap() })
}

fn github_repository() -> Value {
    json!({"id":42,"full_name":"group/project","fork":false,"default_branch":"main",
        "permissions":{"pull":true,"push":false,"admin":false},
        "html_url":"https://github.com/group/project"})
}

fn github_pull() -> Value {
    json!({"id":900,"number":7,"title":"Review","body":"body","state":"open","draft":false,
        "user":{"login":"author"},"head":{"repo":{"id":99,"full_name":"fork/project"},"ref":"topic","sha":HEAD},
        "base":{"repo":{"id":42,"full_name":"group/project"},"ref":"main","sha":BASE},
        "html_url":"https://github.com/group/project/pull/7","created_at":CREATED,"updated_at":CREATED})
}

fn github_review() -> Value {
    json!({"id":25,"user":{"login":"reviewer"},"state":"APPROVED","body":"looks good","commit_id":HEAD,"submitted_at":CREATED})
}

fn github_scope() -> identity::AccountScope {
    let api = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web = InstanceOrigin::parse("https://github.com").unwrap();
    let instance = identity::ProviderInstance::new(
        identity::ProviderKind::GitHub,
        identity::Deployment::Cloud,
        api,
        web,
    );
    identity::AccountScope::new(
        instance,
        identity::AccountId::new(SEEDED_PROVIDER_ACCOUNT_ID).unwrap(),
    )
}

fn gitlab_scope() -> identity::AccountScope {
    let api = InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap();
    let web = InstanceOrigin::parse("https://gitlab.com").unwrap();
    let instance = identity::ProviderInstance::new(
        identity::ProviderKind::GitLab,
        identity::Deployment::Cloud,
        api,
        web,
    );
    identity::AccountScope::new(instance, identity::AccountId::new("12345").unwrap())
}

fn fixture_client<T: HttpTransport + 'static>(
    scope: &identity::AccountScope,
    transport: Arc<T>,
) -> ApiClient {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(scope.instance().kind()),
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport).unwrap()
}

async fn service_with_connection(
    scope: &identity::AccountScope,
    adapter: Adapter,
    kind: ProviderKind,
    deployment: ProviderDeployment,
) -> (tempfile::TempDir, ProviderService) {
    let directory = tempfile::tempdir().unwrap();
    let sql = Arc::new(store::open_app_sql_store(&directory.path().join("provider-app")).unwrap());
    let service = ProviderService::new(Arc::clone(&sql), sql).unwrap();
    let account = ProviderAccount {
        connection_id: scope.id(),
        kind,
        deployment,
        account_id: scope.account().as_str().to_string(),
        login: "fixture".to_string(),
        api_origin: scope.instance().origin().canonical(),
        web_origin: scope.instance().web_origin().canonical(),
        server_version: None,
    };
    let connection = Arc::new(Connection::new(account, adapter, true));
    service.state.lock().await.connections.insert(scope.id(), connection);
    (directory, service)
}

struct SeedIds {
    repository: RecordId,
    pull_request: RecordId,
}

async fn seeded_store() -> (tempfile::TempDir, Arc<SqlStore>, SeedIds) {
    seeded_store_for_provider(
        store::StoredProviderKind::GitHub,
        SEEDED_PROVIDER_ACCOUNT_HOST,
        "keychain:github.com/ngg",
    )
    .await
}

async fn attach_real_repository(
    directory: &tempfile::TempDir,
    sql: &SqlStore,
    ids: &SeedIds,
) -> PathBuf {
    let path = directory.path().join("repository");
    let repository = git2::Repository::init(&path).expect("Git repository");
    let canonical = path.canonicalize().expect("canonical worktree");
    let common = repository.path().canonicalize().expect("canonical Git directory");
    let mut record = sql
        .find_repository(ids.repository.clone())
        .await
        .expect("repository lookup")
        .expect("repository present");
    record.canonical_git_dir =
        store::LocalDirectoryPath::parse(common.to_str().expect("UTF-8 Git directory"))
            .expect("stored Git directory");
    sql.upsert_repository(record).await.expect("repository updated");
    canonical
}

fn grant_real_repository(path: &Path) {
    if crate::desktop_workers::current().is_err() {
        crate::desktop_workers::initialize().expect("desktop worker authority");
    }
    let identity = crate::ipc::dispatch::repository_identity_from_directory(path)
        .expect("repository identity");
    crate::ipc::dispatch::grant_repository_to_scope(
        identity,
        path,
        crate::ipc::dispatch::GrantSource::UserDialog,
    )
    .expect("repository grant");
}

// NGG-343, NGG-345: GitLab draft submission uses the stored provider identity.
async fn seeded_gitlab_store() -> (tempfile::TempDir, Arc<SqlStore>, SeedIds) {
    seeded_store_for_provider(
        store::StoredProviderKind::GitLab,
        GITLAB_PROVIDER_ACCOUNT_HOST,
        "keychain:gitlab.com/ngg",
    )
    .await
}

async fn seeded_store_for_provider(
    provider_kind: store::StoredProviderKind,
    host: &str,
    credential_reference: &str,
) -> (tempfile::TempDir, Arc<SqlStore>, SeedIds) {
    let directory = tempfile::tempdir().unwrap();
    let sql = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    let repository_id = RecordId::generate().unwrap();
    let worktree_id = RecordId::generate().unwrap();
    let account_id = RecordId::generate().unwrap();
    let provider_repository_id = RecordId::generate().unwrap();
    let pull_request_id = RecordId::generate().unwrap();

    sql.upsert_repository(store::RepositoryRecord {
        id: repository_id.clone(),
        canonical_git_dir: store::LocalDirectoryPath::parse(SEEDED_COMMON).unwrap(),
        display_name: "ngg".to_string(),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: None,
    })
    .await
    .unwrap();
    sql.upsert_worktree(store::WorktreeRecord {
        id: worktree_id,
        repository_id: repository_id.clone(),
        last_known_path: store::LocalDirectoryPath::parse("/workspace/ngg").unwrap(),
        last_seen_at: BASE_TIMESTAMP,
        presence: store::WorktreePresence::Present,
    })
    .await
    .unwrap();
    sql.upsert_provider_account(store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(host).expect("fixture provider host"),
        origin: format!("https://{}:443", host),
        remote_account_id: SEEDED_PROVIDER_ACCOUNT_ID.to_string(),
        credential_reference: store::CredentialReference::parse(credential_reference).unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
    })
    .await
    .unwrap();
    sql.upsert_provider_repository(store::ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: "42".to_string(),
        display_name: "group/project".to_string(),
        full_path: "group/project".to_string(),
    })
    .await
    .unwrap();
    let _ = sql
        .upsert_pull_request(store::PullRequestRecord {
            id: pull_request_id.clone(),
            provider_repository_id,
            remote_pull_request_id: "pr-7".to_string(),
            number: 7,
            title: "Review".to_string(),
            state: store::PullRequestState::Open,
            head_oid: store::CommitOid::parse(HEAD).unwrap(),
            fetched_at: BASE_TIMESTAMP,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),
            display: Default::default(),
        })
        .await
        .unwrap();
    (directory, sql, SeedIds { repository: repository_id, pull_request: pull_request_id })
}

fn fresh_id() -> String {
    RecordId::generate().unwrap().as_str().to_string()
}

fn comment_dto(
    draft_id: &str,
    path: &str,
    side: shared_types::DiffSide,
    line: i32,
    anchor_head: &str,
) -> DraftCommentDto {
    DraftCommentDto {
        id: fresh_id(),
        review_draft_id: draft_id.to_string(),
        path: path.to_string(),
        side,
        line_start: line,
        line_end: line,
        context_hash: "a".repeat(64),
        body: "note".to_string(),
        anchor_head_oid: anchor_head.to_string(),
        anchor_state: AnchorStateDto::Fresh,
        updated_at: BASE_TIMESTAMP,
    }
}

fn draft_dto(
    id: &str,
    ids: &SeedIds,
    head: &str,
    verdict: ReviewDraftVerdictDto,
    comments: Vec<DraftCommentDto>,
) -> SaveReviewDraftRequest {
    SaveReviewDraftRequest {
        id: id.to_string(),
        pull_request_id: ids.pull_request.as_str().to_string(),
        local_repository_id: ids.repository.as_str().to_string(),
        worktree_id: None,
        base_oid: BASE.to_string(),
        head_oid: head.to_string(),
        verdict,
        body: "review body".to_string(),
        updated_at: BASE_TIMESTAMP,
        comments,
    }
}

fn provider_repository(connection_id: String) -> ProviderRepository {
    ProviderRepository {
        connection_id,
        remote_id: "42".to_string(),
        full_path: "group/project".to_string(),
        web_url: "https://github.com/group/project".to_string(),
        can_write: true,
    }
}

fn stage_all(repo: &git2::Repository) {
    let mut index = repo.index().unwrap();
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
}

fn commit(repo: &git2::Repository, message: &str, parent: Option<git2::Oid>) -> git2::Oid {
    let mut index = repo.index().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let parent_commit = parent.map(|oid| repo.find_commit(oid).unwrap());
    let parents: Vec<&git2::Commit<'_>> = parent_commit.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parents).unwrap()
}

fn base_lines() -> Vec<&'static str> {
    vec![
        "fn alpha() {",
        "    let one = 1;",
        "    let two = 2;",
        TARGET_LINE,
        "    let four = 4;",
        "    let five = 5;",
        "    let six = 6;",
        "}",
    ]
}

fn write_lines(directory: &Path, name: &str, lines: &[&str]) {
    std::fs::write(directory.join(name), format!("{}\n", lines.join("\n"))).unwrap();
}

fn resolve_anchor_plan(
    repo_path: &str,
    plan: &AnchorReconciliationPlan,
) -> Vec<shared_types::AnchorResolution> {
    let blobs = git_engine::RevisionBlobSource::open(repo_path).unwrap();
    let head_revision = blobs.revision(plan.head_oid()).unwrap();
    plan.stale_requests()
        .iter()
        .map(|request| {
            let previous_source = blobs
                .revision(&request.anchor_head_oid)
                .unwrap()
                .read_blob_text(&request.path)
                .unwrap()
                .unwrap();
            let previous_text = git_engine::RevisionText::from_text(&previous_source).unwrap();
            let next_text = head_revision
                .read_blob_text(&request.path)
                .unwrap()
                .map(|text| git_engine::RevisionText::from_text(&text).unwrap());
            let anchor = git_engine::build_anchor(
                &git_engine::AnchorRequest {
                    file_path: &request.path,
                    side: request.side,
                    line_start: request.line_start,
                    line_end: request.line_end,
                    base_oid: plan.base_oid(),
                    head_oid: &request.anchor_head_oid,
                },
                &previous_text,
            )
            .unwrap();
            let transition = shared_types::HeadTransition {
                previous_base_oid: plan.base_oid().to_string(),
                previous_head_oid: request.anchor_head_oid.clone(),
                next_base_oid: plan.base_oid().to_string(),
                next_head_oid: plan.head_oid().to_string(),
                renames: Vec::new(),
            };
            git_engine::reconcile_anchor(&git_engine::AnchorReconciliationRequest {
                anchor: &anchor,
                transition: &transition,
                previous: &previous_text,
                next: next_text.as_ref(),
            })
            .unwrap()
        })
        .collect()
}

fn git_fixture() -> (tempfile::TempDir, String, String) {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    let lines = base_lines();
    write_lines(directory.path(), UNCHANGED_PATH, &lines);
    write_lines(directory.path(), MOVED_PATH, &lines);
    write_lines(directory.path(), DELETED_PATH, &["only line", "second line"]);
    stage_all(&repo);
    let old = commit(&repo, "old", None);

    let mut moved = vec!["use std::fmt;", ""];
    moved.extend_from_slice(&lines);
    write_lines(directory.path(), MOVED_PATH, &moved);
    std::fs::remove_file(directory.path().join(DELETED_PATH)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(DELETED_PATH)).unwrap();
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
    let new = commit(&repo, "new", Some(old));
    (directory, old.to_string(), new.to_string())
}

#[tokio::test]
async fn save_review_draft_round_trips_comments_and_both_sides() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let comments = vec![
        comment_dto(&draft_id, "src/main.rs", shared_types::DiffSide::Old, 4, HEAD),
        comment_dto(&draft_id, "src/other.rs", shared_types::DiffSide::New, 9, HEAD),
    ];
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Commented, comments);

    let returned = save_review_draft_impl(&sql, sent.clone()).await.unwrap();
    assert_eq!(returned.id, sent.id);
    assert_eq!(returned.pull_request_id, sent.pull_request_id);
    assert_eq!(returned.local_repository_id, sent.local_repository_id);
    assert_eq!(returned.worktree_id, sent.worktree_id);
    assert_eq!(returned.base_oid, sent.base_oid);
    assert_eq!(returned.head_oid, sent.head_oid);
    assert_eq!(returned.verdict, sent.verdict);
    assert_eq!(returned.body, sent.body);
    assert_eq!(returned.updated_at, sent.updated_at);
    assert_eq!(returned.comments.len(), TWO_COMMENTS);
    assert!(returned.comments.iter().any(|c| c.side == shared_types::DiffSide::Old));
    assert!(returned.comments.iter().any(|c| c.side == shared_types::DiffSide::New));
    assert!(returned.comments.iter().all(|c| c.anchor_state == AnchorStateDto::Fresh));
}

#[tokio::test]
async fn deleting_a_single_comment_reports_whether_a_row_matched() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let comments = vec![
        comment_dto(&draft_id, "src/main.rs", shared_types::DiffSide::New, 4, HEAD),
        comment_dto(&draft_id, "src/other.rs", shared_types::DiffSide::New, 9, HEAD),
    ];
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Commented, comments);
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();
    let record_id = RecordId::parse(&returned.id).unwrap();
    let comment_id = returned.comments[0].id.clone();

    assert!(delete_draft_comment_impl(&sql, comment_id.clone()).await.unwrap());
    assert_eq!(sql.list_draft_comments(record_id.clone()).await.unwrap().len(), TWO_COMMENTS - 1);
    assert!(!delete_draft_comment_impl(&sql, comment_id).await.unwrap());
    assert_eq!(sql.list_draft_comments(record_id).await.unwrap().len(), TWO_COMMENTS - 1);
}

#[tokio::test]
async fn discarding_a_draft_is_refused_once_it_is_submitting() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Commented, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();
    let record_id = RecordId::parse(&returned.id).unwrap();

    discard_review_draft_impl(&sql, returned.id.clone(), &TestClock::new(BASE_TIMESTAMP))
        .await
        .unwrap();
    let stored = sql.find_review_draft(record_id.clone()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Discarded);
    assert!(
        discard_review_draft_impl(&sql, returned.id.clone(), &TestClock::new(BASE_TIMESTAMP))
            .await
            .is_err()
    );

    let in_flight =
        draft_dto(&fresh_id(), &ids, HEAD, ReviewDraftVerdictDto::Commented, Vec::new());
    let in_flight = save_review_draft_impl(&sql, in_flight).await.unwrap();
    let in_flight_id = RecordId::parse(&in_flight.id).unwrap();
    sql.transition_review_draft_state(
        in_flight_id.clone(),
        store::ReviewDraftState::Drafting,
        store::ReviewDraftState::Submitting,
        BASE_TIMESTAMP,
    )
    .await
    .unwrap();
    assert!(
        discard_review_draft_impl(&sql, in_flight.id.clone(), &TestClock::new(BASE_TIMESTAMP))
            .await
            .is_err()
    );
    let still = sql.find_review_draft(in_flight_id).await.unwrap().unwrap();
    assert_eq!(still.state, store::ReviewDraftState::Submitting);
}

#[tokio::test]
async fn gui_command_recovers_an_interrupted_cli_draft_before_discarding() {
    if isolated_gui_command_test(GUI_RECOVERY_TEST) {
        return;
    }
    let (directory, sql, ids) = seeded_store().await;
    let repository = attach_real_repository(&directory, &sql, &ids).await;
    let draft_id = fresh_id();
    let saved = save_review_draft_impl(
        &sql,
        draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Commented, Vec::new()),
    )
    .await
    .expect("draft saved");
    let id = RecordId::parse(&saved.id).expect("draft id");
    sql.transition_review_draft_state(
        id.clone(),
        store::ReviewDraftState::Drafting,
        store::ReviewDraftState::Submitting,
        BASE_TIMESTAMP,
    )
    .await
    .expect("submission started");

    let unavailable =
        crate::review_draft_commands::interrupted_submission_path(&sql, &saved.id).await;
    assert!(matches!(
        unavailable,
        Err(crate::error::IpcError { code: IpcErrorCode::RepositoryNotInSession, .. })
    ));
    let unchanged = sql.find_review_draft(id.clone()).await.expect("unchanged lookup");
    assert_eq!(unchanged.expect("draft exists").state, store::ReviewDraftState::Submitting);

    grant_real_repository(&repository);
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&sql)));
    crate::review_draft_commands::discard_review_draft(app.state::<Arc<SqlStore>>(), saved.id)
        .await
        .expect("GUI command recovered and discarded the draft");
    let discarded = sql.find_review_draft(id).await.expect("discarded lookup");
    assert_eq!(
        discarded.expect("discarded draft exists").state,
        store::ReviewDraftState::Discarded
    );
}

#[tokio::test]
async fn gui_recovery_waits_for_provider_submission_receipt() {
    if isolated_gui_command_test(GUI_OVERLAP_TEST) {
        return;
    }
    let (directory, sql, ids) = seeded_store().await;
    let repository = attach_real_repository(&directory, &sql, &ids).await;
    let draft_id = fresh_id();
    let saved = save_review_draft_impl(
        &sql,
        draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Approved, Vec::new()),
    )
    .await
    .expect("draft saved");
    let scope = github_scope();
    let scripted = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull()),
        response(github_repository()),
        response(github_review()),
    ]);
    let (started, mut started_receiver) = watch::channel(false);
    let (release, release_receiver) = watch::channel(false);
    let transport =
        Arc::new(PausedReviewTransport { scripted, started, release: release_receiver });
    let adapter = Adapter::GitHub(
        GithubAdapter::new(fixture_client(&scope, transport)).expect("GitHub adapter"),
    );
    let (_provider_directory, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&sql)));
    assert!(app.manage(Arc::new(service)));
    let request = SubmitReviewDraftRequest {
        review_draft_id: saved.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let unavailable = crate::review_draft_commands::submit_review_draft(
        app.state::<Arc<SqlStore>>(),
        app.state::<Arc<ProviderService>>(),
        request.clone(),
    )
    .await;
    assert!(matches!(
        unavailable,
        Err(crate::error::IpcError { code: IpcErrorCode::RepositoryNotInSession, .. })
    ));
    grant_real_repository(&repository);
    let submit_handle = app.handle().clone();
    let submission = tokio::spawn(async move {
        crate::review_draft_commands::submit_review_draft(
            submit_handle.state::<Arc<SqlStore>>(),
            submit_handle.state::<Arc<ProviderService>>(),
            request,
        )
        .await
    });
    tokio::time::timeout(HUNG_SUBMIT_TEST_CEILING, async {
        loop {
            if *started_receiver.borrow_and_update() {
                break;
            }
            started_receiver.changed().await.expect("provider write started");
        }
    })
    .await
    .expect("provider write reached");
    let id = RecordId::parse(&saved.id).expect("draft id");
    let submitting = sql.find_review_draft(id.clone()).await.expect("draft lookup");
    assert_eq!(submitting.expect("draft exists").state, store::ReviewDraftState::Submitting);

    let discard_handle = app.handle().clone();
    let mut discarding = tokio::spawn(async move {
        crate::review_draft_commands::discard_review_draft(
            discard_handle.state::<Arc<SqlStore>>(),
            saved.id,
        )
        .await
    });
    assert!(tokio::time::timeout(GUI_RECOVERY_WAIT, &mut discarding).await.is_err());
    let still_submitting = sql.find_review_draft(id.clone()).await.expect("draft lookup");
    assert_eq!(still_submitting.expect("draft exists").state, store::ReviewDraftState::Submitting);

    release.send_replace(true);
    let receipt = tokio::time::timeout(HUNG_SUBMIT_TEST_CEILING, submission)
        .await
        .expect("submission finished")
        .expect("submission task")
        .expect("submission receipt stored");
    assert!(receipt.confirmed);
    let discard = tokio::time::timeout(HUNG_SUBMIT_TEST_CEILING, discarding)
        .await
        .expect("discard finished")
        .expect("discard task");
    assert!(discard.is_err());
    let submitted = sql.find_review_draft(id).await.expect("draft lookup");
    assert_eq!(submitted.expect("draft exists").state, store::ReviewDraftState::Submitted);
}

#[tokio::test]
async fn submitting_a_github_draft_sends_every_comment_and_marks_it_submitted() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let comments = vec![
        comment_dto(&draft_id, "src/main.rs", shared_types::DiffSide::New, 7, HEAD),
        comment_dto(&draft_id, "src/other.rs", shared_types::DiffSide::New, 9, HEAD),
    ];
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Approved, comments);
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let scope = github_scope();
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull()),
        response(github_repository()),
        response(github_review()),
    ]);
    let adapter =
        Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let receipt =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), request)
            .await
            .unwrap();
    assert!(receipt.confirmed);

    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Submitted);

    let requests = transport.requests.lock().unwrap();
    let post =
        requests.iter().find(|request| request.method() == Method::POST).expect("review POST");
    let payload: Value = serde_json::from_slice(post.body().unwrap().as_bytes().unwrap()).unwrap();
    let sent_comments = payload["comments"].as_array().expect("comments array");
    assert_eq!(returned.comments.len(), TWO_COMMENTS);
    assert_eq!(sent_comments.len(), returned.comments.len());
    assert_eq!(sent_comments[0]["path"], "src/main.rs");
    assert_eq!(sent_comments[0]["line"], 7);
    assert_eq!(sent_comments[0]["side"], "RIGHT");
    assert_eq!(sent_comments[1]["path"], "src/other.rs");
    assert_eq!(sent_comments[1]["line"], 9);
    assert_eq!(sent_comments[1]["side"], "RIGHT");
}

#[tokio::test]
async fn an_uncertain_github_write_leaves_the_draft_unconfirmed_and_blocks_resubmission() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(
        &draft_id,
        &ids,
        HEAD,
        ReviewDraftVerdictDto::Commented,
        vec![comment_dto(&draft_id, "src/main.rs", shared_types::DiffSide::New, 7, HEAD)],
    );
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let scope = github_scope();
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull()),
        response(github_repository()),
        response(json!({})),
    ]);
    let adapter = Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport)).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let receipt =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), request)
            .await
            .unwrap();
    assert!(!receipt.confirmed);

    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Unconfirmed);

    // A stale frontend cache still holding `drafting` must not revive the
    // row into a state from which submit is legal again (NGG-343).
    let stale_autosave =
        draft_dto(&returned.id, &ids, HEAD, ReviewDraftVerdictDto::Commented, Vec::new());
    let stale_autosave_refused = save_review_draft_impl(&sql, stale_autosave).await.unwrap_err();
    assert_eq!(IpcError::from(stale_autosave_refused).code, IpcErrorCode::Validation);
    let after_autosave =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(after_autosave.state, store::ReviewDraftState::Unconfirmed);

    let retry = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let refused = submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), retry)
        .await
        .unwrap_err();
    assert_eq!(IpcError::from(refused).code, IpcErrorCode::Validation);

    // The deliberate reopen is the only door back to Drafting; once taken,
    // a fresh submit is legal again (NGG-343).
    reopen_unconfirmed_review_draft_impl(
        &sql,
        returned.id.clone(),
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await
    .unwrap();
    let reopened =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(reopened.state, store::ReviewDraftState::Drafting);

    let deliberate_retry = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull()),
        response(github_repository()),
        response(json!({})),
    ]);
    let adapter = Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport)).unwrap());
    let (_second_provider_dir, second_service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    submit_review_draft_impl(
        &sql,
        &*second_service,
        &TestClock::new(BASE_TIMESTAMP),
        deliberate_retry,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn an_unconfirmed_draft_can_be_confirmed_as_submitted_at_the_command_boundary() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Commented, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let scope = github_scope();
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull()),
        response(github_repository()),
        response(json!({})),
    ]);
    let adapter = Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport)).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let receipt =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), request)
            .await
            .unwrap();
    assert!(!receipt.confirmed);

    confirm_review_draft_submission_impl(
        &sql,
        returned.id.clone(),
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await
    .unwrap();
    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Submitted);
}

#[tokio::test]
async fn confirming_or_reopening_a_drafting_draft_is_refused_at_the_command_boundary() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Commented, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let confirm_attempt = confirm_review_draft_submission_impl(
        &sql,
        returned.id.clone(),
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await;
    assert!(confirm_attempt.is_err());

    let reopen_attempt = reopen_unconfirmed_review_draft_impl(
        &sql,
        returned.id.clone(),
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await;
    assert!(reopen_attempt.is_err());

    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Drafting);
}

#[tokio::test]
async fn resubmitting_an_already_submitted_draft_is_refused_without_a_second_provider_call() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Approved, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let scope = github_scope();
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull()),
        response(github_repository()),
        response(github_review()),
    ]);
    let adapter =
        Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    let first_request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let receipt =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), first_request)
            .await
            .unwrap();
    assert!(receipt.confirmed);
    let requests_after_first_submit = transport.requests.lock().unwrap().len();
    assert_eq!(requests_after_first_submit, EXPECTED_FIRST_SUBMIT_PROVIDER_CALLS);

    let submitted =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(submitted.state, store::ReviewDraftState::Submitted);
    let submitted_updated_at = submitted.updated_at;

    let second_request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let refused =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), second_request)
            .await
            .unwrap_err();
    assert_eq!(IpcError::from(refused).code, IpcErrorCode::Validation);

    // The scripted transport carries exactly the replies the first submit
    // consumed; a second real provider call pops an empty queue and panics
    // rather than passing silently (NGG-343).
    assert_eq!(transport.requests.lock().unwrap().len(), requests_after_first_submit);

    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Submitted);
    assert_eq!(stored.updated_at, submitted_updated_at);
}

#[tokio::test]
async fn submitting_against_a_mismatched_target_makes_no_provider_call_and_a_matching_retry_still_succeeds()
 {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Approved, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let scope = github_scope();
    let transport = ScriptedTransport::new(Vec::new());
    let adapter =
        Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;

    let wrong_number = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: MISMATCHED_PULL_REQUEST_NUMBER,
    };
    let refused_number =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), wrong_number)
            .await
            .unwrap_err();
    assert_eq!(IpcError::from(refused_number).code, IpcErrorCode::Validation);
    assert_eq!(transport.requests.lock().unwrap().len(), 0);

    let mut wrong_repository = provider_repository(scope.id());
    wrong_repository.remote_id = MISMATCHED_REMOTE_REPOSITORY_ID.to_string();
    let wrong_repository_request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: wrong_repository,
        number: 7,
    };
    let refused_repository = submit_review_draft_impl(
        &sql,
        &*service,
        &TestClock::new(BASE_TIMESTAMP),
        wrong_repository_request,
    )
    .await
    .unwrap_err();
    assert_eq!(IpcError::from(refused_repository).code, IpcErrorCode::Validation);
    assert_eq!(transport.requests.lock().unwrap().len(), 0);

    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Drafting);

    let matching_transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull()),
        response(github_repository()),
        response(github_review()),
    ]);
    let matching_adapter = Adapter::GitHub(
        GithubAdapter::new(fixture_client(&scope, matching_transport.clone())).unwrap(),
    );
    let (_matching_provider_dir, matching_service) = service_with_connection(
        &scope,
        matching_adapter,
        ProviderKind::GitHub,
        ProviderDeployment::Cloud,
    )
    .await;
    let matching_request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let receipt = submit_review_draft_impl(
        &sql,
        &*matching_service,
        &TestClock::new(BASE_TIMESTAMP),
        matching_request,
    )
    .await
    .unwrap();
    assert!(receipt.confirmed);
    assert_eq!(
        matching_transport.requests.lock().unwrap().len(),
        EXPECTED_FIRST_SUBMIT_PROVIDER_CALLS
    );

    let stored_after_match =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored_after_match.state, store::ReviewDraftState::Submitted);
}

// NGG-345: number and remote_id alone must not clear a submit; the
// connected account's own identity has to match the stored owner too.
#[tokio::test]
async fn submitting_from_a_mismatched_connected_account_makes_no_provider_call() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Approved, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let api = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web = InstanceOrigin::parse("https://github.com").unwrap();
    let instance = identity::ProviderInstance::new(
        identity::ProviderKind::GitHub,
        identity::Deployment::Cloud,
        api,
        web,
    );
    let wrong_account_scope = identity::AccountScope::new(
        instance,
        identity::AccountId::new(MISMATCHED_CONNECTION_ACCOUNT_ID).unwrap(),
    );
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = Adapter::GitHub(
        GithubAdapter::new(fixture_client(&wrong_account_scope, transport.clone())).unwrap(),
    );
    let (_provider_dir, service) = service_with_connection(
        &wrong_account_scope,
        adapter,
        ProviderKind::GitHub,
        ProviderDeployment::Cloud,
    )
    .await;

    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(wrong_account_scope.id()),
        number: 7,
    };
    let refused =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), request)
            .await
            .unwrap_err();
    assert_eq!(IpcError::from(refused).code, IpcErrorCode::Validation);
    assert!(transport.requests.lock().unwrap().is_empty());

    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Drafting);
}

#[tokio::test]
async fn submitting_from_a_mismatched_origin_refuses_each_port_and_base_path() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Approved, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let mut refused_origins = 0;
    for web_origin in MISMATCHED_ACCOUNT_ORIGINS {
        let instance = identity::ProviderInstance::new(
            identity::ProviderKind::GitHub,
            identity::Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse(web_origin).unwrap(),
        );
        let scope = identity::AccountScope::new(
            instance,
            identity::AccountId::new(SEEDED_PROVIDER_ACCOUNT_ID).unwrap(),
        );
        let transport = ScriptedTransport::new(Vec::new());
        let adapter =
            Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
        let (_provider_dir, service) = service_with_connection(
            &scope,
            adapter,
            ProviderKind::GitHub,
            ProviderDeployment::Cloud,
        )
        .await;
        let request = SubmitReviewDraftRequest {
            review_draft_id: returned.id.clone(),
            repository: provider_repository(scope.id()),
            number: 7,
        };
        let refused =
            submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), request)
                .await
                .unwrap_err();
        assert!(matches!(refused, shared_errors::Error::Validation { .. }));
        assert!(transport.requests.lock().unwrap().is_empty());
        refused_origins += 1;
    }
    assert_eq!(refused_origins, EXPECTED_REFUSED_ORIGINS);
    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Drafting);
}

#[tokio::test]
async fn a_hard_github_failure_reverts_the_draft_to_drafting() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(
        &draft_id,
        &ids,
        HEAD,
        ReviewDraftVerdictDto::Commented,
        vec![comment_dto(&draft_id, "src/main.rs", shared_types::DiffSide::New, 7, HEAD)],
    );
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let scope = github_scope();
    let transport =
        ScriptedTransport::new(vec![Err(TransportFault::new(ConnectionFailure::Trust))]);
    let adapter = Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport)).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let result =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), request).await;
    assert!(result.is_err());

    let stored =
        sql.find_review_draft(RecordId::parse(&returned.id).unwrap()).await.unwrap().unwrap();
    assert_eq!(stored.state, store::ReviewDraftState::Drafting);
}

fn gitlab_merge_request() -> Value {
    json!({"id":900,"iid":7,"title":"Review","description":"body",
        "state":"opened","draft":false,"author":{"username":"author"},
        "source_project_id":42,"target_project_id":42,"source_branch":"topic",
        "target_branch":"main","sha":HEAD,
        "diff_refs":{"head_sha":HEAD,"base_sha":BASE,"start_sha":BASE},
        "web_url":"https://gitlab.com/group/project/-/merge_requests/7",
        "created_at":CREATED,"updated_at":CREATED})
}

fn gitlab_source_branch() -> Value {
    json!({"name":"topic","commit":{"id":HEAD}})
}

fn gitlab_discussion() -> Value {
    json!({"id":"discussion","notes":[{"id":1,
        "author":{"username":RECONCILING_USERNAME},"body":"note","created_at":CREATED,
        "resolvable":true,"resolved":false,
        "position":{"position_type":"text","head_sha":HEAD,"base_sha":BASE,
            "start_sha":BASE,"new_path":"src/main.rs","old_path":"src/main.rs",
            "new_line":7}}]})
}

fn gitlab_user() -> Value {
    json!({"id":12345,"username":RECONCILING_USERNAME})
}

fn bad_request() -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::BAD_REQUEST,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&json!({"message":"approval rejected"})).unwrap(),
    })
}

fn no_content() -> TransportResult {
    Ok(HttpResponse { status: StatusCode::NO_CONTENT, headers: HeaderMap::new(), body: Vec::new() })
}

struct PartialGitlabFixture {
    _directory: tempfile::TempDir,
    _provider_dir: tempfile::TempDir,
    sql: Arc<SqlStore>,
    service: ProviderService,
    transport: Arc<ScriptedTransport>,
    request: SubmitReviewDraftRequest,
}

async fn partially_submitted_gitlab_draft(
    reconcile_replies: Vec<TransportResult>,
) -> PartialGitlabFixture {
    let (directory, sql, ids) = seeded_gitlab_store().await;
    let draft_id = fresh_id();
    let mut sent = draft_dto(
        &draft_id,
        &ids,
        HEAD,
        ReviewDraftVerdictDto::Approved,
        vec![comment_dto(&draft_id, "src/main.rs", shared_types::DiffSide::New, 7, HEAD)],
    );
    sent.body = String::new();
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();
    let scope = gitlab_scope();
    let mut replies = vec![
        response_dated(gitlab_user(), SUBMIT_SERVER_DATE),
        response(gitlab_merge_request()),
        response(gitlab_source_branch()),
        response(json!([{"new_path":"src/main.rs","old_path":"src/main.rs",
            "renamed_file":false,"new_file":false,"deleted_file":false}])),
        response(json!([])),
        response(json!({"id":11})),
        response(gitlab_merge_request()),
        response(gitlab_source_branch()),
        no_content(),
        bad_request(),
    ];
    replies.extend(reconcile_replies);
    let transport = ScriptedTransport::new(replies);
    let adapter =
        Adapter::GitLab(GitlabAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
    let (provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitLab, ProviderDeployment::Cloud)
            .await;
    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let result =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), request.clone())
            .await;
    assert!(
        matches!(&result, Err(shared_errors::Error::ReviewPartiallySubmitted { .. })),
        "{result:?}"
    );
    assert_eq!(transport.requests.lock().unwrap().len(), PARTIAL_SUBMIT_REQUESTS);
    let started_at = sql
        .find_review_draft_submission_started_at(RecordId::parse(&request.review_draft_id).unwrap())
        .await
        .unwrap();
    assert_eq!(started_at, Some(SUBMIT_SERVER_TIMESTAMP));
    PartialGitlabFixture {
        _directory: directory,
        _provider_dir: provider_dir,
        sql,
        service,
        transport,
        request,
    }
}

#[tokio::test]
async fn unattributed_gitlab_draft_note_keeps_the_local_draft_unconfirmed() {
    let (_directory, sql, ids) = seeded_gitlab_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(
        &draft_id,
        &ids,
        HEAD,
        ReviewDraftVerdictDto::Commented,
        vec![comment_dto(&draft_id, "src/main.rs", shared_types::DiffSide::New, 7, HEAD)],
    );
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();
    let scope = gitlab_scope();
    let transport = ScriptedTransport::new(vec![
        response_dated(gitlab_user(), SUBMIT_SERVER_DATE),
        response(gitlab_merge_request()),
        response(gitlab_source_branch()),
        response(json!([{"new_path":"src/main.rs","old_path":"src/main.rs",
            "renamed_file":false,"new_file":false,"deleted_file":false}])),
        response(json!([])),
        response(json!({})),
    ]);
    let adapter =
        Adapter::GitLab(GitlabAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitLab, ProviderDeployment::Cloud)
            .await;
    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let result =
        submit_review_draft_impl(&sql, &*service, &TestClock::new(BASE_TIMESTAMP), request).await;
    assert!(matches!(result, Err(shared_errors::Error::ReviewDraftCleanupIncomplete { .. })));
    assert_eq!(stored_state(&sql, &returned.id).await, store::ReviewDraftState::Unconfirmed);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
}

impl PartialGitlabFixture {
    async fn state(&self) -> store::ReviewDraftState {
        stored_state(&self.sql, &self.request.review_draft_id).await
    }

    async fn reconcile(&self) -> ReconcileReviewDraftSubmissionOutcome {
        reconcile_review_draft_submission_impl(
            &self.sql,
            &*self.service,
            &TestClock::new(BASE_TIMESTAMP),
            self.request.clone(),
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn partially_submitted_gitlab_review_is_a_typed_error_and_stays_unconfirmed() {
    let fixture = partially_submitted_gitlab_draft(Vec::new()).await;
    assert_eq!(fixture.state().await, store::ReviewDraftState::Unconfirmed);
    let retry = submit_review_draft_impl(
        &fixture.sql,
        &*fixture.service,
        &TestClock::new(BASE_TIMESTAMP),
        fixture.request.clone(),
    )
    .await;
    assert!(retry.is_err());
    assert_eq!(fixture.transport.requests.lock().unwrap().len(), PARTIAL_SUBMIT_REQUESTS);
    assert_eq!(fixture.state().await, store::ReviewDraftState::Unconfirmed);
}

#[tokio::test]
async fn reconciling_a_review_with_the_approval_missing_stays_unconfirmed_as_partial() {
    let fixture = partially_submitted_gitlab_draft(vec![
        response(gitlab_user()),
        response(json!([gitlab_discussion()])),
        response(gitlab_merge_request()),
        response(gitlab_source_branch()),
        response(json!({"approved":false,"approved_by":[]})),
        response(json!([])),
    ])
    .await;
    let outcome = fixture.reconcile().await;
    assert_eq!(outcome.status, ReviewDraftReconciliationStatus::Partial);
    assert_eq!((outcome.posted, outcome.expected), (1, 2));
    assert_eq!(fixture.state().await, store::ReviewDraftState::Unconfirmed);
}

#[tokio::test]
async fn reconciling_a_review_the_provider_holds_entirely_marks_it_submitted() {
    let fixture = partially_submitted_gitlab_draft(vec![
        response(gitlab_user()),
        response(json!([gitlab_discussion()])),
        response(gitlab_merge_request()),
        response(gitlab_source_branch()),
        response(json!({"approved":true,"approved_by":[{"user":{"id":12345,
            "username":RECONCILING_USERNAME},"approved_at":CREATED}]})),
    ])
    .await;
    let outcome = fixture.reconcile().await;
    assert_eq!(outcome.status, ReviewDraftReconciliationStatus::Submitted);
    assert_eq!((outcome.posted, outcome.expected), (2, 2));
    assert_eq!(fixture.state().await, store::ReviewDraftState::Submitted);
}

#[tokio::test]
async fn reconciling_a_review_left_as_unpublished_gitlab_drafts_stays_unconfirmed_as_staged() {
    let fixture = partially_submitted_gitlab_draft(vec![
        response(gitlab_user()),
        response(json!([])),
        response(gitlab_merge_request()),
        response(gitlab_source_branch()),
        response(json!({"approved":false,"approved_by":[]})),
        response(json!([{"id":31,"note":"note","author":{"id":12345}}])),
    ])
    .await;
    let outcome = fixture.reconcile().await;
    assert_eq!(outcome.status, ReviewDraftReconciliationStatus::Staged);
    assert_eq!((outcome.posted, outcome.expected), (0, 2));
    assert_eq!(fixture.state().await, store::ReviewDraftState::Unconfirmed);
}

#[tokio::test]
async fn reconciling_a_review_ignores_notes_written_before_this_submission_began() {
    let mut earlier = gitlab_discussion();
    earlier["notes"][0]["created_at"] = json!("2020-01-01T00:00:00Z");
    let fixture = partially_submitted_gitlab_draft(vec![
        response(gitlab_user()),
        response(json!([earlier])),
        response(gitlab_merge_request()),
        response(gitlab_source_branch()),
        response(json!({"approved":false,"approved_by":[]})),
        response(json!([])),
    ])
    .await;
    let outcome = fixture.reconcile().await;
    assert_eq!(outcome.status, ReviewDraftReconciliationStatus::ReturnedToDraft);
    assert_eq!((outcome.posted, outcome.expected), (0, 2));
    assert_eq!(fixture.state().await, store::ReviewDraftState::Drafting);
}

#[tokio::test]
async fn reconciling_a_review_the_provider_does_not_hold_returns_it_to_drafting() {
    let fixture = partially_submitted_gitlab_draft(vec![
        response(gitlab_user()),
        response(json!([])),
        response(gitlab_merge_request()),
        response(gitlab_source_branch()),
        response(json!({"approved":false,"approved_by":[]})),
        response(json!([])),
    ])
    .await;
    let outcome = fixture.reconcile().await;
    assert_eq!(outcome.status, ReviewDraftReconciliationStatus::ReturnedToDraft);
    assert_eq!((outcome.posted, outcome.expected), (0, 2));
    assert_eq!(fixture.state().await, store::ReviewDraftState::Drafting);
}

#[tokio::test]
async fn an_unconfirmed_review_can_be_discarded_instead_of_reconciled() {
    let fixture = partially_submitted_gitlab_draft(Vec::new()).await;
    discard_review_draft_impl(
        &fixture.sql,
        fixture.request.review_draft_id.clone(),
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await
    .unwrap();
    assert_eq!(fixture.state().await, store::ReviewDraftState::Discarded);
}

#[tokio::test]
async fn reconciling_a_draft_that_is_not_unconfirmed_is_refused_without_a_provider_call() {
    let (_directory, sql, ids) = seeded_gitlab_store().await;
    let draft_id = fresh_id();
    let returned = save_review_draft_impl(
        &sql,
        draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Commented, Vec::new()),
    )
    .await
    .unwrap();
    let scope = gitlab_scope();
    let transport = ScriptedTransport::new(Vec::new());
    let adapter =
        Adapter::GitLab(GitlabAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitLab, ProviderDeployment::Cloud)
            .await;
    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id,
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let refused = reconcile_review_draft_submission_impl(
        &sql,
        &*service,
        &TestClock::new(BASE_TIMESTAMP),
        request,
    )
    .await;
    assert!(refused.is_err());
    assert!(transport.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reconciling_anchors_reports_unchanged_relocated_and_orphaned() {
    let (git_directory, old_head, new_head) = git_fixture();
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let comments = vec![
        comment_dto(&draft_id, UNCHANGED_PATH, shared_types::DiffSide::New, 4, &old_head),
        comment_dto(&draft_id, MOVED_PATH, shared_types::DiffSide::New, 4, &old_head),
        comment_dto(&draft_id, DELETED_PATH, shared_types::DiffSide::New, 1, &old_head),
    ];
    let mut sent =
        draft_dto(&draft_id, &ids, &new_head, ReviewDraftVerdictDto::Commented, comments);
    sent.base_oid = old_head.clone();
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();
    assert_eq!(returned.comments.len(), THREE_COMMENTS);
    assert!(returned.comments.iter().all(|c| c.anchor_state == AnchorStateDto::Stale));

    let unchanged_id =
        returned.comments.iter().find(|c| c.path == UNCHANGED_PATH).unwrap().id.clone();
    let moved_id = returned.comments.iter().find(|c| c.path == MOVED_PATH).unwrap().id.clone();
    let deleted_id = returned.comments.iter().find(|c| c.path == DELETED_PATH).unwrap().id.clone();

    let repo_path = git_directory.path().to_str().unwrap().to_string();
    let plan = plan_review_draft_anchors(&sql, returned.id.clone()).await.unwrap();
    assert_eq!(plan.stale_requests().len(), THREE_COMMENTS);
    let resolutions = resolve_anchor_plan(&repo_path, &plan);
    let validated = validate_review_draft_anchor_resolutions(
        &repo_path,
        plan.base_oid(),
        plan.head_oid(),
        plan.stale_requests(),
        resolutions,
    )
    .unwrap();
    let response =
        apply_review_draft_anchors(&sql, plan, validated, &TestClock::new(BASE_TIMESTAMP))
            .await
            .unwrap();
    assert_eq!(response.outcomes.len(), THREE_COMMENTS);

    let mut unchanged = 0usize;
    let mut relocated = 0usize;
    let mut orphaned = 0usize;
    for outcome in &response.outcomes {
        match outcome {
            DraftCommentAnchorOutcome::Unchanged { comment_id } if *comment_id == unchanged_id => {
                unchanged += 1;
            }
            DraftCommentAnchorOutcome::Relocated {
                comment_id,
                line_start,
                line_end,
                line_shift,
            } if *comment_id == moved_id => {
                assert_eq!(*line_start, MOVED_LINE_COUNT);
                assert_eq!(*line_end, MOVED_LINE_COUNT);
                assert_eq!(*line_shift, MOVED_LINE_SHIFT);
                relocated += 1;
            }
            DraftCommentAnchorOutcome::Orphaned { comment_id, reason, .. }
                if *comment_id == deleted_id =>
            {
                assert_eq!(*reason, shared_types::AnchorOrphanReason::FileRemoved);
                orphaned += 1;
            }
            other => panic!("unexpected anchor outcome: {other:?}"),
        }
    }
    assert_eq!(unchanged, 1);
    assert_eq!(relocated, 1);
    assert_eq!(orphaned, 1);

    let stored = sql.list_draft_comments(RecordId::parse(&returned.id).unwrap()).await.unwrap();
    let moved_stored = stored.iter().find(|s| s.comment.id.as_str() == moved_id.as_str()).unwrap();
    assert_eq!(moved_stored.anchor_state, store::AnchorState::Fresh);
    assert_eq!(moved_stored.comment.line_start, MOVED_LINE_COUNT);
    let deleted_stored =
        stored.iter().find(|s| s.comment.id.as_str() == deleted_id.as_str()).unwrap();
    assert_eq!(deleted_stored.anchor_state, store::AnchorState::Stale);
}

#[test]
fn a_review_anchor_rejection_maps_to_its_own_ipc_code() {
    let error = shared_errors::Error::ReviewAnchor {
        reason: shared_errors::ReviewAnchorRejection::LineRangeInverted,
    };
    let mapped = IpcError::from(&error);
    assert_eq!(mapped.code, IpcErrorCode::ReviewAnchorRejected);
}

#[test]
fn incomplete_review_draft_cleanup_maps_to_partial_submission_for_the_ui() {
    let error = shared_errors::Error::ReviewDraftCleanupIncomplete {
        source: Box::new(shared_errors::Error::Validation { reason: "missing note ID".into() }),
        detail: "unknown note".into(),
    };
    assert_eq!(IpcError::from(&error).code, IpcErrorCode::ReviewPartiallySubmitted);
}

async fn stored_state(sql: &SqlStore, draft_id: &str) -> store::ReviewDraftState {
    sql.find_review_draft(RecordId::parse(draft_id).unwrap()).await.unwrap().unwrap().state
}

fn hung_submission_replies() -> Vec<Option<TransportResult>> {
    vec![
        Some(response(github_repository())),
        Some(response(github_pull())),
        Some(response(github_repository())),
        None,
    ]
}

// NGG-348: a provider call that never answers must not pin the draft in
// Submitting for the session; it lands Unconfirmed and stays recoverable.
#[tokio::test]
async fn a_provider_submission_that_never_answers_lands_unconfirmed_and_can_be_recovered() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Commented, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let scope = github_scope();
    let mut replies = hung_submission_replies();
    replies.extend(hung_submission_replies());
    let transport = HangingTransport::new(replies);
    let adapter =
        Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    let request = || SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };

    let receipt = tokio::time::timeout(
        HUNG_SUBMIT_TEST_CEILING,
        submit_review_draft_within(
            &sql,
            &*service,
            &TestClock::new(BASE_TIMESTAMP),
            request(),
            HUNG_SUBMIT_TIMEOUT,
        ),
    )
    .await
    .expect("the injected provider timeout must end the submission")
    .unwrap();
    assert!(!receipt.confirmed);
    assert!(receipt.receipt_id.is_none());
    assert_eq!(stored_state(&sql, &returned.id).await, store::ReviewDraftState::Unconfirmed);

    let attempted = transport.requests.lock().unwrap().len();
    assert_eq!(attempted, EXPECTED_FIRST_SUBMIT_PROVIDER_CALLS);
    let posts = transport
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request.method() == Method::POST)
        .count();
    assert_eq!(posts, 1);

    reopen_unconfirmed_review_draft_impl(
        &sql,
        returned.id.clone(),
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await
    .unwrap();
    assert_eq!(stored_state(&sql, &returned.id).await, store::ReviewDraftState::Drafting);

    let second = tokio::time::timeout(
        HUNG_SUBMIT_TEST_CEILING,
        submit_review_draft_within(
            &sql,
            &*service,
            &TestClock::new(BASE_TIMESTAMP),
            request(),
            HUNG_SUBMIT_TIMEOUT,
        ),
    )
    .await
    .expect("the injected provider timeout must end the second submission")
    .unwrap();
    assert!(!second.confirmed);
    assert_eq!(stored_state(&sql, &returned.id).await, store::ReviewDraftState::Unconfirmed);

    confirm_review_draft_submission_impl(
        &sql,
        returned.id.clone(),
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await
    .unwrap();
    assert_eq!(stored_state(&sql, &returned.id).await, store::ReviewDraftState::Submitted);
}

#[tokio::test]
async fn a_provider_submission_answering_within_the_timeout_is_submitted() {
    let (_directory, sql, ids) = seeded_store().await;
    let draft_id = fresh_id();
    let sent = draft_dto(&draft_id, &ids, HEAD, ReviewDraftVerdictDto::Approved, Vec::new());
    let returned = save_review_draft_impl(&sql, sent).await.unwrap();

    let scope = github_scope();
    let transport = HangingTransport::new(vec![
        Some(response(github_repository())),
        Some(response(github_pull())),
        Some(response(github_repository())),
        Some(response(github_review())),
    ]);
    let adapter =
        Adapter::GitHub(GithubAdapter::new(fixture_client(&scope, transport.clone())).unwrap());
    let (_provider_dir, service) =
        service_with_connection(&scope, adapter, ProviderKind::GitHub, ProviderDeployment::Cloud)
            .await;
    let request = SubmitReviewDraftRequest {
        review_draft_id: returned.id.clone(),
        repository: provider_repository(scope.id()),
        number: 7,
    };
    let receipt = submit_review_draft_within(
        &sql,
        &*service,
        &TestClock::new(BASE_TIMESTAMP),
        request,
        GENEROUS_SUBMIT_TIMEOUT,
    )
    .await
    .unwrap();
    assert!(receipt.confirmed);
    assert!(receipt.receipt_id.is_some());
    assert_eq!(transport.requests.lock().unwrap().len(), EXPECTED_FIRST_SUBMIT_PROVIDER_CALLS);
    assert_eq!(stored_state(&sql, &returned.id).await, store::ReviewDraftState::Submitted);
}
