use gitvane_gpui::model::{CardView, IssuePill, PillCardBody, ProviderReference};
use shared_types::provider::{
    ProviderIssue, ProviderKind, ProviderReferenceOutcome, ProviderRequestState,
};

const UNSAFE_URL: &str = "javascript:alert(1)";
const SAFE_URL: &str = "https://example.test/acme/widgets/issues/7";
const KEY: &str = "#7";

fn issue(url: &str) -> ProviderReferenceOutcome {
    ProviderReferenceOutcome::Issue {
        issue: Box::new(ProviderIssue {
            number: 7,
            id: "7".to_owned(),
            title: "Crash on open".to_owned(),
            author: "ada".to_owned(),
            state: ProviderRequestState::Open,
            assignee: None,
            assignees: vec!["ada".to_owned()],
            labels: vec!["bug".to_owned()],
            more_assignees: false,
            more_labels: false,
            source: ProviderKind::GitHub,
            web_url: url.to_owned(),
            updated_at_millis: None,
            description: None,
            comment_count: None,
            details: None,
        }),
    }
}

fn preview(outcome: ProviderReferenceOutcome) -> ProviderReference {
    ProviderReference::Preview(Box::new(outcome))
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

#[test]
fn review_tree_progress_hides_a_total_below_the_loaded_population() {
    use gitvane_gpui::copy::review_tree_progress;
    assert_eq!(review_tree_progress(4, Some(3)), "4");
    assert_eq!(review_tree_progress(4, Some(4)), "4 of 4");
    assert_eq!(review_tree_progress(4, Some(5)), "4 of 5");
    assert_eq!(review_tree_progress(4, None), "4");
}
