use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    },
};
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::review_capture::{
    GITHUB_REVIEW_FILES_PAGE_CEILING, ReviewCaptureOutcome, ReviewCaptureRefusal,
    ReviewComparisonBaseSource, ReviewInventoryCompleteness, ReviewInventoryTruncation,
    ReviewPatchCoverage,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::DEFAULT_PAGE_SIZE;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, MAX_RESPONSE_BYTES, ResponseFuture, SpendCaller,
    TransportResult,
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderValue},
};
use serde_json::{Value, json};

const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MOVED_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const CANDIDATE: &str = "dddddddddddddddddddddddddddddddddddddddd";
const TOKEN: &str = "review-capture-fixture-token";
const CREATED: &str = "2026-09-20T12:00:00Z";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn assert_consumed(&self) {
        assert!(self.replies.lock().unwrap().is_empty());
    }

    fn request_paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.url().path().to_owned())
            .collect()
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

fn response(value: Value) -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

fn paged_response(value: Value, next: Option<&str>) -> TransportResult {
    let mut reply = response(value).unwrap();
    if let Some(next) = next {
        reply
            .headers
            .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
    }
    Ok(reply)
}

fn github_file_pages(files: &[Value]) -> Vec<TransportResult> {
    let page_size = DEFAULT_PAGE_SIZE as usize;
    let page_count = files.chunks(page_size).count();
    assert!(page_count > 0);
    files
        .chunks(page_size)
        .enumerate()
        .map(|(index, chunk)| {
            let next = (index + 1 < page_count).then(|| {
                format!(
                    "https://api.github.com:443/repositories/42/pulls/7/files?per_page={DEFAULT_PAGE_SIZE}&page={}",
                    index + 2
                )
            });
            paged_response(Value::Array(chunk.to_vec()), next.as_deref())
        })
        .collect()
}

fn github_scope() -> AccountScope {
    AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        ),
        AccountId::new("1").unwrap(),
    )
}

fn gitlab_scope() -> AccountScope {
    AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitLab,
            Deployment::Cloud,
            InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
            InstanceOrigin::parse("https://gitlab.com").unwrap(),
        ),
        AccountId::new("1").unwrap(),
    )
}

fn repository(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}

fn client(scope: AccountScope, transport: Arc<ScriptedTransport>) -> ApiClient {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(scope.instance().kind()),
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
}

fn github_pull(count: u64, head: &str) -> Value {
    json!({
        "id":900,"number":7,"changed_files":count,"title":"Review","body":"body","state":"open","draft":false,
        "user":{"login":"author"},"head":{"repo":{"id":99,"full_name":"fork/project"},"ref":"topic","sha":head},
        "base":{"repo":{"id":42,"full_name":"group/project"},"ref":"main","sha":BASE},
        "html_url":"https://github.com/group/project/pull/7","created_at":CREATED,"updated_at":CREATED
    })
}

fn github_repository() -> Value {
    json!({
        "id":42,"full_name":"group/project","fork":false,
        "html_url":"https://github.com/group/project"
    })
}

fn github_file(index: usize, omit_patch_with_unknown_field: bool) -> Value {
    let mut value = json!({
        "filename":format!("src/{index}.rs"),"status":"modified","additions":1,"deletions":1,
        "patch":"@@ -1 +1 @@\n-old\n+new\n"
    });
    if omit_patch_with_unknown_field {
        value["provider_extra"] = Value::Bool(true);
        value.as_object_mut().unwrap().remove("patch");
    }
    value
}

fn compare() -> Value {
    json!({"merge_base_commit":{"sha":CANDIDATE}})
}

fn gitlab_merge(changes_count: &str, head: &str, diff_head: &str) -> Value {
    json!({
        "id":900,"iid":7,"changes_count":changes_count,"title":"Review","description":"body","state":"opened","draft":false,
        "author":{"username":"author"},"source_project_id":99,"target_project_id":42,"source_branch":"topic","target_branch":"main","sha":head,
        "diff_refs":{"head_sha":diff_head,"base_sha":CANDIDATE,"start_sha":BASE},
        "web_url":"https://gitlab.com/group/project/-/merge_requests/7","created_at":CREATED,"updated_at":CREATED
    })
}

fn gitlab_file(path: &str, collapsed: bool, too_large: bool) -> Value {
    json!({
        "old_path":path,"new_path":path,"a_mode":"100644","b_mode":"100644",
        "diff":"@@ -1 +1 @@\n-old\n+new\n","collapsed":collapsed,"too_large":too_large,
        "new_file":false,"renamed_file":false,"deleted_file":false
    })
}

fn gitlab_branch() -> Value {
    json!({"name":"main","commit":{"id":BASE}})
}

fn gitlab_branch_at(oid: &str) -> Value {
    json!({"name":"main","commit":{"id":oid}})
}

fn gitlab_version() -> Value {
    json!({
        "id":110,"merge_request_id":900,"head_commit_sha":HEAD,"base_commit_sha":CANDIDATE,
        "start_commit_sha":BASE,"state":"collected","real_size":"1"
    })
}

fn gitlab_version_response(diffs: Value) -> Value {
    let mut version = gitlab_version();
    version["diffs"] = diffs;
    version
}

#[tokio::test]
async fn github_collects_a_cross_fork_1001_file_inventory_with_a_pinned_sha_compare_request() {
    const FILE_COUNT: usize = 1_001;
    let scope = github_scope();
    let mut files: Vec<_> = (0..FILE_COUNT).map(|index| github_file(index, index == 0)).collect();
    files[1]["status"] = Value::String("renamed".to_owned());
    files[1]["previous_filename"] = Value::String("src/previous.rs".to_owned());
    files[1].as_object_mut().unwrap().remove("patch");
    let expected_file_requests = files.len().div_ceil(DEFAULT_PAGE_SIZE as usize);
    let mut replies = vec![
        response(github_repository()),
        response(github_pull(FILE_COUNT as u64, HEAD)),
        response(compare()),
    ];
    replies.extend(github_file_pages(&files));
    replies.push(response(github_pull(FILE_COUNT as u64, HEAD)));
    let transport = ScriptedTransport::new(replies);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    let ReviewCaptureOutcome::Captured(capture) = outcome else {
        panic!("the complete capture must succeed");
    };
    assert_eq!(capture.files.len(), FILE_COUNT);
    assert_eq!(capture.comparison_candidate.oid, CANDIDATE);
    assert_eq!(
        capture.comparison_candidate.source,
        ReviewComparisonBaseSource::GithubPinnedCompare
    );
    assert_eq!(capture.files[0].coverage, ReviewPatchCoverage::ProviderOmitted);
    assert_eq!(capture.files[1].coverage, ReviewPatchCoverage::ProviderOmitted);
    assert_eq!(capture.inventory_provenance.expected_file_count, FILE_COUNT);
    assert!(capture.inventory_provenance.terminal_page_observed);
    assert_eq!(
        transport.request_paths()[2],
        format!("/repos/group/project/compare/{BASE}...{HEAD}"),
    );
    let file_requests = transport
        .request_paths()
        .into_iter()
        .filter(|path| path.ends_with("/pulls/7/files"))
        .count();
    assert_eq!(file_requests, expected_file_requests);
    transport.assert_consumed();
}

#[tokio::test]
async fn github_large_capture_stops_requests_at_the_page_exceeding_the_inventory_budget() {
    const BUDGET_PAGE_COUNT: usize = 3;
    const TEST_PATCH_BYTES: usize = 32 * 1024;
    let scope = github_scope();
    let page_size = DEFAULT_PAGE_SIZE as usize;
    let expected_file_count = GITHUB_REVIEW_FILES_PAGE_CEILING - page_size + 1;
    assert!(TEST_PATCH_BYTES * page_size < MAX_RESPONSE_BYTES);
    let mut files: Vec<_> =
        (0..BUDGET_PAGE_COUNT * page_size).map(|index| github_file(index, false)).collect();
    for file in &mut files {
        file["patch"] = Value::String("x".repeat(TEST_PATCH_BYTES));
    }
    let pages = github_file_pages(&files);
    assert_eq!(pages.len(), BUDGET_PAGE_COUNT);
    assert!(pages.iter().all(|page| page.as_ref().unwrap().body.len() < MAX_RESPONSE_BYTES));
    let mut replies = vec![
        response(github_repository()),
        response(github_pull(expected_file_count as u64, HEAD)),
        response(compare()),
    ];
    replies.extend(pages);
    replies.push(response(github_pull(expected_file_count as u64, HEAD)));
    let transport = ScriptedTransport::new(replies);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    let ReviewCaptureOutcome::Captured(capture) = outcome else {
        panic!("byte-limited inventory must preserve its capture fence")
    };
    assert_eq!(
        capture.inventory_completeness,
        ReviewInventoryCompleteness::Truncated(ReviewInventoryTruncation::ProtocolBytesExceeded),
    );
    assert_eq!(capture.inventory_provenance.page_count, BUDGET_PAGE_COUNT);
    let file_requests = transport
        .request_paths()
        .into_iter()
        .filter(|path| path.ends_with("/pulls/7/files"))
        .count();
    assert_eq!(file_requests, BUDGET_PAGE_COUNT);
    transport.assert_consumed();
}

#[tokio::test]
async fn github_captures_a_moved_head_through_the_compare_and_the_file_pages() {
    let scope = github_scope();
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull(1, MOVED_HEAD)),
        response(compare()),
        response(json!([github_file(0, false)])),
        response(github_pull(1, MOVED_HEAD)),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    let ReviewCaptureOutcome::Captured(capture) = outcome else {
        panic!("a head that moved since the cache was synchronised must still capture");
    };
    assert_eq!(capture.before.head_oid, MOVED_HEAD);
    assert_eq!(capture.files.len(), 1);
    let paths = transport.request_paths();
    assert_eq!(paths.len(), 5, "the capture must reach the compare and the file page");
    assert_eq!(paths[2], format!("/repos/group/project/compare/{BASE}...{MOVED_HEAD}"));
    transport.assert_consumed();
}

#[tokio::test]
async fn gitlab_captures_a_moved_head_through_the_selected_version_diffs() {
    let scope = gitlab_scope();
    let mut moved_version = gitlab_version();
    moved_version["head_commit_sha"] = Value::String(MOVED_HEAD.to_owned());
    let mut moved_diffs = moved_version.clone();
    moved_diffs["diffs"] = json!([gitlab_file("src/main.rs", false, false)]);
    let transport = ScriptedTransport::new(vec![
        response(gitlab_merge("1", MOVED_HEAD, MOVED_HEAD)),
        response(gitlab_branch()),
        response(json!([moved_version.clone()])),
        response(moved_diffs),
        response(gitlab_merge("1", MOVED_HEAD, MOVED_HEAD)),
        response(gitlab_branch()),
        response(json!([moved_version])),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    let ReviewCaptureOutcome::Captured(capture) = outcome else {
        panic!("a head that moved since the cache was synchronised must still capture");
    };
    assert_eq!(capture.before.head_oid, MOVED_HEAD);
    assert_eq!(capture.files.len(), 1);
    let paths = transport.request_paths();
    assert_eq!(paths.len(), 7, "the capture must reach the selected version diffs");
    assert!(paths.iter().any(|path| path.contains("/versions/")));
    transport.assert_consumed();
}

#[tokio::test]
async fn github_rejects_a_same_file_inventory_when_the_head_changes_before_the_final_read() {
    let scope = github_scope();
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull(1, HEAD)),
        response(compare()),
        response(json!([github_file(0, false)])),
        response(github_pull(1, MOVED_HEAD)),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    assert!(matches!(
        outcome,
        ReviewCaptureOutcome::Refused(ReviewCaptureRefusal::ChangedDuringCapture { .. })
    ));
    transport.assert_consumed();
}

#[tokio::test]
async fn github_rejects_a_same_head_retarget_before_returning_the_capture() {
    let scope = github_scope();
    let mut retargeted = github_pull(1, HEAD);
    retargeted["base"]["ref"] = Value::String("release".to_owned());
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull(1, HEAD)),
        response(compare()),
        response(json!([github_file(0, false)])),
        response(retargeted),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    assert!(matches!(
        outcome,
        ReviewCaptureOutcome::Refused(ReviewCaptureRefusal::ChangedDuringCapture { .. })
    ));
    transport.assert_consumed();
}

#[tokio::test]
async fn github_rejects_duplicate_provider_paths() {
    let scope = github_scope();
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(github_pull(2, HEAD)),
        response(compare()),
        response(json!([github_file(0, false), github_file(0, false)])),
        response(github_pull(2, HEAD)),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    assert_eq!(
        outcome,
        ReviewCaptureOutcome::Refused(ReviewCaptureRefusal::DuplicatePath {
            path: "src/0.rs".to_owned(),
        }),
    );
    transport.assert_consumed();
}

#[tokio::test]
async fn gitlab_requires_a_diff_base_bound_to_the_captured_head_and_retains_collapsed_coverage() {
    let scope = gitlab_scope();
    let transport = ScriptedTransport::new(vec![
        response(gitlab_merge("1", HEAD, HEAD)),
        response(gitlab_branch()),
        response(json!([gitlab_version()])),
        response(gitlab_version_response(json!([gitlab_file("src/main.rs", true, false)]))),
        response(gitlab_merge("1", HEAD, HEAD)),
        response(gitlab_branch()),
        response(json!([gitlab_version()])),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    let ReviewCaptureOutcome::Captured(capture) = outcome else {
        panic!("the bound GitLab diff base must capture");
    };
    assert_eq!(capture.comparison_candidate.source, ReviewComparisonBaseSource::GitlabDiffRefs);
    assert_eq!(capture.files[0].coverage, ReviewPatchCoverage::ProviderCollapsed);
    transport.assert_consumed();

    let mismatch_transport =
        ScriptedTransport::new(vec![response(gitlab_merge("1", HEAD, MOVED_HEAD))]);
    let mismatch_adapter =
        GitlabAdapter::new(client(scope.clone(), mismatch_transport.clone())).unwrap();
    assert!(
        mismatch_adapter
            .capture_review_inventory_with_local(&repository(&scope), 7, false)
            .await
            .is_err()
    );
    mismatch_transport.assert_consumed();
}

#[tokio::test]
async fn gitlab_rejects_target_tip_movement_after_the_selected_version_is_collected() {
    let scope = gitlab_scope();
    let moved_target = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    let transport = ScriptedTransport::new(vec![
        response(gitlab_merge("1", HEAD, HEAD)),
        response(gitlab_branch()),
        response(json!([gitlab_version()])),
        response(gitlab_version_response(json!([gitlab_file("src/main.rs", false, false)]))),
        response(gitlab_merge("1", HEAD, HEAD)),
        response(gitlab_branch_at(moved_target)),
        response(json!([gitlab_version()])),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    assert!(matches!(
        outcome,
        ReviewCaptureOutcome::Refused(ReviewCaptureRefusal::ChangedDuringCapture { .. })
    ));
    transport.assert_consumed();
}

#[tokio::test]
async fn gitlab_refuses_a_selected_version_marked_overflow() {
    let scope = gitlab_scope();
    let mut overflow_version =
        gitlab_version_response(json!([gitlab_file("src/main.rs", false, false)]));
    overflow_version["overflow"] = Value::Bool(true);
    let transport = ScriptedTransport::new(vec![
        response(gitlab_merge("1", HEAD, HEAD)),
        response(gitlab_branch()),
        response(json!([gitlab_version()])),
        response(overflow_version),
        response(gitlab_merge("1", HEAD, HEAD)),
        response(gitlab_branch()),
        response(json!([gitlab_version()])),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.capture_review_inventory_with_local(&repository(&scope), 7, false).await.unwrap();
    let ReviewCaptureOutcome::Captured(capture) = outcome else {
        panic!("fenced truncation expected")
    };
    assert_eq!(
        capture.inventory_completeness,
        ReviewInventoryCompleteness::Truncated(ReviewInventoryTruncation::ProviderTruncated)
    );
    assert_eq!(capture.before, capture.after);
    transport.assert_consumed();
}
