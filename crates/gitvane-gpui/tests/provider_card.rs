use gitvane_gpui::atoms::BadgeTone;
use gitvane_gpui::copy;
use gitvane_gpui::model::{CardView, IssuePill, PillCardBody, ProviderReference};
use shared_types::PrReviewDecision;
use shared_types::provider::{
    ProviderChangeRequest, ProviderIssue, ProviderKind, ProviderReferenceOutcome,
    ProviderRequestState,
};

const SAFE_URL: &str = "https://example.test/acme/widgets/issues/7";
const UNSAFE_URL: &str = "javascript:alert(1)";
const KEY: &str = "#7";
const MINIMUM_CASES: usize = 4;

fn issue(url: &str) -> ProviderReferenceOutcome {
    ProviderReferenceOutcome::Issue {
        issue: ProviderIssue {
            number: 7,
            id: "7".to_owned(),
            title: "Crash on open".to_owned(),
            author: "ada".to_owned(),
            state: ProviderRequestState::Open,
            assignee: None,
            assignees: vec!["ada".to_owned()],
            labels: vec!["bug".to_owned()],
            source: ProviderKind::GitHub,
            web_url: url.to_owned(),
            updated_at_millis: None,
            description: None,
            comment_count: None,
            details: None,
        },
    }
}

fn pull_request(draft: bool, decision: Option<PrReviewDecision>) -> ProviderReferenceOutcome {
    ProviderReferenceOutcome::PullRequest {
        request: ProviderChangeRequest {
            id: "9".to_owned(),
            number: 9,
            title: "Fix crash".to_owned(),
            draft,
            author: "ada".to_owned(),
            source_branch: "fix".to_owned(),
            head_oid: "a".repeat(40),
            web_url: SAFE_URL.to_owned(),
            ..crate::review_verdict_before_status::files_stage().request
        },
        checks: None,
        statuses: None,
        review_decision: decision,
        diagnostics: Vec::new(),
    }
}

fn preview(outcome: ProviderReferenceOutcome) -> ProviderReference {
    ProviderReference::Preview(Box::new(outcome))
}

#[test]
fn outcomes_map_to_card_bodies() {
    let cases = [
        (preview(issue(SAFE_URL)), copy::provider_card_link(KEY, "Crash on open"), 2),
        (
            preview(pull_request(true, Some(PrReviewDecision::Approved))),
            copy::provider_card_link(KEY, "Fix crash"),
            3,
        ),
        (preview(pull_request(false, None)), copy::provider_card_link(KEY, "Fix crash"), 2),
        (ProviderReference::Link(SAFE_URL.to_owned()), KEY.to_owned(), 0),
    ];
    assert!(cases.len() >= MINIMUM_CASES);
    for (reference, heading, badges) in cases {
        let card = CardView::of(&reference, KEY).expect("safe reference yields a card");
        assert_eq!(card.heading, heading);
        assert_eq!(card.badges.len(), badges);
    }
}

#[test]
fn pull_request_without_decision_says_so() {
    let card = CardView::of(&preview(pull_request(false, None)), KEY).expect("card");
    assert!(card.badges.contains(&(copy::PROVIDER_CARD_NO_REVIEW, BadgeTone::Neutral)));
}

#[test]
fn unsafe_addresses_yield_no_card() {
    let refused = [preview(issue(UNSAFE_URL)), ProviderReference::Link(UNSAFE_URL.to_owned())];
    assert!(refused.len() >= 2);
    for reference in refused {
        assert!(CardView::of(&reference, KEY).is_none());
    }
}

#[test]
fn a_link_reference_settles_the_pending_lookup_with_a_card() {
    let card = CardView::of(&ProviderReference::Link(SAFE_URL.to_owned()), KEY).expect("card");
    let mut pill = IssuePill::default();
    let generation = pill.begin(KEY).expect("lookup");
    assert!(pill.resolve(generation, KEY.to_owned(), vec![PillCardBody::Provider(card)]));
    assert!(pill.ready(KEY).is_some());
}

#[test]
fn a_failed_lookup_leaves_no_card_and_can_be_retried() {
    let mut pill = IssuePill::default();
    let generation = pill.begin(KEY).expect("lookup");
    pill.mark_clicked(KEY);
    assert!(pill.fail(generation, KEY));
    assert!(pill.ready(KEY).is_none());
    assert!(!pill.take_clicked(generation, KEY));
    assert!(pill.begin(KEY).is_some());
}

const MERGE_QUEUE_NUMBER: i32 = 572;
const MERGE_QUEUE_KEY: &str = "#572";
const REPOSITORY_WEB_URL: &str = "https://example.test/acme/widgets";
const HEAD_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const RECORD_ID: &str = "0123456789abcdef0123456789abcdef";
const PROVIDER_UPDATED_AT: i64 = 1_700_000_000;

fn cached_record() -> store::PullRequestRecord {
    store::PullRequestRecord {
        id: store::RecordId::parse(RECORD_ID).expect("record id"),
        provider_repository_id: store::RecordId::parse(RECORD_ID).expect("record id"),
        remote_pull_request_id: "PR_572".to_owned(),
        number: MERGE_QUEUE_NUMBER,
        title: "CIHub merge queue".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(HEAD_OID).expect("head"),
        fetched_at: PROVIDER_UPDATED_AT,
        base_oid: None,
        author: Some("ada".to_owned()),
        labels: None,
        review_decision: None,
        provider_updated_at: Some(PROVIDER_UPDATED_AT),
        facts: store::PullRequestFacts {
            head_ref_name: Some("cihub-merge/pr-572".to_owned()),
            base_ref_name: Some("main".to_owned()),
            ..Default::default()
        },
        display: Default::default(),
    }
}

#[test]
fn cached_pull_request_reference_settles_to_the_pull_request_card() {
    let outcome = gitvane_core::repository_pull_requests::cached_pull_request_outcome(
        ProviderKind::GitHub,
        REPOSITORY_WEB_URL,
        cached_record(),
    )
    .expect("outcome");
    let ProviderReferenceOutcome::PullRequest { request, .. } = &outcome else {
        panic!("expected pull request");
    };
    assert_eq!(request.web_url, "https://example.test/acme/widgets/pull/572");
    let card = CardView::of(&preview(outcome), MERGE_QUEUE_KEY).expect("card");
    assert!(card.heading.contains("CIHub merge queue"));
}

#[test]
fn gitlab_issue_references_skip_the_pull_request_cache() {
    use gitvane_core::repository_pull_requests::denotes_pull_request;
    let cases = [
        (ProviderKind::GitHub, false, true),
        (ProviderKind::GitHub, true, true),
        (ProviderKind::GitLab, false, false),
        (ProviderKind::GitLab, true, true),
    ];
    for (kind, merge_request, expected) in cases {
        assert_eq!(denotes_pull_request(kind, merge_request), expected);
    }
}

#[test]
fn review_tree_progress_hides_a_total_below_the_loaded_population() {
    use gitvane_gpui::copy::review_tree_progress;
    assert_eq!(review_tree_progress(4, Some(3)), "4");
    assert_eq!(review_tree_progress(4, Some(4)), "4 of 4");
    assert_eq!(review_tree_progress(4, Some(5)), "4 of 5");
    assert_eq!(review_tree_progress(4, None), "4");
}
