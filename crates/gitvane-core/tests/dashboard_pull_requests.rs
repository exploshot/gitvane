use gitvane_core::dashboard_pull_requests::{
    DASHBOARD_PULL_REQUEST_BUCKETS, DASHBOARD_PULL_REQUEST_FETCH_LIMIT, DashboardInboxFailure,
    DashboardPullRequestAccount, DashboardPullRequestFilter, DashboardPullRequestNotice,
    DashboardPullRequests, HiddenByFilter, accounts_exist, dashboard_default_filter,
    dashboard_inbox_request, dashboard_pull_request_accounts_exist, load_dashboard_pull_requests,
};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::pull_request_inbox::PrInboxChangeSink;
use gitvane_core::pull_request_inbox_watch::PrInboxWatchSink;
use providers::transport::SpendCaller;
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderAccountListing, ProviderAccountUnavailable, ProviderAccountView, ProviderDeployment,
    ProviderKind,
};
use shared_types::pull_request_inbox::{
    PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket, PrInboxChangedEvent,
    PrInboxChangedRepository, PrInboxPage, PrInboxRow, PrInboxStaleReason,
};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PullRequestDisplay};
use shared_types::{PrReviewDecision, PrTeamMembershipStatus};

const GITHUB_CONNECTION: &str = "github-connection";
const GITLAB_CONNECTION: &str = "gitlab-connection";
const UNAVAILABLE_CONNECTION: &str = "unavailable-connection";
const GITHUB_LOGIN: &str = "octocat";
const GITLAB_LOGIN: &str = "tanuki";
const GITHUB_API: &str = "https://api.github.com";
const GITHUB_WEB: &str = "https://github.com";
const GITLAB_API: &str = "https://gitlab.com/api/v4";
const GITLAB_WEB: &str = "https://gitlab.com";
const GITHUB_REPOSITORY: &str = "owner/repository";
const GITLAB_REPOSITORY: &str = "group/subgroup/repository";
const GITHUB_PULL_URL: &str = "https://github.com/owner/repository/pull/7";
const SELF_HOSTED_GITLAB_HOST: &str = "git.example.test";
const SELF_HOSTED_GITLAB_CONNECTION: &str = "self-hosted-gitlab-connection";
const SELF_HOSTED_MERGE_URL: &str =
    "https://git.example.test/group/subgroup/repository/-/merge_requests/7";
const GITLAB_MERGE_URL: &str = "https://gitlab.com/group/subgroup/repository/-/merge_requests/7";
const PULL_REQUEST_NUMBER: i32 = 7;
const UPDATED_AT: i64 = 1_700_000_000;
const COMPLETED_AT: i64 = 1_700_000_100;
const STORE_DIRECTORY: &str = "app";

fn account(connection_id: &str, kind: ProviderKind, login: &str) -> ProviderAccountView {
    let (api_origin, web_origin) = match kind {
        ProviderKind::GitHub => (GITHUB_API, GITHUB_WEB),
        ProviderKind::GitLab => (GITLAB_API, GITLAB_WEB),
    };
    ProviderAccountView {
        connection_id: connection_id.to_owned(),
        kind,
        deployment: ProviderDeployment::Cloud,
        account_id: format!("{connection_id}-account"),
        login: login.to_owned(),
        api_origin: api_origin.to_owned(),
        web_origin: web_origin.to_owned(),
        server_version: None,
        provider_account_id: format!("{connection_id}-record"),
        compatibility: None,
    }
}

fn listing(accounts: Vec<ProviderAccountView>) -> ProviderAccountListing {
    ProviderAccountListing { accounts, unavailable: Vec::new() }
}

fn unavailable(connection_id: &str) -> ProviderAccountUnavailable {
    ProviderAccountUnavailable {
        connection_id: connection_id.to_owned(),
        detail: "locked".to_owned(),
        error_code: "credential_store_unavailable".to_owned(),
        can_disconnect: true,
        credential_store_reason: None,
        provider_account_id: None,
    }
}

fn github_listing() -> ProviderAccountListing {
    listing(vec![account(GITHUB_CONNECTION, ProviderKind::GitHub, GITHUB_LOGIN)])
}

fn both_listing() -> ProviderAccountListing {
    listing(vec![
        account(GITHUB_CONNECTION, ProviderKind::GitHub, GITHUB_LOGIN),
        account(GITLAB_CONNECTION, ProviderKind::GitLab, GITLAB_LOGIN),
    ])
}

fn row(connection_id: &str, repository: &str, number: i32, title: &str) -> PrInboxRow {
    PrInboxRow {
        pull_request: NormalizedPullRequest {
            id: format!("{connection_id}-{number}"),
            provider_repository_id: format!("{repository}-id"),
            remote_pull_request_id: format!("remote-{number}"),
            number,
            title: title.to_owned(),
            state: PrQueryState::Open,
            head_oid: "head".to_owned(),
            fetched_at: UPDATED_AT,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: Some(PrReviewDecision::Approved),
            provider_updated_at: Some(UPDATED_AT),
            display: PullRequestDisplay::default(),
        },
        ci_status: None,
        additions: None,
        deletions: None,
        changes_count: None,
        change_size_too_large: false,
        is_draft: false,
        connection_id: connection_id.to_owned(),
        provider_account_id: format!("{connection_id}-record"),
        provider_kind: ProviderKind::GitHub,
        provider_host: "github.com".to_owned(),
        repository_remote_id: format!("{repository}-remote"),
        repository_full_path: repository.to_owned(),
    }
}

fn status(
    connection_id: &str,
    bucket: Option<PrInboxBucket>,
    state: PrInboxAccountState,
) -> PrInboxAccountStatus {
    PrInboxAccountStatus {
        connection_id: connection_id.to_owned(),
        provider_account_id: Some(format!("{connection_id}-record")),
        bucket,
        state,
        last_complete_at: Some(COMPLETED_AT),
        team_membership: None,
    }
}

fn complete(connection_id: &str) -> PrInboxAccountStatus {
    status(connection_id, None, PrInboxAccountState::Complete)
}

fn page(
    bucket: PrInboxBucket,
    items: Vec<PrInboxRow>,
    accounts: Vec<PrInboxAccountStatus>,
) -> PrInboxPage {
    let count = items.len();
    PrInboxPage {
        bucket,
        items,
        authored_count: count,
        review_requested_count: count,
        all_count: count,
        truncated: false,
        accounts,
        state_counts: Default::default(),
    }
}

fn github_rows(count: usize) -> Vec<PrInboxRow> {
    (1..=count)
        .map(|index| {
            let number = i32::try_from(index).expect("pull request number");
            row(GITHUB_CONNECTION, GITHUB_REPOSITORY, number, &format!("change {index}"))
        })
        .collect()
}

fn build_with_states(
    review: Vec<PrInboxAccountStatus>,
    authored: Vec<PrInboxAccountStatus>,
) -> DashboardPullRequests {
    DashboardPullRequests::build(
        page(PrInboxBucket::ReviewRequested, Vec::new(), review),
        page(PrInboxBucket::Authored, Vec::new(), authored),
        HiddenByFilter::NotFiltered,
        &github_listing(),
    )
    .expect("dashboard view")
}

#[test]
fn groups_follow_dashboard_bucket_order_and_keep_rows_per_bucket() {
    let review_row = row(GITHUB_CONNECTION, GITHUB_REPOSITORY, 11, "review me");
    let authored_row = row(GITHUB_CONNECTION, GITHUB_REPOSITORY, 12, "mine");
    let view = DashboardPullRequests::build(
        page(PrInboxBucket::ReviewRequested, vec![review_row], vec![complete(GITHUB_CONNECTION)]),
        page(PrInboxBucket::Authored, vec![authored_row], vec![complete(GITHUB_CONNECTION)]),
        HiddenByFilter::NotFiltered,
        &github_listing(),
    )
    .expect("dashboard view");
    assert_eq!(view.groups.len(), DASHBOARD_PULL_REQUEST_BUCKETS.len());
    let buckets: Vec<PrInboxBucket> = view.groups.iter().map(|group| group.bucket).collect();
    assert_eq!(buckets, DASHBOARD_PULL_REQUEST_BUCKETS.to_vec());
    let numbers: Vec<Vec<u64>> =
        view.groups.iter().map(|group| group.rows.iter().map(|row| row.number).collect()).collect();
    assert_eq!(numbers, vec![vec![11], vec![12]]);
    assert!(view.groups.iter().all(|group| group.notice.is_none()));
    assert!(view.groups.iter().all(|group| !group.shows_empty_line()));
}

#[test]
fn every_fetched_row_is_kept_in_its_group() {
    let rows = github_rows(
        usize::try_from(DASHBOARD_PULL_REQUEST_FETCH_LIMIT.min(50)).expect("row count"),
    );
    let fetched = rows.len();
    assert!(fetched > 3);
    let view = DashboardPullRequests::build(
        page(PrInboxBucket::ReviewRequested, rows.clone(), vec![complete(GITHUB_CONNECTION)]),
        page(PrInboxBucket::Authored, rows, vec![complete(GITHUB_CONNECTION)]),
        HiddenByFilter::NotFiltered,
        &github_listing(),
    )
    .expect("dashboard view");
    assert_eq!(view.groups.len(), DASHBOARD_PULL_REQUEST_BUCKETS.len());
    for group in &view.groups {
        assert_eq!(group.rows.len(), fetched);
    }
}

#[test]
fn dashboard_request_fetches_the_inbox_limit_with_drafts() {
    for bucket in DASHBOARD_PULL_REQUEST_BUCKETS {
        let request =
            dashboard_inbox_request(bucket, &PrQueryState::Open, &dashboard_default_filter());
        assert_eq!(request.bucket, bucket);
        assert_eq!(request.limit, DASHBOARD_PULL_REQUEST_FETCH_LIMIT);
        assert!(request.filter.include_drafts);
        assert!(request.filter.query.is_none());
        assert!(request.provider_account_id.is_none());
        assert!(request.connection_id.is_none());
    }
}

#[test]
fn group_notice_follows_each_account_state() {
    let cases = [
        (PrInboxAccountState::ReconnectRequired, Some(DashboardPullRequestNotice::Reconnect)),
        (PrInboxAccountState::NeverSynced, Some(DashboardPullRequestNotice::NeverSynced)),
        (PrInboxAccountState::Partial, None),
        (
            PrInboxAccountState::Failed { reason: PrInboxStaleReason::Offline },
            Some(DashboardPullRequestNotice::Incomplete(DashboardInboxFailure::Offline)),
        ),
        (PrInboxAccountState::Truncated, Some(DashboardPullRequestNotice::Truncated)),
        (PrInboxAccountState::Complete, None),
        (PrInboxAccountState::CredentialPending, None),
    ];
    for (state, expected) in cases {
        let review = vec![status(GITHUB_CONNECTION, None, state.clone())];
        let authored = vec![status(GITHUB_CONNECTION, None, state.clone())];
        let view = build_with_states(review, authored);
        assert_eq!(view.groups.len(), DASHBOARD_PULL_REQUEST_BUCKETS.len());
        for group in &view.groups {
            assert_eq!(group.notice, expected, "{state:?} in {:?}", group.bucket);
            assert_eq!(group.shows_empty_line(), expected.is_none());
            let account_notices: Vec<_> =
                group.account_notices.iter().map(|notice| notice.notice).collect();
            assert_eq!(account_notices, expected.into_iter().collect::<Vec<_>>());
        }
    }
}

#[test]
fn group_notice_prefers_reconnect_then_never_synced() {
    let review = vec![
        status(GITHUB_CONNECTION, None, PrInboxAccountState::NeverSynced),
        status(GITLAB_CONNECTION, None, PrInboxAccountState::ReconnectRequired),
    ];
    let authored = vec![
        status(GITHUB_CONNECTION, None, PrInboxAccountState::Truncated),
        status(GITLAB_CONNECTION, None, PrInboxAccountState::NeverSynced),
    ];
    let view = build_with_states(review, authored);
    let notices: Vec<_> = view.groups.iter().map(|group| group.notice).collect();
    assert_eq!(
        notices,
        vec![
            Some(DashboardPullRequestNotice::Reconnect),
            Some(DashboardPullRequestNotice::NeverSynced)
        ]
    );
    let review_accounts = &view.groups[0].account_notices;
    assert_eq!(review_accounts.len(), 2);
    assert_eq!(review_accounts[0].login.as_deref(), Some(GITHUB_LOGIN));
    assert_eq!(review_accounts[1].login, None);
    assert_eq!(review_accounts[1].connection_id, GITLAB_CONNECTION);
}

#[test]
fn group_notice_reports_missing_statuses_and_truncated_pages() {
    let view = build_with_states(Vec::new(), Vec::new());
    assert_eq!(view.groups.len(), DASHBOARD_PULL_REQUEST_BUCKETS.len());
    assert!(view.groups.iter().all(|group| group.notice
        == Some(DashboardPullRequestNotice::Incomplete(DashboardInboxFailure::Other))));
    let mut truncated =
        page(PrInboxBucket::Authored, Vec::new(), vec![complete(GITHUB_CONNECTION)]);
    truncated.truncated = true;
    let view = DashboardPullRequests::build(
        page(PrInboxBucket::ReviewRequested, Vec::new(), vec![complete(GITHUB_CONNECTION)]),
        truncated,
        HiddenByFilter::NotFiltered,
        &github_listing(),
    )
    .expect("dashboard view");
    let notices: Vec<_> = view.groups.iter().map(|group| group.notice).collect();
    assert_eq!(notices, vec![None, Some(DashboardPullRequestNotice::Truncated)]);
}

#[test]
fn group_notice_ignores_statuses_of_the_other_bucket() {
    let review = vec![
        complete(GITHUB_CONNECTION),
        status(
            GITLAB_CONNECTION,
            Some(PrInboxBucket::Authored),
            PrInboxAccountState::ReconnectRequired,
        ),
    ];
    let view = build_with_states(review.clone(), review);
    let notices: Vec<_> = view.groups.iter().map(|group| group.notice).collect();
    assert_eq!(notices, vec![None, Some(DashboardPullRequestNotice::Reconnect)]);
}

#[test]
fn team_notice_applies_only_to_review_requests() {
    let mut team_missing = complete(GITHUB_CONNECTION);
    team_missing.team_membership =
        Some(PrTeamMembershipStatus::RefreshFailed { detail: "teams".to_owned() });
    let view = build_with_states(vec![team_missing.clone()], vec![team_missing]);
    let notices: Vec<_> = view.groups.iter().map(|group| group.notice).collect();
    assert_eq!(notices, vec![Some(DashboardPullRequestNotice::TeamUnavailable), None]);
    let account_counts: Vec<usize> =
        view.groups.iter().map(|group| group.account_notices.len()).collect();
    assert_eq!(account_counts, vec![1, 0]);
}

#[test]
fn filter_selects_groups() {
    let view =
        build_with_states(vec![complete(GITHUB_CONNECTION)], vec![complete(GITHUB_CONNECTION)]);
    assert_eq!(DashboardPullRequestFilter::default(), DashboardPullRequestFilter::All);
    let selected: Vec<Vec<PrInboxBucket>> = DashboardPullRequestFilter::ORDERED
        .into_iter()
        .map(|filter| view.groups_for(filter).map(|group| group.bucket).collect())
        .collect();
    assert_eq!(
        selected,
        vec![
            vec![PrInboxBucket::ReviewRequested, PrInboxBucket::Authored],
            vec![PrInboxBucket::ReviewRequested],
            vec![PrInboxBucket::Authored],
        ]
    );
}

#[test]
fn rows_carry_provider_web_urls_and_account_logins() {
    let view = DashboardPullRequests::build(
        page(
            PrInboxBucket::ReviewRequested,
            vec![row(GITHUB_CONNECTION, GITHUB_REPOSITORY, PULL_REQUEST_NUMBER, "github")],
            vec![complete(GITHUB_CONNECTION)],
        ),
        page(
            PrInboxBucket::Authored,
            vec![row(GITLAB_CONNECTION, GITLAB_REPOSITORY, PULL_REQUEST_NUMBER, "gitlab")],
            vec![complete(GITLAB_CONNECTION)],
        ),
        HiddenByFilter::NotFiltered,
        &both_listing(),
    )
    .expect("dashboard view");
    assert!(view.shows_account_login);
    let accounts: Vec<DashboardPullRequestAccount> = view
        .groups
        .iter()
        .flat_map(|group| group.rows.iter())
        .map(|row| row.account.clone())
        .collect();
    assert_eq!(
        accounts,
        vec![
            DashboardPullRequestAccount::Connected {
                login: GITHUB_LOGIN.to_owned(),
                web_url: GITHUB_PULL_URL.to_owned(),
            },
            DashboardPullRequestAccount::Connected {
                login: GITLAB_LOGIN.to_owned(),
                web_url: GITLAB_MERGE_URL.to_owned(),
            },
        ]
    );
    let first = &view.groups[0].rows[0];
    assert_eq!(first.updated_at, Some(UPDATED_AT));
    assert_eq!(first.inbox_row.pull_request.review_decision, Some(PrReviewDecision::Approved));
    assert_eq!(first.inbox_row.repository_full_path, GITHUB_REPOSITORY);
}

#[test]
fn single_account_hides_login_and_non_positive_timestamps_are_dropped() {
    let mut stale = row(GITHUB_CONNECTION, GITHUB_REPOSITORY, PULL_REQUEST_NUMBER, "stale");
    stale.pull_request.provider_updated_at = Some(0);
    let view = DashboardPullRequests::build(
        page(PrInboxBucket::ReviewRequested, vec![stale], vec![complete(GITHUB_CONNECTION)]),
        page(PrInboxBucket::Authored, Vec::new(), vec![complete(GITHUB_CONNECTION)]),
        HiddenByFilter::NotFiltered,
        &github_listing(),
    )
    .expect("dashboard view");
    assert!(!view.shows_account_login);
    assert_eq!(view.groups[0].rows.len(), 1);
    assert_eq!(view.groups[0].rows[0].updated_at, None);
    assert!(view.groups[1].shows_empty_line());
}

#[test]
fn row_from_an_unavailable_account_has_no_login_or_web_url() {
    let mut accounts = github_listing();
    accounts.unavailable.push(unavailable(UNAVAILABLE_CONNECTION));
    let view = DashboardPullRequests::build(
        page(
            PrInboxBucket::ReviewRequested,
            vec![row(UNAVAILABLE_CONNECTION, GITHUB_REPOSITORY, PULL_REQUEST_NUMBER, "locked")],
            vec![complete(UNAVAILABLE_CONNECTION)],
        ),
        page(PrInboxBucket::Authored, Vec::new(), vec![complete(GITHUB_CONNECTION)]),
        HiddenByFilter::NotFiltered,
        &accounts,
    )
    .expect("dashboard view");
    let rows = &view.groups[0].rows;
    assert_eq!(rows.len(), 1);
    assert!(matches!(rows[0].account, DashboardPullRequestAccount::Unavailable { .. }));
    assert_eq!(rows[0].number, u64::try_from(PULL_REQUEST_NUMBER).expect("number"));
    assert_eq!(rows[0].inbox_row.connection_id, UNAVAILABLE_CONNECTION);
}

#[test]
fn unavailable_self_hosted_gitlab_row_links_to_its_merge_request_through_a_sibling_account() {
    let mut sibling = account(SELF_HOSTED_GITLAB_CONNECTION, ProviderKind::GitLab, GITLAB_LOGIN);
    sibling.deployment = ProviderDeployment::SelfHosted;
    sibling.api_origin = format!("https://{SELF_HOSTED_GITLAB_HOST}/api/v4");
    sibling.web_origin = format!("https://{SELF_HOSTED_GITLAB_HOST}");
    let mut accounts = listing(vec![sibling]);
    accounts.unavailable.push(unavailable(UNAVAILABLE_CONNECTION));
    let mut locked = row(UNAVAILABLE_CONNECTION, GITLAB_REPOSITORY, PULL_REQUEST_NUMBER, "locked");
    locked.provider_kind = ProviderKind::GitLab;
    locked.provider_host = SELF_HOSTED_GITLAB_HOST.to_owned();
    let view = DashboardPullRequests::build(
        page(PrInboxBucket::ReviewRequested, vec![locked], vec![complete(UNAVAILABLE_CONNECTION)]),
        page(PrInboxBucket::Authored, Vec::new(), vec![complete(UNAVAILABLE_CONNECTION)]),
        HiddenByFilter::NotFiltered,
        &accounts,
    )
    .expect("dashboard view");
    let rows = &view.groups[0].rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].account,
        DashboardPullRequestAccount::Unavailable {
            web_url: Some(SELF_HOSTED_MERGE_URL.to_owned())
        }
    );
}

#[test]
fn page_for_the_wrong_bucket_fails() {
    let error = DashboardPullRequests::build(
        page(PrInboxBucket::Authored, Vec::new(), vec![complete(GITHUB_CONNECTION)]),
        page(PrInboxBucket::Authored, Vec::new(), vec![complete(GITHUB_CONNECTION)]),
        HiddenByFilter::NotFiltered,
        &github_listing(),
    )
    .expect_err("mismatched bucket must fail");
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn initial_sweep_is_needed_until_every_syncable_account_completed() {
    assert!(build_with_states(Vec::new(), Vec::new()).needs_initial_sweep);
    assert!(!build_with_states(vec![complete(GITHUB_CONNECTION)], Vec::new()).needs_initial_sweep);
    let mut never = complete(GITHUB_CONNECTION);
    never.last_complete_at = None;
    assert!(build_with_states(vec![never.clone()], Vec::new()).needs_initial_sweep);
    let skipped = [PrInboxAccountState::ReconnectRequired, PrInboxAccountState::CredentialPending];
    for state in skipped {
        let mut waiting = never.clone();
        waiting.state = state;
        assert!(!build_with_states(vec![waiting], Vec::new()).needs_initial_sweep);
    }
}

#[test]
fn accounts_exist_counts_connected_and_unavailable_accounts() {
    assert!(!accounts_exist(&listing(Vec::new())));
    assert!(accounts_exist(&github_listing()));
    let unavailable_only = ProviderAccountListing {
        accounts: Vec::new(),
        unavailable: vec![unavailable(GITHUB_CONNECTION)],
    };
    assert!(accounts_exist(&unavailable_only));
}

fn changed_event() -> PrInboxChangedEvent {
    PrInboxChangedEvent {
        connection_ids: vec![GITHUB_CONNECTION.to_owned()],
        repositories: vec![PrInboxChangedRepository {
            connection_id: GITHUB_CONNECTION.to_owned(),
            remote_id: format!("{GITHUB_REPOSITORY}-remote"),
        }],
    }
}

#[tokio::test]
async fn watch_sink_delivers_the_latest_change_to_every_subscriber() {
    let (sink, mut first) = PrInboxWatchSink::channel();
    let mut second = sink.subscribe();
    assert!(first.borrow().is_none());
    sink.inbox_changed(changed_event()).expect("event delivered");
    first.changed().await.expect("first notified");
    second.changed().await.expect("second notified");
    assert_eq!(first.borrow_and_update().as_ref(), Some(&changed_event()));
    assert_eq!(second.borrow_and_update().as_ref(), Some(&changed_event()));
}

#[test]
fn watch_sink_fails_when_every_subscriber_is_gone() {
    let (sink, receiver) = PrInboxWatchSink::channel();
    drop(receiver);
    let error = sink.inbox_changed(changed_event()).expect_err("closed channel must fail");
    assert!(matches!(error, Error::Ipc { .. }));
}

#[tokio::test]
async fn environment_opens_a_data_dir_without_tauri() {
    let directory = tempfile::tempdir().expect("data directory");
    let environment = ProviderEnvironment::open(
        &directory.path().join(STORE_DIRECTORY),
        SpendCaller::ManualRefresh,
    )
    .expect("provider environment");
    assert!(!dashboard_pull_request_accounts_exist(&environment).await.expect("accounts"));
    let view = load_dashboard_pull_requests(
        &environment,
        &PrQueryState::Open,
        &dashboard_default_filter(),
    )
    .await
    .expect("dashboard view");
    assert_eq!(view.groups.len(), DASHBOARD_PULL_REQUEST_BUCKETS.len());
    assert!(!view.accounts_exist);
    assert!(view.needs_initial_sweep);
    assert!(view.groups.iter().all(|group| group.rows.is_empty()));
}
