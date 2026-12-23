use std::time::Instant;

use gitvane_core::issue_trackers::{
    CachedIssueList, IssueListCache, IssueListInsert, IssueListKey,
};
use providers::issue_tracker::TrackerIssueQuery;

fn key(connection_id: &str) -> IssueListKey {
    (
        "/repo".to_owned(),
        connection_id.to_owned(),
        format!("https://{connection_id}.example/"),
        "PROJ".to_owned(),
        TrackerIssueQuery::Assigned,
        0,
    )
}

fn cached(request_version: u64, fetched_at_millis: u64) -> CachedIssueList {
    CachedIssueList {
        issues: Vec::new(),
        next_offset: None,
        jira_cursor: None,
        fetched_at_millis,
        fetched_at: Instant::now(),
        request_version,
    }
}

#[tokio::test]
async fn older_issue_page_response_cannot_replace_a_newer_cached_response() {
    let cache = IssueListCache::default();
    let key = key("connection-a");
    let generation = cache.begin_request("connection-a").await.expect("request begins");
    let older_version = cache.next_request_version().expect("version allocates");
    let newer_version = cache.next_request_version().expect("version allocates");

    assert!(matches!(
        cache
            .insert_if_current(key.clone(), "connection-a", generation, cached(newer_version, 200),)
            .await,
        IssueListInsert::Inserted
    ));
    let IssueListInsert::NewerEntry(winner) = cache
        .insert_if_current(key.clone(), "connection-a", generation, cached(older_version, 100))
        .await
    else {
        panic!("older response must observe the newer cache entry");
    };
    assert_eq!(winner.fetched_at_millis, 200);
    let retained = cache.get(&key).await.expect("newer page remains cached");
    assert_eq!(retained.fetched_at_millis, 200);
    assert_eq!(retained.request_version, newer_version);
}
