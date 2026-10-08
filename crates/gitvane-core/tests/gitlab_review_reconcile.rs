use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{Adapter, ReviewPresence, ReviewSubmission, reconcile_review};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_types::provider::ProviderRepository;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_HEAD: &str = "dddddddddddddddddddddddddddddddddddddddd";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CREATED: &str = "2026-09-06T12:00:00Z";
const CREATED_EPOCH_SECONDS: i64 = 1_788_696_000;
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
    let adapter =
        Adapter::for_kind(kind, ApiClient::new(credential, transport.clone()).unwrap()).unwrap();
    let repository = ProviderRepository {
        connection_id: scope.id().to_string(),
        remote_id: "42".into(),
        full_path: "group/project".into(),
        web_url: format!("{web}/group/project"),
        can_write: true,
    };
    Fixture { adapter, repository, transport }
}

fn user() -> TransportResult {
    response(json!({"id": 1, "username": USERNAME}))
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
    let approved_by =
        if approved { json!([{"user": {"id": 1, "username": USERNAME}}]) } else { json!([]) };
    response(json!({"approved": approved, "approved_by": approved_by}))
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
            line: 7,
            body: comment_body.into(),
        }],
    }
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

fn request_count(fixture: &Fixture) -> usize {
    fixture.transport.requests.lock().unwrap().len()
}

fn remaining_replies(fixture: &Fixture) -> usize {
    fixture.transport.replies.lock().unwrap().len()
}

#[tokio::test]
async fn every_note_found_after_the_start_is_posted_and_never_lists_drafts() {
    let fixture = fixture(
        ProviderKind::GitLab,
        vec![
            user(),
            response(json!([
                inline_note(USERNAME, INLINE_BODY, CREATED, HEAD),
                summary_note(USERNAME, SUMMARY_BODY),
            ])),
        ],
    );
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::Posted { expected: 2 });
    assert_eq!(remaining_replies(&fixture), 0);
    assert_eq!(request_count(&fixture), 2);
}

#[tokio::test]
async fn an_approval_by_this_account_counts_toward_the_expected_total() {
    let fixture = fixture(
        ProviderKind::GitLab,
        vec![
            user(),
            response(json!([inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)])),
            approvals(true),
        ],
    );
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Approved, "", INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::Posted { expected: 2 });
    assert_eq!(remaining_replies(&fixture), 0);
}

#[tokio::test]
async fn nothing_found_and_no_pending_drafts_is_not_posted() {
    let fixture =
        fixture(ProviderKind::GitLab, vec![user(), response(json!([])), pending_drafts(0)]);
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::NotPosted { expected: 2 });
    assert_eq!(remaining_replies(&fixture), 0);
}

#[tokio::test]
async fn some_notes_found_and_no_pending_drafts_is_partial() {
    let fixture = fixture(
        ProviderKind::GitLab,
        vec![
            user(),
            response(json!([inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)])),
            pending_drafts(0),
        ],
    );
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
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
            vec![
                user(),
                response(json!([inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)])),
                pending_drafts(staged),
            ],
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
            Some(CREATED_EPOCH_SECONDS),
        )
        .await;
        assert_eq!(presence, ReviewPresence::Staged { staged, expected: 2 });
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
    assert_eq!(request_count(&fixture), 0);
}

#[tokio::test]
async fn github_cannot_be_reconciled_and_makes_no_request() {
    let fixture = fixture(ProviderKind::GitHub, Vec::new());
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Approved, SUMMARY_BODY, INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::Undetermined { expected: 3 });
    assert_eq!(request_count(&fixture), 0);
}

#[tokio::test]
async fn a_read_only_connection_is_refused_before_any_request() {
    let fixture = fixture(ProviderKind::GitLab, Vec::new());
    let refused = reconcile_review(
        &fixture.adapter,
        false,
        &fixture.repository,
        submission(ReviewVerdict::Commented, "", INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(request_count(&fixture), 0);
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
            vec![user(), response(json!([impostor])), pending_drafts(0)],
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, "", INLINE_BODY),
            Some(CREATED_EPOCH_SECONDS),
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
        vec![user(), response(json!([summary_note(USERNAME, INLINE_BODY)])), pending_drafts(0)],
    );
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Commented, "", INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::NotPosted { expected: 1 });
}

#[tokio::test]
async fn quick_action_lines_stripped_by_gitlab_still_match_the_submitted_body() {
    let submitted = format!("{INLINE_BODY}\n{QUICK_ACTION_LINE}");
    let fixture = fixture(
        ProviderKind::GitLab,
        vec![user(), response(json!([inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)]))],
    );
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Commented, "", &submitted),
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
}

#[tokio::test]
async fn a_quick_action_only_body_is_not_expected_because_gitlab_creates_no_note() {
    let fixture = fixture(ProviderKind::GitLab, Vec::new());
    let only_action = submission(ReviewVerdict::Commented, QUICK_ACTION_LINE, QUICK_ACTION_LINE);
    assert_eq!(only_action.expected_notes(ProviderKind::GitLab), 0);
    assert_eq!(only_action.expected_notes(ProviderKind::GitHub), 2);
    let presence = reconcile(&fixture, only_action, Some(CREATED_EPOCH_SECONDS)).await;
    assert_eq!(presence, ReviewPresence::Undetermined { expected: 0 });
    assert_eq!(request_count(&fixture), 0);
}
