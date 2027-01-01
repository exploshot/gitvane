use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{Adapter, ReviewSubmission, submit_review};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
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

pub(crate) fn response(value: Value) -> TransportResult {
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
        Adapter, ProviderCommentWrite, ReviewPresence, ReviewSubmission, reconcile_review,
        submit_review, write_review_comment,
    };
    use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
    use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
    use providers::contract::identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    };
    use providers::transport::origin::InstanceOrigin;
    use providers::transport::pagination::PageCursor;
    use providers::transport::{
        ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    };
    use reqwest::header::{DATE, HeaderMap, HeaderValue};
    use reqwest::{Method, Request, StatusCode};
    use serde_json::{Value, json};
    use shared_types::provider::{
        ProviderCommentKind, ProviderDeleteCommentRequest, ProviderEditCommentRequest,
        ProviderReplyRequest, ProviderRepository, ProviderResolveThreadRequest,
        ProviderStartPendingRequest,
    };

    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER_HEAD: &str = "dddddddddddddddddddddddddddddddddddddddd";
    const DISPLACED_HEAD: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const CREATED: &str = "2026-09-06T12:00:00Z";
    const CREATED_EPOCH_SECONDS: i64 = 1_788_696_000;
    const EARLIER_STARTED_AT: i64 = CREATED_EPOCH_SECONDS - 1;
    const SAME_SECOND_FRACTION: &str = "2026-09-06T12:00:00.500Z";
    const SERVER_DATE: &str = "Sun, 06 Sep 2026 12:00:30 GMT";
    const USER_PATH: &str = "/api/v4/user";
    const DISCUSSIONS_PATH: &str = "/api/v4/projects/42/merge_requests/7/discussions";
    const MERGE_REQUEST_PATH: &str = "/api/v4/projects/42/merge_requests/7";
    const BRANCH_PATH: &str = "/api/v4/projects/42/repository/branches/topic";
    const DRAFT_NOTES_PATH: &str = "/api/v4/projects/42/merge_requests/7/draft_notes";
    const SOURCE_BRANCH: &str = "topic";
    const TARGET_PROJECT_ID: u64 = 42;
    const BEFORE_RECONCILE_WINDOW: &str = "2026-09-06T11:00:00Z";
    const ACCOUNT: &str = "1";
    const USERNAME: &str = "reviewer";
    const STRANGER: &str = "stranger";
    const INLINE_BODY: &str = "inline";
    const SUMMARY_BODY: &str = "summary";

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
            ProviderKind::Forgejo => ("https://codeberg.org/api/v1", "https://codeberg.org"),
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
    async fn a_forgejo_draft_stays_local_until_one_submit_sends_all_of_it() {
        let repository = || {
            response(json!({"id": TARGET_PROJECT_ID, "full_name": "group/project", "fork": false,
                "html_url": "https://codeberg.org/group/project"}))
        };
        let branch = |name: &str, head: &str| {
            json!({"repo": {"id": TARGET_PROJECT_ID, "full_name": "group/project"},
                "ref": name, "sha": head})
        };
        let before_send = |reviews: Value| {
            let pull = response(json!({"id": 900, "number": 7, "title": "Review", "body": "",
                "state": "open", "user": {"login": "author"},
                "head": branch(SOURCE_BRANCH, HEAD), "base": branch("main", BASE),
                "html_url": "https://codeberg.org/group/project/pulls/7",
                "created_at": CREATED, "updated_at": CREATED}));
            vec![repository(), pull, repository(), response(reviews)]
        };
        let review = |state: &str| {
            json!({"id": 5, "user": {"id": 1, "login": USERNAME}, "state": state,
                "body": SUMMARY_BODY, "commit_id": HEAD})
        };
        let draft = || {
            let mut draft = submission(ReviewVerdict::ChangesRequested, SUMMARY_BODY, INLINE_BODY);
            let first = draft.comments[0].clone();
            draft.comments.push(DraftComment { side: DiffSide::Original, ..first });
            draft
        };

        let unsent = fixture(ProviderKind::Forgejo, Vec::new());
        let start = ProviderCommentWrite::StartPending(ProviderStartPendingRequest {
            repository: unsent.repository.clone(),
            number: 7,
            expected_head: HEAD.into(),
            body: Some(SUMMARY_BODY.into()),
        });
        assert!(write_review_comment(&unsent.adapter, true, start).await.is_err());
        assert!(unsent.transport.requests.lock().unwrap().is_empty());

        let mut replies = before_send(json!([]));
        replies.push(response(review("REQUEST_CHANGES")));
        let sent = fixture(ProviderKind::Forgejo, replies);
        let receipt = submit_review(&sent.adapter, true, &sent.repository, draft()).await.unwrap();
        assert!(receipt.confirmed);
        let body: Value = {
            let requests = sent.transport.requests.lock().unwrap();
            let writes: Vec<_> =
                requests.iter().filter(|request| request.method() != Method::GET).collect();
            assert_eq!(writes.len(), 1);
            serde_json::from_slice(writes[0].body().unwrap().as_bytes().unwrap()).unwrap()
        };
        assert_eq!(body["event"], "REQUEST_CHANGES");
        assert_eq!(body["body"], SUMMARY_BODY);
        assert_eq!(body["comments"].as_array().unwrap().len(), 2);

        let held = fixture(ProviderKind::Forgejo, before_send(json!([review("PENDING")])));
        assert!(submit_review(&held.adapter, true, &held.repository, draft()).await.is_err());
        let requests = held.transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(requests.iter().all(|request| request.method() == Method::GET));
    }

    #[tokio::test]
    async fn gitlab_comments_carry_controls_and_write_to_their_discussion() {
        let note = |id: u64, author: u64| {
            json!({"id": id, "author": {"id": author, "username": USERNAME}, "body": INLINE_BODY,
                "created_at": CREATED, "resolvable": true, "resolved": true})
        };
        let discussion = json!({"id": "d1", "notes": [note(1, 1), note(2, 9)]});
        let gitlab = fixture(
            ProviderKind::GitLab,
            vec![
                response(json!([discussion.clone()])),
                merge_request(HEAD, TARGET_PROJECT_ID),
                response(note(3, 1)),
                response(discussion),
                response(note(1, 1)),
                response(Value::Null),
            ],
        );
        let identity = RepositoryIdentity::new(
            gitlab.adapter.scope().clone(),
            RemoteRepositoryId::from_number(TARGET_PROJECT_ID),
            RepositoryLocator::parse("group/project").unwrap(),
        );
        let page = gitlab.adapter.comments(&identity, 7, PageCursor::First).await.unwrap();
        let grants: Vec<_> = page
            .items
            .iter()
            .map(|item| item.permissions.as_ref().map(|permissions| permissions.delete))
            .collect();
        assert_eq!(grants, [Some(true), Some(false)]);
        assert!(page.items.iter().all(|item| item.viewer_can_resolve == Some(true)));

        let repository = || gitlab.repository.clone();
        let comment = || (ProviderCommentKind::ReviewThreadComment, "1".to_owned());
        let writes = [
            ProviderCommentWrite::Reply(ProviderReplyRequest {
                repository: repository(),
                number: 7,
                thread_id: "d1".into(),
                root_comment_id: "1".into(),
                body: INLINE_BODY.into(),
                expected_head: HEAD.into(),
            }),
            ProviderCommentWrite::Resolve(ProviderResolveThreadRequest {
                repository: repository(),
                number: 7,
                thread_id: "d1".into(),
                resolved: true,
            }),
            ProviderCommentWrite::Edit(ProviderEditCommentRequest {
                repository: repository(),
                number: 7,
                kind: comment().0,
                comment_id: comment().1,
                body: INLINE_BODY.into(),
            }),
            ProviderCommentWrite::Delete(ProviderDeleteCommentRequest {
                repository: repository(),
                number: 7,
                kind: comment().0,
                comment_id: comment().1,
            }),
        ];
        for write in writes {
            assert!(write_review_comment(&gitlab.adapter, true, write).await.unwrap().confirmed);
        }
        let quick = ProviderCommentWrite::Edit(ProviderEditCommentRequest {
            repository: repository(),
            number: 7,
            kind: comment().0,
            comment_id: comment().1,
            body: "/merge".into(),
        });
        assert!(write_review_comment(&gitlab.adapter, true, quick).await.is_err());
        let sent: Vec<_> = gitlab
            .transport
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.method() != Method::GET)
            .map(|request| (request.method().clone(), request.url().path().to_owned()))
            .collect();
        let under = |tail: &str| format!("{MERGE_REQUEST_PATH}/{tail}");
        assert_eq!(
            sent,
            [
                (Method::POST, under("discussions/d1/notes")),
                (Method::PUT, under("discussions/d1")),
                (Method::PUT, under("notes/1")),
                (Method::DELETE, under("notes/1")),
            ]
        );
    }
}
