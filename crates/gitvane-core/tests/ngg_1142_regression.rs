use std::time::Instant;

use gitvane_core::issue_trackers::{
    CachedIssueList, IssueListCache, IssueListInsert, IssueListKey,
};
use providers::issue_tracker::TrackerIssueQuery;

const GENERATION_REQUEST_COUNT: usize = 128;

fn key(connection_id: &str) -> IssueListKey {
    (
        "/repo".to_owned(),
        connection_id.to_owned(),
        format!("https://{connection_id}.example/"),
        "NGG".to_owned(),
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

#[tokio::test]
async fn older_failed_request_cannot_remove_a_newer_cached_response() {
    let cache = IssueListCache::default();
    let key = key("connection-a");
    let generation = cache.begin_request("connection-a").await.expect("request begins");
    let older_version = cache.next_request_version().expect("version allocates");
    let newer_version = cache.next_request_version().expect("version allocates");
    assert!(matches!(
        cache
            .insert_if_current(key.clone(), "connection-a", generation, cached(newer_version, 200))
            .await,
        IssueListInsert::Inserted
    ));

    cache.remove_if_current(&key, "connection-a", generation, older_version).await;

    let retained = cache.get(&key).await.expect("newer page remains cached");
    assert_eq!(retained.request_version, newer_version);
}

#[tokio::test]
async fn invalidating_one_connection_keeps_other_pages_and_rejects_its_old_request() {
    let cache = IssueListCache::default();
    let key_a = key("connection-a");
    let key_b = key("connection-b");
    let generation_a = cache.begin_request("connection-a").await.expect("request begins");
    let generation_b = cache.begin_request("connection-b").await.expect("request begins");
    let request_a = cache.next_request_version().expect("version allocates");
    let request_b = cache.next_request_version().expect("version allocates");
    for (key, connection_id, generation, request_version) in [
        (&key_a, "connection-a", generation_a, request_a),
        (&key_b, "connection-b", generation_b, request_b),
    ] {
        assert!(matches!(
            cache
                .insert_if_current(
                    key.clone(),
                    connection_id,
                    generation,
                    cached(request_version, request_version),
                )
                .await,
            IssueListInsert::Inserted
        ));
    }

    cache.invalidate_connection("connection-b").await.expect("connection invalidates");

    assert!(cache.get(&key_a).await.is_some());
    assert!(cache.get(&key_b).await.is_none());
    assert_eq!(cache.generation("connection-a").await, Some(generation_a));
    assert!(matches!(
        cache
            .insert_if_current(key_b, "connection-b", generation_b, cached(request_b + 1, 300),)
            .await,
        IssueListInsert::Invalidated
    ));
}

#[tokio::test]
async fn invalidated_issue_list_connections_retire_generation_records() {
    let cache = IssueListCache::default();
    let connection_ids = (0..GENERATION_REQUEST_COUNT)
        .map(|index| format!("connection-{index}"))
        .collect::<Vec<_>>();
    let population = connection_ids.len();
    assert!(population >= 1);

    for connection_id in &connection_ids {
        cache.begin_request(connection_id).await.expect("request begins");
        cache.invalidate_connection(connection_id).await.expect("connection invalidates");
    }

    assert_eq!(cache.tracked_generation_count().await, 0);
}

#[tokio::test]
async fn reconnected_issue_list_rejects_an_old_generation() {
    let cache = IssueListCache::default();
    let key = key("connection-a");
    let old_generation = cache.begin_request("connection-a").await.expect("request begins");
    cache.invalidate_connection("connection-a").await.expect("connection invalidates");
    let new_generation = cache.begin_request("connection-a").await.expect("request begins again");
    assert_ne!(old_generation, new_generation);
    let version = cache.next_request_version().expect("version allocates");
    assert!(matches!(
        cache.insert_if_current(key, "connection-a", old_generation, cached(version, 100)).await,
        IssueListInsert::Invalidated
    ));
}
