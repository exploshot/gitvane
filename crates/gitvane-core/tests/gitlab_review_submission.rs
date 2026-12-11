use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{Adapter, ReviewSubmission, submit_review};
use gitvane_core::provider_commands::repository_identity;
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::capability::{Capability, UNSUPPORTED_CAPABILITY};
use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::provider::ProviderRepository;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MOVED_BASE: &str = "cccccccccccccccccccccccccccccccccccccccc";
const CREATED: &str = "2026-09-06T12:00:00Z";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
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

fn merge_request() -> Value {
    json!({
        "id": 900, "iid": 7, "title": "Review", "description": "body",
        "state": "opened", "draft": false, "author": {"username": "author"},
        "source_project_id": 42, "target_project_id": 42,
        "source_branch": "topic", "target_branch": "main", "sha": HEAD,
        "diff_refs": {"head_sha": HEAD, "base_sha": BASE, "start_sha": BASE},
        "web_url": "https://gitlab.com/group/project/-/merge_requests/7",
        "created_at": CREATED, "updated_at": CREATED
    })
}

fn changed_file(new_path: &str, old_path: &str) -> Value {
    json!({
        "new_path": new_path, "old_path": old_path,
        "new_file": false, "renamed_file": new_path != old_path,
        "deleted_file": false, "diff": "@@ -7 +7 @@\n-old\n+new\n"
    })
}

fn fixture(replies: Vec<TransportResult>) -> (Adapter, ProviderRepository, Arc<ScriptedTransport>) {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(VecDeque::from(replies)),
        requests: Mutex::new(Vec::new()),
    });
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
        InstanceOrigin::parse("https://gitlab.com").unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitLab),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    let adapter = Adapter::for_kind(
        ProviderKind::GitLab,
        ApiClient::new(credential, transport.clone(), SpendCaller::ManualRefresh).unwrap(),
    )
    .unwrap();
    let repository = ProviderRepository {
        connection_id: scope.id().to_string(),
        remote_id: "42".into(),
        full_path: "group/project".into(),
        web_url: "https://gitlab.com/group/project".into(),
        can_write: true,
    };
    (adapter, repository, transport)
}

fn submission(path: &str) -> ReviewSubmission {
    ReviewSubmission {
        number: 7,
        expected_head: HEAD.into(),
        expected_base: Some(BASE.into()),
        verdict: ReviewVerdict::Commented,
        body: String::new(),
        comments: vec![DraftComment {
            path: path.into(),
            side: DiffSide::Modified,
            start_line: None,
            line: 7,
            body: "inline".into(),
        }],
    }
}

fn source_branch(tip: &str) -> Value {
    json!({"name": "topic", "commit": {"id": tip}})
}

fn no_content() -> TransportResult {
    Ok(HttpResponse { status: StatusCode::NO_CONTENT, headers: HeaderMap::new(), body: Vec::new() })
}

fn accepted_sequence(path: &str, previous: &str) -> Vec<TransportResult> {
    vec![
        response(merge_request()),
        response(source_branch(HEAD)),
        response(json!([changed_file(path, previous)])),
        response(json!([])),
        response(json!({"id": 5})),
        response(merge_request()),
        response(source_branch(HEAD)),
        no_content(),
    ]
}

fn assert_nothing_written(requests: &[Request]) {
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|request| request.method() == reqwest::Method::GET));
}

#[tokio::test]
async fn gitlab_submission_publishes_the_saved_inline_comment_as_a_draft_note() -> Result<(), Error>
{
    let (adapter, repository, transport) = fixture(accepted_sequence("src/main.rs", "src/main.rs"));
    let result =
        submit_review(&adapter, true, &repository, submission("src/main.rs")).await.unwrap();
    assert!(result.confirmed);
    assert!(result.receipt_id.is_none());
    {
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 8);
        let submitted: Value =
            serde_json::from_slice(requests[4].body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(submitted["position"]["head_sha"], HEAD);
        assert_eq!(submitted["position"]["base_sha"], BASE);
        assert_eq!(submitted["position"]["new_line"], 7);
        assert!(requests[4].url().path().ends_with("/merge_requests/7/draft_notes"));
        assert!(requests[7].url().path().ends_with("/merge_requests/7/draft_notes/bulk_publish"));
        assert!(requests.iter().all(|request| !request.url().path().ends_with("/discussions")));
    }
    let (adapter, repository, transport) = fixture(vec![Ok(HttpResponse {
        status: StatusCode::NOT_FOUND,
        headers: HeaderMap::new(),
        body: Vec::new(),
    })]);
    let identity = repository_identity(adapter.scope(), &repository)?;
    assert!(
        matches!(adapter.review_decision(&identity, 7).await, Err(Error::Provider { provider, detail })
        if provider == Capability::Approvals.label() && detail == UNSUPPORTED_CAPABILITY)
    );
    assert!(matches!(transport.requests.lock(), Ok(requests)
        if requests.len() == 1 && requests[0].url().path().ends_with("/merge_requests/7/approvals")));
    Ok(())
}

#[tokio::test]
async fn gitlab_submission_rejects_a_changed_diff_base_before_posting() {
    let mut moved = merge_request();
    moved["diff_refs"]["base_sha"] = json!(MOVED_BASE);
    let (adapter, repository, transport) =
        fixture(vec![response(moved), response(source_branch(HEAD))]);
    let error = submit_review(&adapter, true, &repository, submission("src/main.rs"))
        .await
        .expect_err("changed saved base rejected");
    assert!(error.to_string().contains("review diff base changed"));
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_nothing_written(&requests);
}

#[tokio::test]
async fn gitlab_submission_refuses_a_stale_head_by_the_branch_tip_before_posting() {
    let (adapter, repository, transport) =
        fixture(vec![response(merge_request()), response(source_branch(MOVED_BASE))]);
    let error = submit_review(&adapter, true, &repository, submission("src/main.rs"))
        .await
        .expect_err("stale head rejected");
    assert!(error.to_string().contains("review head changed"));
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_nothing_written(&requests);
}

#[tokio::test]
async fn gitlab_submission_waits_for_diff_refs_to_catch_up_with_the_pushed_tip() {
    let mut lagging = merge_request();
    lagging["diff_refs"]["head_sha"] = json!(MOVED_BASE);
    let (adapter, repository, transport) =
        fixture(vec![response(lagging), response(source_branch(HEAD))]);
    let error = submit_review(&adapter, true, &repository, submission("src/main.rs"))
        .await
        .expect_err("lagging diff refs rejected");
    assert!(error.to_string().contains("not refreshed"));
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_nothing_written(&requests);
}

#[tokio::test]
async fn gitlab_submission_preserves_the_previous_path_of_a_renamed_file() {
    let (adapter, repository, transport) = fixture(accepted_sequence("src/new.rs", "src/old.rs"));
    let result = submit_review(&adapter, true, &repository, submission("src/new.rs"))
        .await
        .expect("renamed inline review submitted");
    assert!(result.confirmed);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 8);
    let submitted: Value =
        serde_json::from_slice(requests[4].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(submitted["position"]["new_path"], "src/new.rs");
    assert_eq!(submitted["position"]["old_path"], "src/old.rs");
}

mod reconcile_tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use gitvane_core::provider_adapter::{
        Adapter, ReviewPresence, ReviewSubmission, reconcile_review, server_clock_seconds,
    };
    use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
    use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
    use providers::contract::identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
    };
    use providers::transport::origin::InstanceOrigin;
    use providers::transport::{
        ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    };
    use reqwest::header::{DATE, HeaderMap, HeaderValue};
    use reqwest::{Method, Request, StatusCode};
    use serde_json::{Value, json};
    use shared_errors::Error;
    use shared_types::provider::ProviderRepository;

    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER_HEAD: &str = "dddddddddddddddddddddddddddddddddddddddd";
    const DISPLACED_HEAD: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const CREATED: &str = "2026-09-06T12:00:00Z";
    const CREATED_EPOCH_SECONDS: i64 = 1_788_696_000;
    const EARLIER_STARTED_AT: i64 = CREATED_EPOCH_SECONDS - 1;
    const SAME_SECOND_FRACTION: &str = "2026-09-06T12:00:00.500Z";
    const AFTER_START: &str = "2026-09-06T12:00:01Z";
    const SERVER_CLOCK_LEAD_SECONDS: i64 = 30;
    const SERVER_DATE: &str = "Sun, 06 Sep 2026 12:00:30 GMT";
    const PRE_EPOCH_DATE: &str = "Wed, 31 Dec 1969 23:59:59 GMT";
    const MALFORMED_DATE: &str = "yesterday around noon";
    const OVERSIZED_DATE_BYTES: usize = 129;
    const WITHIN_MARGIN_SECONDS: i64 = 5;
    const USER_PATH: &str = "/api/v4/user";
    const DISCUSSIONS_PATH: &str = "/api/v4/projects/42/merge_requests/7/discussions";
    const MERGE_REQUEST_PATH: &str = "/api/v4/projects/42/merge_requests/7";
    const BRANCH_PATH: &str = "/api/v4/projects/42/repository/branches/topic";
    const APPROVALS_PATH: &str = "/api/v4/projects/42/merge_requests/7/approvals";
    const DRAFT_NOTES_PATH: &str = "/api/v4/projects/42/merge_requests/7/draft_notes";
    const SOURCE_BRANCH: &str = "topic";
    const FORK_PROJECT_ID: u64 = 43;
    const TARGET_PROJECT_ID: u64 = 42;
    const BEFORE_RECONCILE_WINDOW: &str = "2026-09-06T11:00:00Z";
    const ACCOUNT: &str = "1";
    const USERNAME: &str = "reviewer";
    const STRANGER: &str = "stranger";
    const INLINE_BODY: &str = "inline";
    const SUMMARY_BODY: &str = "summary";
    const QUICK_ACTION_LINE: &str = "/label ~needs-work";

    struct ScriptedTransport {
        replies: Mutex<VecDeque<TransportResult>>,
        requests: Mutex<Vec<Request>>,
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

    fn response_dated(value: Value, date: &'static str) -> TransportResult {
        let mut headers = HeaderMap::new();
        headers.insert(DATE, HeaderValue::from_static(date));
        Ok(HttpResponse {
            status: StatusCode::OK,
            headers,
            body: serde_json::to_vec(&value).unwrap(),
        })
    }

    fn not_found() -> TransportResult {
        Ok(HttpResponse {
            status: StatusCode::NOT_FOUND,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&json!({})).unwrap(),
        })
    }

    struct Fixture {
        adapter: Adapter,
        repository: ProviderRepository,
        transport: Arc<ScriptedTransport>,
    }

    fn fixture(kind: ProviderKind, replies: Vec<TransportResult>) -> Fixture {
        let transport = Arc::new(ScriptedTransport {
            replies: Mutex::new(VecDeque::from(replies)),
            requests: Mutex::new(Vec::new()),
        });
        let (api, web) = match kind {
            ProviderKind::GitLab => ("https://gitlab.com/api/v4", "https://gitlab.com"),
            ProviderKind::GitHub => ("https://api.github.com", "https://github.com"),
        };
        let instance = ProviderInstance::new(
            kind,
            Deployment::Cloud,
            InstanceOrigin::parse(api).unwrap(),
            InstanceOrigin::parse(web).unwrap(),
        );
        let scope = AccountScope::new(instance, AccountId::new(ACCOUNT).unwrap());
        let credential = BoundCredential::new(
            scope.clone(),
            scope.instance().origin().clone(),
            AuthScheme::default_for(kind),
            ApiToken::new("fixture-token").unwrap(),
        )
        .unwrap();
        let adapter = Adapter::for_kind(
            kind,
            ApiClient::new(credential, transport.clone(), SpendCaller::ManualRefresh).unwrap(),
        )
        .unwrap();
        let repository = ProviderRepository {
            connection_id: scope.id().to_string(),
            remote_id: TARGET_PROJECT_ID.to_string(),
            full_path: "group/project".into(),
            web_url: format!("{web}/group/project"),
            can_write: true,
        };
        Fixture { adapter, repository, transport }
    }

    fn user() -> TransportResult {
        response_dated(json!({"id": 1, "username": USERNAME}), SERVER_DATE)
    }

    fn merge_request(head: &str, source_project_id: u64) -> TransportResult {
        merge_request_refs(head, head, source_project_id)
    }

    fn merge_request_refs(head: &str, refs_head: &str, source_project_id: u64) -> TransportResult {
        response(json!({"id": 900, "iid": 7, "title": "Review", "description": "body",
            "state": "opened", "draft": false, "author": {"username": "author"},
            "source_project_id": source_project_id, "target_project_id": TARGET_PROJECT_ID,
            "source_branch": SOURCE_BRANCH, "target_branch": "main", "sha": head,
            "diff_refs": {"head_sha": refs_head, "base_sha": BASE, "start_sha": BASE},
            "web_url": "https://gitlab.com/group/project/-/merge_requests/7",
            "created_at": CREATED, "updated_at": CREATED}))
    }

    fn source_branch(head: &str) -> TransportResult {
        response(json!({"name": SOURCE_BRANCH, "commit": {"id": head}}))
    }

    fn after_discussions(head: &str) -> Vec<TransportResult> {
        vec![merge_request(head, TARGET_PROJECT_ID), source_branch(head)]
    }

    fn scripted(notes: Vec<Value>, head: &str, tail: Vec<TransportResult>) -> Vec<TransportResult> {
        let mut replies = vec![user(), response(Value::Array(notes))];
        replies.extend(after_discussions(head));
        replies.extend(tail);
        replies
    }

    fn inline_note(author: &str, body: &str, created_at: &str, head: &str) -> Value {
        json!({"id": "inline-discussion", "notes": [{"id": 1,
            "author": {"username": author}, "body": body, "created_at": created_at,
            "resolvable": true, "resolved": false,
            "position": {"position_type": "text", "head_sha": head, "base_sha": BASE,
                "start_sha": BASE, "new_path": "src/main.rs", "old_path": "src/main.rs",
                "new_line": 7}}]})
    }

    fn summary_note(author: &str, body: &str) -> Value {
        json!({"id": "summary-discussion", "notes": [{"id": 2,
            "author": {"username": author}, "body": body, "created_at": CREATED,
            "resolvable": false, "resolved": false}]})
    }

    fn approvals(approved: bool) -> TransportResult {
        approval_at(approved.then_some(AFTER_START))
    }

    fn approval_at(approved_at: Option<&str>) -> TransportResult {
        let approved_by = match approved_at {
            Some(approved_at) => {
                json!([{"user": {"id": 1, "username": USERNAME}, "approved_at": approved_at}])
            }
            None => json!([]),
        };
        response(json!({"approved": approved_at.is_some(), "approved_by": approved_by}))
    }

    fn pending_drafts(count: usize) -> TransportResult {
        let notes: Vec<Value> = (0..count).map(|index| json!({"id": 30 + index})).collect();
        response(Value::Array(notes))
    }

    fn submission(verdict: ReviewVerdict, body: &str, comment_body: &str) -> ReviewSubmission {
        ReviewSubmission {
            number: 7,
            expected_head: HEAD.into(),
            expected_base: Some(BASE.into()),
            verdict,
            body: body.into(),
            comments: vec![DraftComment {
                path: "src/main.rs".into(),
                side: DiffSide::Modified,
                start_line: None,
                line: 7,
                body: comment_body.into(),
            }],
        }
    }

    fn requested_paths(fixture: &Fixture) -> Vec<String> {
        let requests = fixture.transport.requests.lock().unwrap();
        requests.iter().map(|request| request.url().path().to_owned()).collect()
    }

    fn assert_requested(fixture: &Fixture, expected: &[&str]) {
        assert!(!expected.is_empty());
        let requests = fixture.transport.requests.lock().unwrap();
        assert!(!requests.is_empty());
        assert!(requests.iter().all(|request| request.method() == Method::GET));
        let paths: Vec<_> =
            requests.iter().map(|request| request.url().path().to_owned()).collect();
        assert_eq!(paths, expected);
    }

    async fn reconcile(
        fixture: &Fixture,
        submission: ReviewSubmission,
        started_at: Option<i64>,
    ) -> ReviewPresence {
        reconcile_review(&fixture.adapter, true, &fixture.repository, submission, started_at)
            .await
            .unwrap()
    }

    fn remaining_replies(fixture: &Fixture) -> usize {
        fixture.transport.replies.lock().unwrap().len()
    }

    #[tokio::test]
    async fn every_note_found_after_the_start_is_posted_and_never_lists_drafts() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(
                vec![
                    inline_note(USERNAME, INLINE_BODY, CREATED, HEAD),
                    summary_note(USERNAME, SUMMARY_BODY),
                ],
                HEAD,
                Vec::new(),
            ),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Posted { expected: 2 });
        assert_eq!(remaining_replies(&fixture), 0);
        assert_requested(&fixture, &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH]);
    }

    #[tokio::test]
    async fn an_approval_by_this_account_counts_toward_the_expected_total() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(
                vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)],
                HEAD,
                vec![approvals(true)],
            ),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Approved, "", INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Posted { expected: 2 });
        assert_eq!(remaining_replies(&fixture), 0);
        assert_requested(
            &fixture,
            &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH, APPROVALS_PATH],
        );
    }

    #[tokio::test]
    async fn approval_only_submission_does_not_count_an_earlier_approval() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(
                Vec::new(),
                HEAD,
                vec![approval_at(Some(BEFORE_RECONCILE_WINDOW)), pending_drafts(0)],
            ),
        );
        let mut review = submission(ReviewVerdict::Approved, "", "");
        review.comments.clear();
        let presence = reconcile(&fixture, review, Some(CREATED_EPOCH_SECONDS)).await;
        assert_eq!(presence, ReviewPresence::NotPosted { expected: 1 });
        assert_eq!(remaining_replies(&fixture), 0);
        assert_requested(
            &fixture,
            &[
                USER_PATH,
                DISCUSSIONS_PATH,
                MERGE_REQUEST_PATH,
                BRANCH_PATH,
                APPROVALS_PATH,
                DRAFT_NOTES_PATH,
            ],
        );
    }

    #[tokio::test]
    async fn approval_without_a_timestamp_is_undetermined() {
        let old_shape = response(
            json!({"approved": true, "approved_by": [{"user": {"id": 1, "username": USERNAME}}]}),
        );
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(Vec::new(), HEAD, vec![old_shape, pending_drafts(0)]),
        );
        let mut review = submission(ReviewVerdict::Approved, "", "");
        review.comments.clear();
        let presence = reconcile(&fixture, review, Some(EARLIER_STARTED_AT)).await;
        assert_eq!(presence, ReviewPresence::Undetermined { expected: 1 });
        assert_eq!(remaining_replies(&fixture), 0);
    }

    #[tokio::test]
    async fn nothing_found_and_no_pending_drafts_is_not_posted() {
        let fixture =
            fixture(ProviderKind::GitLab, scripted(Vec::new(), HEAD, vec![pending_drafts(0)]));
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::NotPosted { expected: 2 });
        assert_eq!(remaining_replies(&fixture), 0);
        assert_requested(
            &fixture,
            &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH, DRAFT_NOTES_PATH],
        );
    }

    #[tokio::test]
    async fn some_notes_found_and_no_pending_drafts_is_partial() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(
                vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)],
                HEAD,
                vec![pending_drafts(0)],
            ),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Partial { posted: 1, expected: 2 });
        assert_eq!(remaining_replies(&fixture), 0);
    }

    #[tokio::test]
    async fn unpublished_draft_notes_are_staged_even_when_some_notes_are_posted() {
        let staged_counts = [1usize, 3];
        let mut observed = 0usize;
        for staged in staged_counts {
            let fixture = fixture(
                ProviderKind::GitLab,
                scripted(
                    vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)],
                    HEAD,
                    vec![pending_drafts(staged)],
                ),
            );
            let presence = reconcile(
                &fixture,
                submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
                Some(EARLIER_STARTED_AT),
            )
            .await;
            assert_eq!(presence, ReviewPresence::Staged { staged, expected: 2 });
            assert_requested(
                &fixture,
                &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH, DRAFT_NOTES_PATH],
            );
            observed += 1;
        }
        assert_eq!(observed, staged_counts.len());
    }

    #[tokio::test]
    async fn an_unknown_submission_start_is_undetermined_without_any_request() {
        let fixture = fixture(ProviderKind::GitLab, Vec::new());
        let presence =
            reconcile(&fixture, submission(ReviewVerdict::Commented, "", INLINE_BODY), None).await;
        assert_eq!(presence, ReviewPresence::Undetermined { expected: 1 });
        assert!(requested_paths(&fixture).is_empty());
    }

    #[tokio::test]
    async fn github_cannot_be_reconciled_and_makes_no_request() {
        let fixture = fixture(ProviderKind::GitHub, Vec::new());
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Approved, SUMMARY_BODY, INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Undetermined { expected: 3 });
        assert!(requested_paths(&fixture).is_empty());
    }

    #[tokio::test]
    async fn a_read_only_connection_is_refused_before_any_request() {
        let fixture = fixture(ProviderKind::GitLab, Vec::new());
        let refused = reconcile_review(
            &fixture.adapter,
            false,
            &fixture.repository,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert!(refused.is_err(), "{refused:?}");
        assert!(requested_paths(&fixture).is_empty());
    }

    #[tokio::test]
    async fn notes_from_other_authors_earlier_submissions_or_other_heads_never_match() {
        let impostors = [
            inline_note(STRANGER, INLINE_BODY, CREATED, HEAD),
            inline_note(USERNAME, INLINE_BODY, BEFORE_RECONCILE_WINDOW, HEAD),
            inline_note(USERNAME, INLINE_BODY, CREATED, OTHER_HEAD),
            inline_note(USERNAME, "different", CREATED, HEAD),
        ];
        let mut checked = 0usize;
        for impostor in impostors {
            let fixture = fixture(
                ProviderKind::GitLab,
                scripted(vec![impostor], HEAD, vec![pending_drafts(0)]),
            );
            let presence = reconcile(
                &fixture,
                submission(ReviewVerdict::Commented, "", INLINE_BODY),
                Some(EARLIER_STARTED_AT),
            )
            .await;
            assert_eq!(presence, ReviewPresence::NotPosted { expected: 1 });
            checked += 1;
        }
        assert_eq!(checked, 4);
    }

    #[tokio::test]
    async fn a_summary_note_never_satisfies_an_inline_comment_with_the_same_text() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(vec![summary_note(USERNAME, INLINE_BODY)], HEAD, vec![pending_drafts(0)]),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::NotPosted { expected: 1 });
    }

    #[tokio::test]
    async fn quick_action_lines_stripped_by_gitlab_still_match_the_submitted_body() {
        let submitted = format!("{INLINE_BODY}\n{QUICK_ACTION_LINE}");
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)], HEAD, Vec::new()),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", &submitted),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
    }

    #[tokio::test]
    async fn a_quick_action_only_body_is_not_expected_because_gitlab_creates_no_note() {
        let fixture = fixture(ProviderKind::GitLab, Vec::new());
        let only_action =
            submission(ReviewVerdict::Commented, QUICK_ACTION_LINE, QUICK_ACTION_LINE);
        assert_eq!(only_action.expected_notes(ProviderKind::GitLab), 0);
        assert_eq!(only_action.expected_notes(ProviderKind::GitHub), 2);
        let presence = reconcile(&fixture, only_action, Some(EARLIER_STARTED_AT)).await;
        assert_eq!(presence, ReviewPresence::Undetermined { expected: 0 });
        assert!(requested_paths(&fixture).is_empty());
    }

    #[tokio::test]
    async fn a_push_after_a_partial_submit_leaves_the_rewritten_note_matched_not_duplicated() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(
                vec![inline_note(USERNAME, INLINE_BODY, CREATED, OTHER_HEAD)],
                OTHER_HEAD,
                Vec::new(),
            ),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
        assert_requested(&fixture, &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH]);
    }

    #[tokio::test]
    async fn an_unmatched_note_after_a_push_is_undetermined_never_not_posted() {
        let mut observed = 0usize;
        for notes in [Vec::new(), vec![inline_note(USERNAME, INLINE_BODY, CREATED, DISPLACED_HEAD)]]
        {
            let fixture =
                fixture(ProviderKind::GitLab, scripted(notes, OTHER_HEAD, vec![pending_drafts(0)]));
            let presence = reconcile(
                &fixture,
                submission(ReviewVerdict::Commented, "", INLINE_BODY),
                Some(EARLIER_STARTED_AT),
            )
            .await;
            assert_eq!(presence, ReviewPresence::Undetermined { expected: 1 });
            assert_requested(
                &fixture,
                &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH, DRAFT_NOTES_PATH],
            );
            observed += 1;
        }
        assert_eq!(observed, 2);
    }

    #[tokio::test]
    async fn a_fork_merge_request_reads_its_own_sha_instead_of_a_source_branch() {
        let fixture = fixture(
            ProviderKind::GitLab,
            vec![
                user(),
                response(json!([inline_note(USERNAME, INLINE_BODY, CREATED, OTHER_HEAD)])),
                merge_request(OTHER_HEAD, FORK_PROJECT_ID),
            ],
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
        assert_requested(&fixture, &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH]);
    }

    #[tokio::test]
    async fn reconciling_compares_the_recorded_server_start_without_reading_any_provider_clock() {
        let undated_user = response(json!({"id": 1, "username": USERNAME}));
        let fixture = fixture(
            ProviderKind::GitLab,
            vec![
                undated_user,
                response(json!([inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)])),
                merge_request(HEAD, TARGET_PROJECT_ID),
                source_branch(HEAD),
            ],
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
        assert_requested(&fixture, &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH]);
    }

    #[tokio::test]
    async fn a_matching_note_in_the_start_second_remains_undetermined() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(
                vec![inline_note(USERNAME, INLINE_BODY, SAME_SECOND_FRACTION, HEAD)],
                HEAD,
                vec![pending_drafts(0)],
            ),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(CREATED_EPOCH_SECONDS),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Undetermined { expected: 1 });
        assert_requested(
            &fixture,
            &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH, DRAFT_NOTES_PATH],
        );
    }

    #[tokio::test]
    async fn a_matching_note_in_the_next_second_is_posted() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(vec![inline_note(USERNAME, INLINE_BODY, AFTER_START, HEAD)], HEAD, Vec::new()),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(CREATED_EPOCH_SECONDS),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
        assert_requested(&fixture, &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH]);
    }

    #[tokio::test]
    async fn a_note_created_shortly_before_the_recorded_start_is_not_matched() {
        let fixture = fixture(
            ProviderKind::GitLab,
            scripted(
                vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)],
                HEAD,
                vec![pending_drafts(0)],
            ),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(CREATED_EPOCH_SECONDS + WITHIN_MARGIN_SECONDS),
        )
        .await;
        assert_eq!(presence, ReviewPresence::NotPosted { expected: 1 });
        assert_requested(
            &fixture,
            &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH, DRAFT_NOTES_PATH],
        );
    }

    #[tokio::test]
    async fn a_rewrite_still_pending_on_the_provider_is_undetermined_never_not_posted() {
        let cases = [Vec::new(), vec![inline_note(USERNAME, INLINE_BODY, CREATED, DISPLACED_HEAD)]];
        let mut observed = 0usize;
        for notes in &cases {
            let replies = vec![
                user(),
                response(Value::Array(notes.clone())),
                merge_request_refs(HEAD, OTHER_HEAD, TARGET_PROJECT_ID),
                source_branch(HEAD),
                pending_drafts(0),
            ];
            let fixture = fixture(ProviderKind::GitLab, replies);
            let presence = reconcile(
                &fixture,
                submission(ReviewVerdict::Commented, "", INLINE_BODY),
                Some(EARLIER_STARTED_AT),
            )
            .await;
            assert_eq!(presence, ReviewPresence::Undetermined { expected: 1 });
            observed += 1;
        }
        assert_eq!(observed, cases.len());
    }

    #[tokio::test]
    async fn a_complete_match_wins_over_a_pending_rewrite() {
        let fixture = fixture(
            ProviderKind::GitLab,
            vec![
                user(),
                response(json!([inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)])),
                merge_request_refs(HEAD, OTHER_HEAD, TARGET_PROJECT_ID),
                source_branch(HEAD),
            ],
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(EARLIER_STARTED_AT),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
    }

    #[tokio::test]
    async fn the_submission_start_is_the_provider_date_header_in_unix_seconds() {
        let fixture = fixture(ProviderKind::GitLab, vec![user()]);
        let seconds = server_clock_seconds(&fixture.adapter).await.unwrap();
        assert_eq!(seconds, Some(CREATED_EPOCH_SECONDS + SERVER_CLOCK_LEAD_SECONDS));
        assert_requested(&fixture, &[USER_PATH]);
    }

    #[tokio::test]
    async fn a_provider_without_a_date_header_has_no_recorded_start() {
        let fixture =
            fixture(ProviderKind::GitLab, vec![response(json!({"id": 1, "username": USERNAME}))]);
        assert_eq!(server_clock_seconds(&fixture.adapter).await.unwrap(), None);
        assert_requested(&fixture, &[USER_PATH]);
    }

    #[tokio::test]
    async fn github_has_no_server_clock_and_makes_no_request() {
        let fixture = fixture(ProviderKind::GitHub, Vec::new());
        assert_eq!(server_clock_seconds(&fixture.adapter).await.unwrap(), None);
        assert!(requested_paths(&fixture).is_empty());
    }

    #[tokio::test]
    async fn a_malformed_oversized_non_ascii_or_pre_epoch_date_is_a_typed_validation_error() {
        let oversized = vec![b'a'; OVERSIZED_DATE_BYTES];
        let cases: Vec<Vec<u8>> = vec![
            MALFORMED_DATE.as_bytes().to_vec(),
            oversized,
            b"Sun, 06 Sep 2026 12:00:30 GMT \xff".to_vec(),
            PRE_EPOCH_DATE.as_bytes().to_vec(),
            Vec::new(),
        ];
        let cases_len = cases.len();
        let mut observed = 0usize;
        for raw in cases {
            let mut headers = HeaderMap::new();
            headers.insert(DATE, HeaderValue::from_bytes(&raw).unwrap());
            let reply = Ok(HttpResponse {
                status: StatusCode::OK,
                headers,
                body: serde_json::to_vec(&json!({"id": 1, "username": USERNAME})).unwrap(),
            });
            let fixture = fixture(ProviderKind::GitLab, vec![reply]);
            let error = server_clock_seconds(&fixture.adapter).await.unwrap_err();
            assert!(matches!(error, Error::Validation { .. }), "{raw:?}: {error:?}");
            observed += 1;
        }
        assert_eq!(observed, cases_len);
    }

    #[tokio::test]
    async fn unavailable_approvals_keep_staged_drafts_visible_and_otherwise_stay_undetermined() {
        let cases = [
            (2usize, ReviewPresence::Staged { staged: 2, expected: 2 }),
            (0, ReviewPresence::Undetermined { expected: 2 }),
        ];
        let mut observed = 0usize;
        for (staged, wanted) in cases {
            let fixture = fixture(
                ProviderKind::GitLab,
                scripted(
                    vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)],
                    HEAD,
                    vec![not_found(), pending_drafts(staged)],
                ),
            );
            let presence = reconcile(
                &fixture,
                submission(ReviewVerdict::Approved, "", INLINE_BODY),
                Some(EARLIER_STARTED_AT),
            )
            .await;
            assert_eq!(presence, wanted);
            assert_requested(
                &fixture,
                &[
                    USER_PATH,
                    DISCUSSIONS_PATH,
                    MERGE_REQUEST_PATH,
                    BRANCH_PATH,
                    APPROVALS_PATH,
                    DRAFT_NOTES_PATH,
                ],
            );
            observed += 1;
        }
        assert_eq!(observed, cases.len());
    }
}
