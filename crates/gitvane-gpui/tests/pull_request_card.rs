use std::collections::{HashMap, HashSet};

use gitvane_core::dashboard_pull_requests::{
    DashboardAccountNotice, DashboardInboxFailure, DashboardPullRequestAccount,
    DashboardPullRequestCounts, DashboardPullRequestFilter, DashboardPullRequestGroup,
    DashboardPullRequestNotice, DashboardPullRequestRow, DashboardPullRequests, HiddenByFilter,
    dashboard_default_filter,
};
use gitvane_gpui::atoms::{BadgeTone, pull_request_state_visual};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    PrListQuery, PullRequestCardState, PullRequestRowView, SavedField, SavedPullRequests,
    filter_label, is_browsable, notice_text, pull_request_notices, updated_ago,
};
use gitvane_gpui::theme;
use shared_types::PrQueryState;
use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::{PrInboxBucket, PrInboxRow, PrInboxStateCounts};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrReviewDecision, PullRequestDisplay};
use shared_types::saved_pr_view_ipc::SavedPrViewMatchPreview;

const NOW: i64 = 1_000_000;
const LOGIN: &str = "octo";
const WEB_URL: &str = "https://example.test/pull/7";
const CI_LABEL: &str = "passing";
const PULL_REQUEST_NUMBER: u64 = 7;
const UPDATED_SECONDS_AGO: i64 = 7_200;
const CONNECTION: &str = "connection";
const PULL_REQUEST_ID: &str = "pr-7";
const ALL_NOTICES: [DashboardPullRequestNotice; 8] = [
    DashboardPullRequestNotice::Reconnect,
    DashboardPullRequestNotice::NeverSynced,
    DashboardPullRequestNotice::Incomplete(DashboardInboxFailure::Other),
    DashboardPullRequestNotice::RateLimited { reset_at: None },
    DashboardPullRequestNotice::Truncated,
    DashboardPullRequestNotice::TeamUnavailable,
    DashboardPullRequestNotice::TeamCurrent { teams: 2 },
    DashboardPullRequestNotice::TeamRefreshed { teams: 2 },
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
            connection_id: CONNECTION.to_owned(),
            login: Some(LOGIN.to_owned()),
            notice: DashboardPullRequestNotice::Reconnect,
        }],
    }
}

fn row(
    account: DashboardPullRequestAccount,
    draft: bool,
    decision: Option<PrReviewDecision>,
    ci_status: Option<String>,
) -> DashboardPullRequestRow {
    DashboardPullRequestRow {
        number: PULL_REQUEST_NUMBER,
        updated_at: Some(NOW - UPDATED_SECONDS_AGO),
        account,
        repository_web_url: None,
        inbox_row: PrInboxRow {
            pull_request: NormalizedPullRequest {
                id: PULL_REQUEST_ID.to_owned(),
                provider_repository_id: "repository".to_owned(),
                remote_pull_request_id: "remote".to_owned(),
                number: 7,
                title: "Fix the graph".to_owned(),
                state: PrQueryState::Open,
                head_oid: "head".to_owned(),
                fetched_at: NOW,
                base_oid: None,
                author: None,
                labels: None,
                review_decision: decision,
                provider_updated_at: None,
                display: PullRequestDisplay::default(),
            },
            ci_status,
            additions: None,
            deletions: None,
            changes_count: None,
            change_size_too_large: false,
            is_draft: draft,
            connection_id: CONNECTION.to_owned(),
            provider_account_id: "account".to_owned(),
            provider_kind: ProviderKind::GitHub,
            provider_host: "example.test".to_owned(),
            repository_remote_id: "remote-repository".to_owned(),
            repository_full_path: "octo/repo".to_owned(),
        },
    }
}

fn row_view_of(row: DashboardPullRequestRow, shows_account_login: bool) -> PullRequestRowView {
    let mut group = group(PrInboxBucket::Authored, None);
    group.rows = vec![row];
    let source = DashboardPullRequests {
        counts: DashboardPullRequestCounts::default(),
        state_counts: PrInboxStateCounts::default(),
        groups: vec![group],
        account_identities: HashMap::new(),
        shows_account_login,
        accounts_exist: true,
        needs_initial_sweep: false,
        hidden_by_filter: HiddenByFilter::NotFiltered,
    };
    let PullRequestCardState::Ready(view) = PullRequestCardState::from_pull_requests(
        &source,
        DashboardPullRequestFilter::All,
        &HashMap::new(),
        NOW,
    ) else {
        panic!("card must be ready when accounts exist");
    };
    assert_eq!(view.groups.len(), 1);
    assert_eq!(view.groups[0].rows.len(), 1);
    view.groups[0].rows[0].clone()
}

fn pull_requests(accounts_exist: bool) -> DashboardPullRequests {
    DashboardPullRequests {
        counts: DashboardPullRequestCounts::default(),
        state_counts: PrInboxStateCounts::default(),
        groups: vec![
            group(PrInboxBucket::ReviewRequested, None),
            group(PrInboxBucket::Authored, Some(DashboardPullRequestNotice::Truncated)),
        ],
        account_identities: HashMap::new(),
        shows_account_login: true,
        accounts_exist,
        needs_initial_sweep: false,
        hidden_by_filter: HiddenByFilter::NotFiltered,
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
    let produced: HashSet<String> =
        cases.iter().map(|(elapsed, _)| updated_ago(NOW, NOW - elapsed)).collect();
    assert_eq!(produced.len(), cases.iter().map(|(_, text)| text).collect::<HashSet<_>>().len());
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
    let texts: std::collections::HashSet<String> =
        ALL_NOTICES.iter().map(|notice| notice_text(*notice)).collect();
    assert_eq!(texts.len(), ALL_NOTICES.len());
    assert!(texts.iter().all(|text| !text.is_empty()));
}

#[test]
fn every_filter_has_distinct_label() {
    let labels: std::collections::HashSet<&str> =
        DashboardPullRequestFilter::ORDERED.iter().map(|filter| filter_label(*filter)).collect();
    assert_eq!(labels.len(), DashboardPullRequestFilter::ORDERED.len());
    assert!(labels.iter().all(|label| !label.is_empty()));
}

#[test]
fn card_is_hidden_without_provider_accounts() {
    let state = PullRequestCardState::from_pull_requests(
        &pull_requests(false),
        DashboardPullRequestFilter::All,
        &HashMap::new(),
        NOW,
    );
    assert_eq!(state, PullRequestCardState::Hidden);
}

#[test]
fn filters_select_the_matching_groups() {
    let source = pull_requests(true);
    let cases = [
        (
            DashboardPullRequestFilter::All,
            vec![PrInboxBucket::ReviewRequested, PrInboxBucket::Authored],
        ),
        (DashboardPullRequestFilter::ReviewRequested, vec![PrInboxBucket::ReviewRequested]),
        (DashboardPullRequestFilter::Authored, vec![PrInboxBucket::Authored]),
    ];
    assert_eq!(cases.len(), DashboardPullRequestFilter::ORDERED.len());
    for (filter, buckets) in cases {
        let PullRequestCardState::Ready(view) =
            PullRequestCardState::from_pull_requests(&source, filter, &HashMap::new(), NOW)
        else {
            panic!("card must be ready when accounts exist");
        };
        let shown: Vec<PrInboxBucket> = view.groups.iter().map(|group| group.bucket).collect();
        assert_eq!(shown, buckets);
        assert_eq!(view.filter, filter);
    }
}

#[test]
fn only_http_and_https_urls_are_browsable() {
    let cases = [
        ("https://example.test/pull/7", true),
        ("http://example.test/pull/7", true),
        ("file:///etc/passwd", false),
        ("javascript:alert(1)", false),
        ("ssh://example.test/repo", false),
        ("example.test/pull/7", false),
        ("", false),
    ];
    let accepted = cases.iter().filter(|(_, browsable)| *browsable).count();
    let refused = cases.iter().filter(|(_, browsable)| !*browsable).count();
    assert!(accepted >= 2 && refused >= 2);
    for (url, expected) in cases {
        assert_eq!(is_browsable(url), expected, "{url}");
    }
}

#[test]
fn connected_row_maps_account_pills_and_age() {
    let account = DashboardPullRequestAccount::Connected {
        login: LOGIN.to_owned(),
        web_url: WEB_URL.to_owned(),
    };
    let view = row_view_of(
        row(account, true, Some(PrReviewDecision::ChangesRequested), Some(CI_LABEL.to_owned())),
        true,
    );
    assert_eq!(view.key, format!("{CONNECTION}-{PULL_REQUEST_ID}"));
    assert_eq!(view.repository, "octo/repo");
    assert_eq!(view.number, PULL_REQUEST_NUMBER);
    assert_eq!(view.account.as_deref(), Some(LOGIN));
    assert!(!view.account_unavailable);
    assert_eq!(view.web_url.as_deref(), Some(WEB_URL));
    assert_eq!(view.updated, Some(format!("2{}", copy::AGO_HOURS)));
    let labels: Vec<(&str, BadgeTone)> =
        view.pills.iter().map(|pill| (pill.label.as_str(), pill.tone)).collect();
    assert_eq!(
        labels,
        vec![
            (copy::PR_DRAFT, BadgeTone::Neutral),
            (copy::PR_FACET_REVIEW_CHANGES, BadgeTone::Danger),
            (CI_LABEL, BadgeTone::Neutral),
        ]
    );
}

#[test]
fn connected_row_hides_the_login_for_a_single_account() {
    let account = DashboardPullRequestAccount::Connected {
        login: LOGIN.to_owned(),
        web_url: WEB_URL.to_owned(),
    };
    let view = row_view_of(row(account, false, None, None), false);
    assert_eq!(view.account, None);
    assert!(view.pills.is_empty());
}

#[test]
fn unavailable_account_row_keeps_the_derived_web_url() {
    let account = DashboardPullRequestAccount::Unavailable { web_url: Some(WEB_URL.to_owned()) };
    let view = row_view_of(row(account, false, None, None), true);
    assert!(view.account_unavailable);
    assert_eq!(view.account.as_deref(), Some(copy::PR_ACCOUNT_UNAVAILABLE));
    assert_eq!(view.web_url.as_deref(), Some(WEB_URL));
}

#[test]
fn unavailable_account_row_without_an_origin_has_no_web_url() {
    let account = DashboardPullRequestAccount::Unavailable { web_url: None };
    let view = row_view_of(row(account, false, None, None), true);
    assert_eq!(view.web_url, None);
}

#[test]
fn group_views_carry_notices_and_empty_lines() {
    let PullRequestCardState::Ready(view) = PullRequestCardState::from_pull_requests(
        &pull_requests(true),
        DashboardPullRequestFilter::All,
        &HashMap::new(),
        NOW,
    ) else {
        panic!("card must be ready when accounts exist");
    };
    assert_eq!(view.groups.len(), 2);
    let review = &view.groups[0];
    let authored = &view.groups[1];
    assert_eq!(review.heading, copy::PR_GROUP_REVIEW);
    assert!(review.shows_empty_line);
    assert_eq!(authored.heading, copy::PR_GROUP_AUTHORED);
    assert!(!authored.shows_empty_line);
    let notices = pull_request_notices(&pull_requests(true));
    assert!(notices.iter().any(|notice| notice.text == copy::PR_NOTICE_TRUNCATED));
    assert!(notices.iter().any(|notice| {
        notice.text == copy::PR_NOTICE_RECONNECT && notice.login.as_deref() == Some(LOGIN)
    }));
}

#[test]
fn saved_view_save_requires_a_preview_of_the_current_conditions() {
    let mut saved = SavedPullRequests::default();
    saved.begin_view(&dashboard_default_filter()).unwrap();
    saved.set_text(SavedField::ViewName, "mine".to_owned()).unwrap();
    saved.set_text(SavedField::ClauseValue(0), LOGIN.to_owned()).unwrap();
    assert!(saved.view_input().is_err());
    let editor = saved.clause_editor().unwrap();
    let query = editor.query().unwrap();
    let found = SavedPrViewMatchPreview { matched: 3, truncated: false, limit: 50 };
    editor.record_preview(query, found);
    assert_eq!(editor.current_preview(), Some(found));
    assert!(editor.can_save());
    assert!(saved.view_input().is_ok());
    saved.set_text(SavedField::ClauseValue(0), "other".to_owned()).unwrap();
    assert_eq!(saved.editor().unwrap().current_preview(), None);
    assert!(saved.view_input().is_err());
}

#[test]
fn draft_dashboard_row_uses_the_muted_state_icon() {
    let account = DashboardPullRequestAccount::Connected {
        login: LOGIN.to_owned(),
        web_url: WEB_URL.to_owned(),
    };
    let view = row_view_of(row(account, true, None, None), true);
    let state = view.detail.state.as_ref().expect("state");
    let (_, color) = pull_request_state_visual(state, view.detail.draft);
    assert_eq!(color, theme::palette().text_muted);
}

#[test]
fn branch_and_label_values_keep_their_case() {
    let query = PrListQuery::parse("head:Feature/X label:Bug");
    let values: Vec<&str> =
        query.terms.iter().flat_map(|term| term.values.iter()).map(String::as_str).collect();
    assert_eq!(values, ["Feature/X", "Bug"]);
}
