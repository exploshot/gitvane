use gitvane_gpui::atoms::BadgeTone;
use gitvane_gpui::copy;
use gitvane_gpui::model::{CardView, ProviderReference};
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
            body: String::new(),
            state: ProviderRequestState::Open,
            draft,
            author: "ada".to_owned(),
            source_branch: "fix".to_owned(),
            target_branch: "main".to_owned(),
            head_oid: "a".repeat(40),
            base_oid: None,
            changed_files: None,
            commit_count: None,
            from_fork: false,
            web_url: SAFE_URL.to_owned(),
            updated_at: String::new(),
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
        assert_eq!(card.web_url.as_deref(), Some(SAFE_URL));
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
