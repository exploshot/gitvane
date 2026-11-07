use gitvane_core::dashboard_pull_requests::{
    DashboardAccountNotice, DashboardPullRequestFilter, DashboardPullRequestGroup,
    DashboardPullRequestNotice, DashboardPullRequests,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{PullRequestCardState, filter_label, notice_text, updated_ago};
use shared_types::pull_request_inbox::PrInboxBucket;

const NOW: i64 = 1_000_000;
const ALL_NOTICES: [DashboardPullRequestNotice; 5] = [
    DashboardPullRequestNotice::Reconnect,
    DashboardPullRequestNotice::NeverSynced,
    DashboardPullRequestNotice::Incomplete,
    DashboardPullRequestNotice::Truncated,
    DashboardPullRequestNotice::TeamUnavailable,
];

fn group(
    bucket: PrInboxBucket,
    notice: Option<DashboardPullRequestNotice>,
) -> DashboardPullRequestGroup {
    DashboardPullRequestGroup {
        bucket,
        rows: Vec::new(),
        notice,
        account_notices: vec![DashboardAccountNotice {
            connection_id: "connection".to_owned(),
            login: Some("octo".to_owned()),
            notice: DashboardPullRequestNotice::Reconnect,
        }],
    }
}

fn pull_requests(accounts_exist: bool) -> DashboardPullRequests {
    DashboardPullRequests {
        groups: vec![
            group(PrInboxBucket::ReviewRequested, None),
            group(PrInboxBucket::Authored, Some(DashboardPullRequestNotice::Truncated)),
        ],
        shows_account_login: true,
        accounts_exist,
        needs_initial_sweep: false,
    }
}

#[test]
fn updated_ago_picks_the_largest_unit() {
    let cases = [
        (0, copy::AGO_NOW.to_owned()),
        (59, copy::AGO_NOW.to_owned()),
        (60, format!("1{}", copy::AGO_MINUTES)),
        (3_599, format!("59{}", copy::AGO_MINUTES)),
        (3_600, format!("1{}", copy::AGO_HOURS)),
        (86_399, format!("23{}", copy::AGO_HOURS)),
        (86_400, format!("1{}", copy::AGO_DAYS)),
        (172_800, format!("2{}", copy::AGO_DAYS)),
    ];
    assert!(cases.len() >= 8);
    for (elapsed, expected) in cases {
        assert_eq!(updated_ago(NOW, NOW - elapsed), expected, "elapsed {elapsed}");
    }
}

#[test]
fn updated_ago_treats_a_future_timestamp_as_now() {
    assert_eq!(updated_ago(NOW, NOW + 500), copy::AGO_NOW);
}

#[test]
fn every_notice_has_distinct_copy() {
    let texts: std::collections::HashSet<&str> =
        ALL_NOTICES.iter().map(|notice| notice_text(*notice)).collect();
    assert!(!ALL_NOTICES.is_empty());
    assert_eq!(texts.len(), ALL_NOTICES.len());
}

#[test]
fn every_filter_has_distinct_label() {
    let labels: std::collections::HashSet<&str> =
        DashboardPullRequestFilter::ORDERED.iter().map(|filter| filter_label(*filter)).collect();
    assert!(!DashboardPullRequestFilter::ORDERED.is_empty());
    assert_eq!(labels.len(), DashboardPullRequestFilter::ORDERED.len());
}

#[test]
fn card_is_hidden_without_provider_accounts() {
    let state = PullRequestCardState::from_pull_requests(
        &pull_requests(false),
        DashboardPullRequestFilter::All,
        NOW,
    );
    assert_eq!(state, PullRequestCardState::Hidden);
}

#[test]
fn filters_select_the_matching_groups() {
    let source = pull_requests(true);
    for filter in DashboardPullRequestFilter::ORDERED {
        let expected = source.groups_for(filter).count();
        let PullRequestCardState::Ready(view) =
            PullRequestCardState::from_pull_requests(&source, filter, NOW)
        else {
            panic!("card must be ready when accounts exist");
        };
        assert!(expected >= 1);
        assert_eq!(view.groups.len(), expected);
        assert_eq!(view.filter, filter);
    }
}

#[test]
fn group_views_carry_notices_and_empty_lines() {
    let PullRequestCardState::Ready(view) = PullRequestCardState::from_pull_requests(
        &pull_requests(true),
        DashboardPullRequestFilter::All,
        NOW,
    ) else {
        panic!("card must be ready when accounts exist");
    };
    assert_eq!(view.groups.len(), 2);
    let review = &view.groups[0];
    let authored = &view.groups[1];
    assert_eq!(review.heading, copy::PR_GROUP_REVIEW);
    assert!(review.shows_empty_line);
    assert_eq!(review.notice, None);
    assert_eq!(authored.heading, copy::PR_GROUP_AUTHORED);
    assert!(!authored.shows_empty_line);
    assert_eq!(authored.notice, Some(copy::PR_NOTICE_TRUNCATED));
    assert_eq!(authored.account_notices.len(), 1);
    assert_eq!(authored.account_notices[0], format!("octo: {}", copy::PR_NOTICE_RECONNECT));
}
