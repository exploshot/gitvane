use shared_types::PrSizeBand;
use shared_types::pull_request_change_size::ChangeSizeStatus;
use store::{CommitOid, PullRequestFacts, PullRequestRecord, PullRequestState, RecordId};
use workspace_runtime::pr_flow_insights::{compute, load_by_repository_identity};

const REPOSITORY_ID: &str = "11111111111111111111111111111111";
const HEAD_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn record(number: i32, state: PullRequestState, facts: PullRequestFacts) -> PullRequestRecord {
    PullRequestRecord {
        id: RecordId::parse(&format!("{number:032x}")).unwrap(),
        provider_repository_id: RecordId::parse(REPOSITORY_ID).unwrap(),
        remote_pull_request_id: number.to_string(),
        number,
        title: format!("PR {number}"),
        state,
        head_oid: CommitOid::parse(HEAD_OID).unwrap(),
        fetched_at: 500,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts,
        display: Default::default(),
    }
}

pub(crate) fn assert_merged_closed_and_open_prs_have_distinct_duration_and_size_samples() {
    let records = vec![
        record(
            1,
            PullRequestState::Merged,
            PullRequestFacts {
                created_at: Some(100),
                closed_at: Some(400),
                first_review_at: Some(200),
                review_rounds: Some(3),
                additions: Some(400),
                deletions: Some(200),
                ..Default::default()
            },
        ),
        record(
            2,
            PullRequestState::Closed,
            PullRequestFacts {
                created_at: Some(100),
                closed_at: Some(300),
                first_review_at: Some(150),
                review_rounds: Some(2),
                additions: Some(200),
                deletions: Some(50),
                ..Default::default()
            },
        ),
        record(
            3,
            PullRequestState::Open,
            PullRequestFacts {
                created_at: Some(200),
                review_rounds: Some(0),
                additions: Some(10),
                deletions: Some(20),
                ..Default::default()
            },
        ),
        record(
            4,
            PullRequestState::Open,
            PullRequestFacts {
                created_at: Some(300),
                additions: Some(500),
                deletions: Some(10),
                ..Default::default()
            },
        ),
    ];
    assert!(records.len() >= 3);
    let insights = compute(REPOSITORY_ID, &records).unwrap();
    assert_eq!(insights.pull_requests, 4);
    assert_eq!(insights.merged_pull_requests, 1);
    assert_eq!(insights.closed_pull_requests, 1);
    assert_eq!(insights.open_pull_requests, 2);
    assert_eq!(insights.time_to_first_review.count, 2);
    assert_eq!(insights.time_to_first_review.median_seconds, Some(75));
    assert_eq!(insights.time_open.count, 4);
    assert_eq!(insights.time_open.median_seconds, Some(250));
    assert!(insights.size_review_rounds.len() >= 3);
    assert_eq!(insights.size_review_rounds[0].reviewed_pull_requests, 0);
    let large = &insights.size_review_rounds[2];
    assert_eq!(large.size, PrSizeBand::Large);
    assert_eq!(large.pull_requests, 2);
    assert_eq!(large.reviewed_pull_requests, 1);
    assert_eq!(large.review_rounds, 3);
    assert_eq!(insights.large_share_percent, Some(50));
    assert_eq!(insights.open_large_pull_requests, 1);
    assert!(insights.suggest_split_into_stack);
}

pub(crate) fn assert_missing_review_and_size_facts_do_not_become_zero_measurements() {
    let records = vec![record(1, PullRequestState::Open, PullRequestFacts::default())];
    assert!(!records.is_empty());
    let insights = compute(REPOSITORY_ID, &records).unwrap();
    assert_eq!(insights.time_to_first_review.count, 0);
    assert_eq!(insights.time_to_first_review.median_seconds, None);
    assert_eq!(insights.time_open.count, 0);
    assert_eq!(insights.large_share_percent, None);
    assert!(!insights.suggest_split_into_stack);
}

pub(crate) fn assert_oversized_diff_is_counted_as_large_without_line_totals() {
    let records = vec![record(
        1,
        PullRequestState::Open,
        PullRequestFacts {
            change_size_status: Some(ChangeSizeStatus::TooLarge),
            change_size_head_oid: Some(CommitOid::parse(HEAD_OID).unwrap()),
            ..Default::default()
        },
    )];
    assert!(!records.is_empty());
    let insights = compute(REPOSITORY_ID, &records).unwrap();
    assert_eq!(insights.large_pull_requests, 1);
    assert_eq!(insights.large_share_percent, Some(100));
}

#[tokio::test]
async fn locked_merge_requests_count_as_open_for_flow_metrics() {
    let records = vec![record(
        1,
        PullRequestState::Locked,
        PullRequestFacts {
            created_at: Some(100),
            additions: Some(500),
            deletions: Some(10),
            ..Default::default()
        },
    )];
    assert!(!records.is_empty());
    let insights = compute(REPOSITORY_ID, &records).unwrap();
    assert_eq!(insights.pull_requests, records.len() as u64);
    assert_eq!(
        insights.merged_pull_requests + insights.closed_pull_requests + insights.open_pull_requests,
        insights.pull_requests
    );
    assert_eq!(insights.open_pull_requests, 1);
    assert_eq!(insights.time_open.count, 1);
    assert_eq!(insights.time_open.median_seconds, Some(400));
    assert_eq!(insights.open_large_pull_requests, 1);
    assert!(insights.suggest_split_into_stack);
}

#[tokio::test]
#[cfg(unix)]
async fn admitted_identity_read_does_not_reopen_a_retargeted_path() {
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(&directory.path().join("sql")).unwrap();
    let (cache, _) =
        store::open_cache_store(&directory.path().join("cache"), &store::CacheInstance::gui())
            .unwrap();
    let invalid = load_by_repository_identity(std::path::Path::new(""), &sql, &cache).await;
    assert!(matches!(invalid, Err(shared_errors::Error::Validation { .. })));
    let admitted = directory.path().join("admitted.git");
    let replaced = directory.path().join("replaced.git");
    let selected = directory.path().join("selected.git");
    std::fs::create_dir(&admitted).unwrap();
    std::fs::create_dir(&replaced).unwrap();
    std::os::unix::fs::symlink(&admitted, &selected).unwrap();
    let identity = selected.canonicalize().unwrap();
    std::fs::remove_file(&selected).unwrap();
    std::os::unix::fs::symlink(&replaced, &selected).unwrap();
    let state = load_by_repository_identity(&identity, &sql, &cache).await.unwrap();
    assert!(matches!(
        state,
        shared_types::RepositoryPrInsightsState::Unavailable {
            reason: shared_types::PrInsightsUnavailableReason::ProviderLink,
        }
    ));
}
