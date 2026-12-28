use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestAccount, DashboardPullRequests, HiddenByFilter,
};
use shared_types::PrReviewDecision;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderAccountListing, ProviderAccountUnavailable, ProviderAccountView, ProviderDeployment,
    ProviderKind,
};
use shared_types::pull_request_inbox::{
    PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket, PrInboxPage, PrInboxRow,
};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PullRequestDisplay};

const UNAVAILABLE_CONNECTION: &str = "unavailable-connection";
const GITLAB_LOGIN: &str = "tanuki";
const GITHUB_API: &str = "https://api.github.com";
const GITHUB_WEB: &str = "https://github.com";
const GITLAB_API: &str = "https://gitlab.com/api/v4";
const GITLAB_WEB: &str = "https://gitlab.com";
const GITLAB_REPOSITORY: &str = "group/subgroup/repository";
const SELF_HOSTED_GITLAB_HOST: &str = "git.example.test";
const SELF_HOSTED_GITLAB_CONNECTION: &str = "self-hosted-gitlab-connection";
const SELF_HOSTED_MERGE_URL: &str =
    "https://git.example.test/group/subgroup/repository/-/merge_requests/7";
const PULL_REQUEST_NUMBER: i32 = 7;
const UPDATED_AT: i64 = 1_700_000_000;
const COMPLETED_AT: i64 = 1_700_000_100;

fn account(connection_id: &str, kind: ProviderKind, login: &str) -> ProviderAccountView {
    let (api_origin, web_origin) = match kind {
        ProviderKind::GitHub => (GITHUB_API, GITHUB_WEB),
        ProviderKind::GitLab => (GITLAB_API, GITLAB_WEB),
        ProviderKind::Forgejo => ("https://codeberg.org/api/v1", "https://codeberg.org"),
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
        failed_at: None,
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
fn empty_inbox_without_accounts_has_no_failure_notice() -> shared_errors::Result<()> {
    let view = DashboardPullRequests::build(
        page(PrInboxBucket::ReviewRequested, Vec::new(), Vec::new()),
        page(PrInboxBucket::Authored, Vec::new(), Vec::new()),
        HiddenByFilter::NotFiltered,
        &listing(Vec::new()),
    )?;
    assert!(!view.accounts_exist);
    assert_eq!(view.groups.len(), 2);
    for group in &view.groups {
        assert!(group.notice.is_none());
        assert!(group.account_notices.is_empty());
    }
    Ok(())
}
