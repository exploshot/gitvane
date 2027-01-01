use std::collections::{HashMap, HashSet};

use gitvane_core::dashboard_pull_requests::{
    DashboardAccountNotice, DashboardInboxFailure, DashboardPullRequestAccount,
    DashboardPullRequestCounts, DashboardPullRequestFilter, DashboardPullRequestGroup,
    DashboardPullRequestNotice, DashboardPullRequestRow, DashboardPullRequests, HiddenByFilter,
};
use gitvane_core::pull_request_deferrals::deferral_until;
use gitvane_gpui::atoms::pull_request_state_visual;
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    Deferrals, PullRequestCardState, PullRequestRowView, is_browsable, pull_request_notices,
    stack_lead_of,
};
use gitvane_gpui::organisms::browser_groups;
use gitvane_gpui::theme;
use shared_types::PrQueryState;
use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::{PrInboxBucket, PrInboxRow, PrInboxStateCounts};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrReviewDecision, PullRequestDisplay};

const NOW: i64 = 1_000_000;
const LOGIN: &str = "octo";
const WEB_URL: &str = "https://example.test/pull/7";
const PULL_REQUEST_NUMBER: u64 = 7;
const UPDATED_SECONDS_AGO: i64 = 7_200;
const CONNECTION: &str = "connection";
const PULL_REQUEST_ID: &str = "pr-7";
const DEFER_MINUTES: u64 = 60;

fn group(
    bucket: PrInboxBucket,
    notice: Option<DashboardPullRequestNotice>,
) -> DashboardPullRequestGroup {
    DashboardPullRequestGroup {
        has_more: false,
        bucket,
        rows: Vec::new(),
        notice,
        account_notices: vec![DashboardAccountNotice {
            connection_id: CONNECTION.to_owned(),
            login: Some(LOGIN.to_owned()),
            notice: DashboardPullRequestNotice::Reconnect,
            cause: None,
            failed_at: None,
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

fn connected_row(id: &str, stack: Option<&str>) -> DashboardPullRequestRow {
    let account = DashboardPullRequestAccount::Connected {
        login: LOGIN.to_owned(),
        web_url: WEB_URL.to_owned(),
    };
    let mut row = row(account, false, None, None);
    row.inbox_row.pull_request.id = id.to_owned();
    row.inbox_row.pull_request.display.stack_name = stack.map(str::to_owned);
    row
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
        complete_since: None,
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
        complete_since: None,
        hidden_by_filter: HiddenByFilter::NotFiltered,
    }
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
fn a_single_failure_cause_produces_one_notice_not_two() {
    let failure = DashboardPullRequestNotice::Incomplete(DashboardInboxFailure::RefreshStalled);
    let mut review_group = group(PrInboxBucket::ReviewRequested, Some(failure));
    review_group.account_notices = vec![DashboardAccountNotice {
        connection_id: CONNECTION.to_owned(),
        login: Some(LOGIN.to_owned()),
        notice: failure,
        cause: None,
        failed_at: None,
    }];
    let source = DashboardPullRequests {
        counts: DashboardPullRequestCounts::default(),
        state_counts: PrInboxStateCounts::default(),
        groups: vec![review_group],
        account_identities: HashMap::new(),
        shows_account_login: true,
        accounts_exist: true,
        needs_initial_sweep: false,
        complete_since: None,
        hidden_by_filter: HiddenByFilter::NotFiltered,
    };
    let notices = pull_request_notices(&source, false, 0);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].login.as_deref(), Some(LOGIN));
    assert!(pull_request_notices(&source, true, 0).is_empty());
}

fn authored_card(rows: Vec<DashboardPullRequestRow>) -> PullRequestCardState {
    let mut source = pull_requests(true);
    source.groups[1].rows = rows;
    PullRequestCardState::from_pull_requests(
        &source,
        DashboardPullRequestFilter::All,
        &HashMap::new(),
        NOW,
    )
}

#[test]
fn a_deferred_pull_request_stays_reachable_without_an_active_filter() {
    let state = authored_card(vec![connected_row(PULL_REQUEST_ID, None)]);
    let PullRequestCardState::Ready(view) = &state else {
        panic!("card must be ready when accounts exist");
    };
    assert!(!view.has_filter_line());
    let key = view.groups[1].rows[0].key.clone();
    let deferral = deferral_until(&key, NOW, DEFER_MINUTES).expect("deferral");
    let deferrals = Deferrals::from([(key, deferral)]);
    let PullRequestCardState::Ready(view) = state.with_deferrals(&deferrals, NOW, false) else {
        panic!("card must stay ready");
    };
    assert!(view.groups[1].rows.is_empty() && view.chips.is_empty());
    assert!(view.has_filter_line());
}

#[test]
fn a_collapsed_stack_shows_only_its_first_pull_request_in_the_dashboard() {
    let rows = ["pr-1", "pr-2", "pr-3"].map(|id| connected_row(id, (id != "pr-2").then_some("s")));
    let PullRequestCardState::Ready(view) = authored_card(rows.into()) else {
        panic!("card must be ready when accounts exist");
    };
    let all = &view.groups[1].rows;
    let open = browser_groups(&view, "", &HashSet::new());
    assert_eq!((open.len(), open[0].rows.len(), open[0].stacks.len()), (1, 3, 1));
    let lead = &open[0].stacks[&all[0].key];
    assert_eq!(lead.followers, [all[2].key.clone()]);
    let collapsed = browser_groups(&view, "", &HashSet::from([lead.key.clone()]));
    assert_eq!(collapsed[0].rows.len(), 2);
    let hidden = &all[2].key;
    assert_eq!(stack_lead_of(&collapsed[0].stacks, hidden), Some(all[0].key.as_str()));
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
fn unavailable_account_row_keeps_the_derived_web_url() {
    let account = DashboardPullRequestAccount::Unavailable { web_url: Some(WEB_URL.to_owned()) };
    let view = row_view_of(row(account, false, None, None), true);
    assert!(view.account_unavailable);
    assert_eq!(view.account.as_deref(), Some(copy::COMMON_ACCOUNT_UNAVAILABLE.as_str()));
    assert_eq!(view.web_url.as_deref(), Some(WEB_URL));
}

#[test]
fn draft_dashboard_row_uses_the_muted_state_icon() {
    let mut draft = connected_row(PULL_REQUEST_ID, None);
    draft.inbox_row.is_draft = true;
    let view = row_view_of(draft, true);
    let state = view.detail.state.as_ref().expect("state");
    let (_, color) = pull_request_state_visual(state, view.detail.draft);
    assert_eq!(color, theme::palette().text_muted);
}

#[test]
fn a_failure_stored_before_this_start_is_not_announced_until_it_happens_again() {
    const STARTED_AT: i64 = 1_000;
    let failure = DashboardPullRequestNotice::Incomplete(DashboardInboxFailure::InvalidPage);
    let loaded = |failed_at| {
        let mut review = group(PrInboxBucket::ReviewRequested, Some(failure));
        review.account_notices = vec![DashboardAccountNotice {
            connection_id: CONNECTION.to_owned(),
            login: Some(LOGIN.to_owned()),
            notice: failure,
            cause: None,
            failed_at: Some(failed_at),
        }];
        DashboardPullRequests {
            counts: DashboardPullRequestCounts::default(),
            state_counts: PrInboxStateCounts::default(),
            groups: vec![review],
            account_identities: HashMap::new(),
            shows_account_login: true,
            accounts_exist: true,
            needs_initial_sweep: false,
            complete_since: None,
            hidden_by_filter: HiddenByFilter::NotFiltered,
        }
    };

    assert!(pull_request_notices(&loaded(STARTED_AT - 1), false, STARTED_AT).is_empty());
    assert_eq!(pull_request_notices(&loaded(STARTED_AT), false, STARTED_AT).len(), 1);
}
