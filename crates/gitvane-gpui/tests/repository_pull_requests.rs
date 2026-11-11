use std::collections::HashSet;

use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, NotLinkedReason, RepositoryPullRequests,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    CiInsightsBody, RepositoryPullRequestsBody, RepositoryPullRequestsModel,
};
use shared_types::PrQueryState;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrCacheFreshness, PrPageResponse, PrReviewDecision, PullRequestDisplay,
};
use shared_types::{
    CiCheckTrend, CiDurationPoint, CiInsights, CiInsightsReport, CiInsightsUnavailableReason,
    CiSlowJob, StaleRemoteUrl,
};

const NOW: i64 = 1_000_000;
const UPDATED_SECONDS_AGO: i64 = 7_200;
const FULL_PATH: &str = "octo/widgets";
const CONNECTION: &str = "connection";
const NUMBER_FIRST: i32 = 7;
const NUMBER_SECOND: i32 = 9;
const CI_LABEL: &str = "passing";
const STALE_FROM: &str = "octo/old";
const BRANCH: &str = "main";
const CHECK_NAME: &str = "unit";
const JOB_NAME: &str = "build";
const JOB_SECONDS: u64 = 95;
const OBSERVED_ATTEMPTS: u32 = 12;
const OBSERVED_HEADS: u32 = 4;
const FLAKE_PERCENT: u32 = 25;
const EXPECTED_ROWS: usize = 2;
const NOT_LINKED_REASONS: [NotLinkedReason; 6] = [
    NotLinkedReason::Unavailable,
    NotLinkedReason::RemoteSession,
    NotLinkedReason::UnrecognizedRemotes,
    NotLinkedReason::UnconnectedHost,
    NotLinkedReason::UnconnectedAccount,
    NotLinkedReason::UnverifiedCandidate,
];
const CI_REASONS: [CiInsightsUnavailableReason; 5] = [
    CiInsightsUnavailableReason::RepositoryUnavailable,
    CiInsightsUnavailableReason::RemoteSession,
    CiInsightsUnavailableReason::ProviderUnavailable,
    CiInsightsUnavailableReason::NoCheckHistory,
    CiInsightsUnavailableReason::HistoryIncomplete,
];

fn repository() -> ProviderRepository {
    ProviderRepository {
        connection_id: CONNECTION.to_owned(),
        remote_id: "remote".to_owned(),
        full_path: FULL_PATH.to_owned(),
        web_url: "https://example.test/octo/widgets".to_owned(),
        can_write: true,
    }
}

fn pull_request(number: i32, draft: bool) -> NormalizedPullRequest {
    NormalizedPullRequest {
        id: format!("pr-{number}"),
        provider_repository_id: "repo".to_owned(),
        remote_pull_request_id: format!("remote-{number}"),
        number,
        title: format!("Change {number}"),
        state: PrQueryState::Open,
        head_oid: "head".to_owned(),
        fetched_at: NOW,
        base_oid: None,
        author: Some("octo".to_owned()),
        labels: None,
        review_decision: Some(PrReviewDecision::Approved),
        provider_updated_at: Some(NOW - UPDATED_SECONDS_AGO),
        display: PullRequestDisplay {
            draft: Some(draft),
            ci_rollup: Some(CI_LABEL.to_owned()),
            ..PullRequestDisplay::default()
        },
    }
}

fn linked(truncated: bool, stale: bool) -> RepositoryPullRequests {
    RepositoryPullRequests::Linked(Box::new(LinkedPullRequests {
        repository: repository(),
        stale_remote_url: stale.then(|| StaleRemoteUrl {
            remote_full_path: STALE_FROM.to_owned(),
            current_full_path: FULL_PATH.to_owned(),
        }),
        page: PrPageResponse {
            items: vec![pull_request(NUMBER_FIRST, true), pull_request(NUMBER_SECOND, false)],
            page: 0,
            limit: 50,
            returned: EXPECTED_ROWS,
            truncated,
            freshness: PrCacheFreshness::Fresh { fetched_at: NOW },
            provider_account_id: "account".to_owned(),
            needs_fact_refresh: false,
        },
    }))
}

fn report() -> CiInsights {
    CiInsights::Ready(CiInsightsReport {
        repository_id: "repo".to_owned(),
        branch: BRANCH.to_owned(),
        observed_attempts: OBSERVED_ATTEMPTS,
        checks: vec![CiCheckTrend {
            name: CHECK_NAME.to_owned(),
            observed_heads: OBSERVED_HEADS,
            flaky_heads: 1,
            flake_rate_percent: Some(FLAKE_PERCENT),
            duration_trend: vec![CiDurationPoint {
                head_oid: "head".to_owned(),
                completed_at_seconds: NOW - UPDATED_SECONDS_AGO,
                duration_seconds: JOB_SECONDS,
            }],
        }],
        slowest_jobs: vec![CiSlowJob {
            name: JOB_NAME.to_owned(),
            head_oid: "head".to_owned(),
            duration_seconds: JOB_SECONDS,
        }],
    })
}

#[test]
fn linked_rows_carry_reference_pills_and_notices() {
    let mut model = RepositoryPullRequestsModel::default();
    model.apply_loaded(&linked(true, true), NOW);
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body expected");
    };
    assert_eq!(view.rows.len(), EXPECTED_ROWS);
    assert!(view.truncated);
    let stale = view.stale_remote.clone().expect("stale remote line");
    assert!(stale.contains(STALE_FROM) && stale.contains(FULL_PATH));
    let first = &view.rows[0];
    assert_eq!(first.reference, format!("{FULL_PATH} #{NUMBER_FIRST}"));
    assert_eq!(first.number, u64::from(NUMBER_FIRST.unsigned_abs()));
    assert!(first.pills.iter().any(|pill| pill.label == copy::PR_DRAFT));
    assert!(first.pills.iter().any(|pill| pill.label == CI_LABEL));
    assert!(!view.rows[1].pills.iter().any(|pill| pill.label == copy::PR_DRAFT));
    let keys: HashSet<_> = view.rows.iter().map(|row| row.key.clone()).collect();
    assert_eq!(keys.len(), EXPECTED_ROWS);
}

#[test]
fn not_linked_reasons_have_distinct_copy() {
    let lines: HashSet<_> = NOT_LINKED_REASONS
        .iter()
        .map(|reason| {
            let mut model = RepositoryPullRequestsModel::default();
            model.apply_loaded(&RepositoryPullRequests::NotLinked(*reason), NOW);
            let Some(RepositoryPullRequestsBody::Notice { detail, .. }) = model.body() else {
                panic!("notice body expected");
            };
            detail.clone().expect("reason detail")
        })
        .collect();
    assert_eq!(lines.len(), NOT_LINKED_REASONS.len());
}

#[test]
fn selecting_a_row_requires_a_linked_repository() {
    let mut model = RepositoryPullRequestsModel::default();
    model.apply_loaded(&RepositoryPullRequests::Local(Vec::new()), NOW);
    assert!(model.select(u64::from(NUMBER_FIRST.unsigned_abs())).is_none());
    model.apply_loaded(&linked(false, false), NOW);
    let selected = model.select(u64::from(NUMBER_FIRST.unsigned_abs()));
    assert!(selected.is_some());
    assert_eq!(model.ci(), Some(&CiInsightsBody::Loading));
}

#[test]
fn ci_insights_render_sample_checks_and_slowest_jobs() {
    let mut model = RepositoryPullRequestsModel::default();
    model.apply_loaded(&linked(false, false), NOW);
    let number = u64::from(NUMBER_FIRST.unsigned_abs());
    let _ = model.select(number);
    model.apply_ci(number, &report(), NOW);
    let Some(CiInsightsBody::Ready(view)) = model.ci() else {
        panic!("ready ci body expected");
    };
    assert!(view.sample.contains(&OBSERVED_ATTEMPTS.to_string()) && view.sample.contains(BRANCH));
    assert_eq!(view.checks.len(), 1);
    assert!(view.checks[0].flake_rate.contains(&FLAKE_PERCENT.to_string()));
    assert_eq!(view.checks[0].trend.len(), 1);
    assert_eq!(view.slowest.len(), 1);
    assert!(view.slowest[0].duration.contains(&JOB_SECONDS.to_string()));
    model.apply_ci(number + 1, &report(), NOW);
    assert!(matches!(model.ci(), Some(CiInsightsBody::Ready(_))));
}

#[test]
fn ci_unavailable_reasons_have_distinct_copy() {
    let lines: HashSet<_> = CI_REASONS
        .iter()
        .map(|reason| {
            match CiInsightsBody::from_insights(&CiInsights::Unavailable { reason: *reason }, NOW) {
                CiInsightsBody::Notice(line) => line,
                _ => panic!("notice expected"),
            }
        })
        .collect();
    assert_eq!(lines.len(), CI_REASONS.len());
}
