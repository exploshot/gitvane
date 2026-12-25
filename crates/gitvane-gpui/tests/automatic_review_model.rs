use gitvane_gpui::model::{
    LoadedReview, NoticeScope, ReviewFeed, note_groups, note_markers, note_status, review_notice,
};
use shared_types::DiffSide;
use shared_types::automatic_review::{
    AutomaticReviewState, FindingCertainty, FindingConcern, FindingPattern, FindingState,
    ReviewFinding, ReviewSkip, ReviewTrigger, StoredAutomaticReview,
};
use shared_types::multiplan::ProviderPrIdentity;

const HEAD: &str = "1111111111111111111111111111111111111111";
const BASE: &str = "2222222222222222222222222222222222222222";
const OTHER: &str = "3333333333333333333333333333333333333333";
const SKIPS: [ReviewSkip; 11] = [
    ReviewSkip::NoAgentChoice,
    ReviewSkip::AgentsNotAllowed,
    ReviewSkip::ForkNeedsIsolation,
    ReviewSkip::AgentNeedsIsolation,
    ReviewSkip::IsolationUnavailable,
    ReviewSkip::NoAccount,
    ReviewSkip::DailyLimitReached,
    ReviewSkip::PullRequestClosed,
    ReviewSkip::ChangeTooLarge,
    ReviewSkip::HeadMoved,
    ReviewSkip::WaitedTooLong,
];

fn finding(
    id: &str,
    concern: FindingConcern,
    line: u32,
    state: FindingState,
) -> shared_errors::Result<ReviewFinding> {
    Ok(ReviewFinding {
        id: id.to_owned(),
        found_at_head: HEAD.to_owned(),
        file_path: "src/lib.rs".to_owned().try_into()?,
        side: DiffSide::New,
        line,
        concern,
        pattern: FindingPattern::try_from("missing-check".to_owned())?,
        title: "Title".to_owned().try_into()?,
        failure_case: "Fails on empty input".to_owned().try_into()?,
        certainty: FindingCertainty::Likely,
        state,
    })
}

fn review(findings: Vec<ReviewFinding>, state: AutomaticReviewState) -> StoredAutomaticReview {
    StoredAutomaticReview {
        directory_identity: "identity".to_owned(),
        pull_request: ProviderPrIdentity {
            provider_account_id: "account".to_owned(),
            repository_remote_id: "repository".to_owned(),
            remote_pull_request_id: "pull".to_owned(),
        },
        number: 12,
        trigger: ReviewTrigger::ReviewRequested,
        base_oid: BASE.to_owned(),
        head_oid: HEAD.to_owned(),
        reviewed_head: Some(HEAD.to_owned()),
        state,
        findings,
        without_diff: Vec::new(),
        updated_at_ms: 0,
    }
}

fn scope(day: &str) -> NoticeScope<'_> {
    NoticeScope { account: "account", repository: "o/r", number: 12, head_oid: HEAD, day }
}

#[test]
fn open_notes_are_ordered_by_concern_then_line_and_hidden_ones_are_left_out()
-> shared_errors::Result<()> {
    let findings = [
        finding("style", FindingConcern::Style, 1, FindingState::Open)?,
        finding("late-bug", FindingConcern::Bug, 9, FindingState::Open)?,
        finding("bug", FindingConcern::Bug, 2, FindingState::Open)?,
        finding("solved", FindingConcern::Bug, 3, FindingState::Solved)?,
        finding("hidden", FindingConcern::Bug, 4, FindingState::NotUseful)?,
    ];
    let groups = note_groups(&findings);
    let open: Vec<&str> = groups.open.iter().map(|note| note.id.as_str()).collect();
    let solved: Vec<&str> = groups.solved.iter().map(|note| note.id.as_str()).collect();
    assert_eq!(open, ["bug", "late-bug", "style"]);
    assert_eq!(solved, ["solved"]);
    Ok(())
}

#[test]
fn line_markers_are_drawn_only_for_the_reviewed_head() -> shared_errors::Result<()> {
    let note = finding("bug", FindingConcern::Bug, 2, FindingState::Open)?;
    let ready = review(vec![note], AutomaticReviewState::Ready);
    assert_eq!(note_markers(&ready, Some(HEAD)).len(), 1);
    assert!(note_markers(&ready, Some(OTHER)).is_empty());
    assert!(note_markers(&ready, None).is_empty());
    assert_eq!(note_status(Some(&ready), Some(OTHER)).len(), 1);
    Ok(())
}

#[test]
fn every_skip_reason_has_its_own_line() {
    let lines: std::collections::BTreeSet<Vec<String>> = SKIPS
        .iter()
        .map(|skip| {
            let skipped = review(Vec::new(), AutomaticReviewState::Skipped(*skip));
            note_status(Some(&skipped), Some(HEAD))
        })
        .collect();
    assert_eq!(lines.len(), SKIPS.len());
}

#[test]
fn a_message_is_shown_once_per_key() {
    let mut feed = ReviewFeed::default();
    let limit = AutomaticReviewState::Skipped(ReviewSkip::DailyLimitReached);
    let keys: Vec<String> = ["monday", "monday", "tuesday"]
        .into_iter()
        .filter_map(|day| review_notice(&limit, &scope(day)))
        .map(|notice| notice.key)
        .collect();
    assert_eq!(keys.len(), 3);
    let shown = keys.into_iter().filter(|key| feed.first_report(key.clone())).count();
    assert_eq!(shown, 2);
    let in_view = AutomaticReviewState::Skipped(ReviewSkip::ChangeTooLarge);
    assert_eq!(review_notice(&in_view, &scope("monday")), None);
}

#[test]
fn only_a_failed_or_skipped_review_of_a_switched_on_repository_can_be_opened_again() {
    let loaded = |state, enabled| {
        let review = review(Vec::new(), state);
        LoadedReview { pull_request: review.pull_request.clone(), enabled, review: Some(review) }
    };
    let skipped = AutomaticReviewState::Skipped(ReviewSkip::ChangeTooLarge);
    let failed = AutomaticReviewState::Failed { code: "code".to_owned() };
    assert!(loaded(skipped.clone(), true).can_review_again());
    assert!(loaded(failed, true).can_review_again());
    assert!(!loaded(skipped, false).can_review_again());
    assert!(!loaded(AutomaticReviewState::Ready, true).can_review_again());
}
