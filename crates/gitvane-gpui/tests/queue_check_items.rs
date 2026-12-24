use std::collections::HashMap;

use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestAccount, DashboardPullRequestCounts, DashboardPullRequestGroup,
    DashboardPullRequestRow, DashboardPullRequests, HiddenByFilter,
};
use gitvane_gpui::model::{QueueKind, QueueTarget, check_items};
use shared_types::PrQueryState;
use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::{PrInboxBucket, PrInboxRow, PrInboxStateCounts};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PullRequestDisplay};

const NOW: i64 = 1_000_000;
const FAILING: u64 = 7;
const PASSING: u64 = 8;
const FAILED_CHECKS: i64 = 2;
const LISTED_ROWS: usize = 2;

fn row(number: u64, ci_failure_count: Option<i64>) -> DashboardPullRequestRow {
    DashboardPullRequestRow {
        number,
        updated_at: Some(NOW),
        account: DashboardPullRequestAccount::Unavailable { web_url: None },
        repository_web_url: None,
        inbox_row: PrInboxRow {
            pull_request: NormalizedPullRequest {
                id: format!("pr-{number}"),
                provider_repository_id: "repository".to_owned(),
                remote_pull_request_id: format!("remote-{number}"),
                number: number as i32,
                title: "Fix the graph".to_owned(),
                state: PrQueryState::Open,
                head_oid: "head".to_owned(),
                fetched_at: NOW,
                base_oid: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: None,
                display: PullRequestDisplay { ci_failure_count, ..PullRequestDisplay::default() },
            },
            ci_status: None,
            additions: None,
            deletions: None,
            changes_count: None,
            change_size_too_large: false,
            is_draft: false,
            connection_id: "connection".to_owned(),
            provider_account_id: "account".to_owned(),
            provider_kind: ProviderKind::GitHub,
            provider_host: "example.test".to_owned(),
            repository_remote_id: "remote-repository".to_owned(),
            repository_full_path: "octo/repo".to_owned(),
        },
    }
}

#[test]
fn failing_check_item_targets_a_review_listing_every_dashboard_row() {
    let loaded = DashboardPullRequests {
        counts: DashboardPullRequestCounts::default(),
        state_counts: PrInboxStateCounts::default(),
        groups: vec![DashboardPullRequestGroup {
            has_more: false,
            bucket: PrInboxBucket::Authored,
            rows: vec![row(FAILING, Some(FAILED_CHECKS)), row(PASSING, None)],
            notice: None,
            account_notices: Vec::new(),
        }],
        account_identities: HashMap::new(),
        shows_account_login: false,
        accounts_exist: true,
        needs_initial_sweep: false,
        complete_since: None,
        hidden_by_filter: HiddenByFilter::NotFiltered,
    };
    let items = check_items(&loaded, NOW);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, QueueKind::ChecksFailing);
    let QueueTarget::PullRequest(target) = &items[0].target else {
        panic!("failing check opens its pull request");
    };
    assert_eq!(target.number, FAILING);
    assert_eq!(target.listed_rows().count(), LISTED_ROWS);
}
