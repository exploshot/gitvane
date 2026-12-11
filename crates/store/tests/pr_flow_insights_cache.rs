use shared_types::{DurationSample, PrSizeBand, RepositoryPrInsights, SizeReviewRounds};
use store::{get_pr_flow_insights_cache, open_in_memory, put_pr_flow_insights_cache};

const REPOSITORY_ID: &str = "11111111111111111111111111111111";

fn insights() -> RepositoryPrInsights {
    RepositoryPrInsights {
        provider_repository_id: REPOSITORY_ID.to_owned(),
        as_of: 42,
        medium_pr_lines: 200,
        large_pr_lines: 500,
        pull_requests: 1,
        merged_pull_requests: 0,
        closed_pull_requests: 0,
        open_pull_requests: 1,
        time_to_first_review: DurationSample { count: 0, median_seconds: None },
        time_open: DurationSample { count: 1, median_seconds: Some(12) },
        size_review_rounds: vec![SizeReviewRounds {
            size: PrSizeBand::Large,
            pull_requests: 1,
            reviewed_pull_requests: 0,
            review_rounds: 0,
        }],
        sized_pull_requests: 1,
        large_pull_requests: 1,
        open_large_pull_requests: 1,
        large_share_percent: Some(100),
        suggest_split_into_stack: true,
    }
}

pub(crate) fn assert_pr_flow_cache_is_scoped_to_repository_generation_and_revision() {
    let cache = open_in_memory().unwrap();
    let value = insights();
    assert!(!value.size_review_rounds.is_empty());
    assert_eq!(get_pr_flow_insights_cache(&cache, REPOSITORY_ID, 1, 7).unwrap(), None);
    put_pr_flow_insights_cache(&cache, REPOSITORY_ID, 1, 7, &value).unwrap();
    assert_eq!(get_pr_flow_insights_cache(&cache, REPOSITORY_ID, 1, 7).unwrap(), Some(value));
    assert_eq!(get_pr_flow_insights_cache(&cache, REPOSITORY_ID, 2, 7).unwrap(), None);
    assert_eq!(get_pr_flow_insights_cache(&cache, REPOSITORY_ID, 1, 8).unwrap(), None);
    assert_eq!(
        get_pr_flow_insights_cache(&cache, "22222222222222222222222222222222", 1, 7).unwrap(),
        None
    );
}
