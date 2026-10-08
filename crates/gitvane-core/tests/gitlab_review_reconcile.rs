use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{Adapter, ReviewPresence, ReviewSubmission, reconcile_review};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::contract::time::{Clock, SleepFuture, Sleeper};
use providers::transport::jitter::Jitter;
use providers::transport::origin::InstanceOrigin;
use providers::transport::rate_limit::RateLimitLedger;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult,
};
use reqwest::header::{DATE, HeaderMap, HeaderValue};
use reqwest::{Method, Request, StatusCode};
use serde_json::{Value, json};
use shared_errors::Result;
use shared_types::provider::ProviderRepository;
use std::time::Duration;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_HEAD: &str = "dddddddddddddddddddddddddddddddddddddddd";
const DISPLACED_HEAD: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CREATED: &str = "2026-09-06T12:00:00Z";
const CREATED_EPOCH_SECONDS: i64 = 1_788_696_000;
const SERVER_CLOCK_LEAD_SECONDS: i64 = 30;
const SERVER_DATE: &str = "Sun, 06 Sep 2026 12:00:30 GMT";
const LOCAL_CLOCK_SKEW_SECONDS: i64 = 3600;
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

struct FixedClock(i64);

impl Clock for FixedClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0)
    }
}

struct StillSleeper;

impl Sleeper for StillSleeper {
    fn sleep(&self, _duration: Duration) -> SleepFuture<'_> {
        Box::pin(async {})
    }
}

struct ZeroJitter;

impl Jitter for ZeroJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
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
    fixture_with_local_clock(kind, replies, CREATED_EPOCH_SECONDS + SERVER_CLOCK_LEAD_SECONDS)
}

fn fixture_with_local_clock(
    kind: ProviderKind,
    replies: Vec<TransportResult>,
    local_clock_seconds: i64,
) -> Fixture {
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
    let client = ApiClient::new(credential, transport.clone()).unwrap().with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        Arc::new(FixedClock(local_clock_seconds)),
        Arc::new(StillSleeper),
        Arc::new(ZeroJitter),
    );
    let adapter = Adapter::for_kind(kind, client).unwrap();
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
    response(json!({"id": 900, "iid": 7, "title": "Review", "description": "body",
        "state": "opened", "draft": false, "author": {"username": "author"},
        "source_project_id": source_project_id, "target_project_id": TARGET_PROJECT_ID,
        "source_branch": SOURCE_BRANCH, "target_branch": "main", "sha": head,
        "diff_refs": {"head_sha": head, "base_sha": BASE, "start_sha": BASE},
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

fn requested_paths(fixture: &Fixture) -> Vec<String> {
    let requests = fixture.transport.requests.lock().unwrap();
    assert!(requests.iter().all(|request| request.method() == Method::GET));
    requests.iter().map(|request| request.url().path().to_owned()).collect()
}

fn assert_requested(fixture: &Fixture, expected: &[&str]) {
    assert!(!expected.is_empty());
    assert_eq!(requested_paths(fixture), expected);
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
        Some(CREATED_EPOCH_SECONDS),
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
        Some(CREATED_EPOCH_SECONDS),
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
async fn nothing_found_and_no_pending_drafts_is_not_posted() {
    let fixture =
        fixture(ProviderKind::GitLab, scripted(Vec::new(), HEAD, vec![pending_drafts(0)]));
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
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
            scripted(
                vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)],
                HEAD,
                vec![pending_drafts(staged)],
            ),
        );
        let presence = reconcile(
            &fixture,
            submission(ReviewVerdict::Commented, SUMMARY_BODY, INLINE_BODY),
            Some(CREATED_EPOCH_SECONDS),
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
        Some(CREATED_EPOCH_SECONDS),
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
        Some(CREATED_EPOCH_SECONDS),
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
        let fixture =
            fixture(ProviderKind::GitLab, scripted(vec![impostor], HEAD, vec![pending_drafts(0)]));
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
        scripted(vec![summary_note(USERNAME, INLINE_BODY)], HEAD, vec![pending_drafts(0)]),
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
        scripted(vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)], HEAD, Vec::new()),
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
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
    assert_requested(&fixture, &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH, BRANCH_PATH]);
}

#[tokio::test]
async fn an_unmatched_note_after_a_push_is_undetermined_never_not_posted() {
    let mut observed = 0usize;
    for notes in [Vec::new(), vec![inline_note(USERNAME, INLINE_BODY, CREATED, DISPLACED_HEAD)]] {
        let fixture =
            fixture(ProviderKind::GitLab, scripted(notes, OTHER_HEAD, vec![pending_drafts(0)]));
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
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
    assert_requested(&fixture, &[USER_PATH, DISCUSSIONS_PATH, MERGE_REQUEST_PATH]);
}

#[tokio::test]
async fn a_local_clock_ahead_of_the_provider_still_finds_the_posted_note() {
    let server_now = CREATED_EPOCH_SECONDS + SERVER_CLOCK_LEAD_SECONDS;
    let fixture = fixture_with_local_clock(
        ProviderKind::GitLab,
        scripted(vec![inline_note(USERNAME, INLINE_BODY, CREATED, HEAD)], HEAD, Vec::new()),
        server_now + LOCAL_CLOCK_SKEW_SECONDS,
    );
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Commented, "", INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS + LOCAL_CLOCK_SKEW_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::Posted { expected: 1 });
}

#[tokio::test]
async fn a_provider_without_a_date_header_is_undetermined_after_reading_only_the_user() {
    let fixture =
        fixture(ProviderKind::GitLab, vec![response(json!({"id": 1, "username": USERNAME}))]);
    let presence = reconcile(
        &fixture,
        submission(ReviewVerdict::Commented, "", INLINE_BODY),
        Some(CREATED_EPOCH_SECONDS),
    )
    .await;
    assert_eq!(presence, ReviewPresence::Undetermined { expected: 1 });
    assert_requested(&fixture, &[USER_PATH]);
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
            Some(CREATED_EPOCH_SECONDS),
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
