use shared_errors::Error;
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotResource, SnapshotResourceState,
};

use crate::sql_support::{open_store, scratch};

const HEAD: &str = "aaaa";
const OTHER_HEAD: &str = "bbbb";
const VALIDATOR: &str = "etag-1";

fn key() -> PullRequestSnapshotKey {
    PullRequestSnapshotKey { provider_repository_id: "repository".to_owned(), number: 7 }
}

fn manifest() -> PullRequestSnapshotManifest {
    PullRequestSnapshotManifest {
        key: key(),
        provider_account_id: "account".to_owned(),
        head_oid: HEAD.to_owned(),
        base_oid: None,
        pinned_at: 1,
        resources: Vec::new(),
        pinned: true,
        opened_at: 1,
    }
}

fn complete(resource: SnapshotResource) -> SnapshotResourceState {
    SnapshotResourceState {
        validator: Some(VALIDATOR.to_owned()),
        fetched_at: Some(2),
        complete: true,
        ..SnapshotResourceState::pending(resource)
    }
}

#[tokio::test]
async fn recorded_resources_round_trip_and_gate_offline_availability() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    for resource in SnapshotResource::ALL {
        store
            .record_pull_request_snapshot_resource(key(), complete(resource), HEAD.to_owned())
            .await
            .expect("record");
    }
    let stored = store.read_pull_request_snapshot(key()).await.expect("read").expect("pinned");
    assert_eq!(stored.resources.len(), SnapshotResource::ALL.len());
    assert!(stored.resources.iter().all(|state| state.validator.as_deref() == Some(VALIDATOR)));
    assert!(stored.available_offline(HEAD));
    assert!(!stored.available_offline(OTHER_HEAD));
}

#[tokio::test]
async fn head_mismatch_is_typed_and_leaves_the_manifest_unchanged() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    let refused = store
        .record_pull_request_snapshot_resource(
            key(),
            complete(SnapshotResource::Metadata),
            OTHER_HEAD.to_owned(),
        )
        .await;
    assert!(matches!(
        refused,
        Err(Error::SnapshotHeadMismatch { ref expected, ref found })
            if expected == OTHER_HEAD && found == HEAD
    ));
    let stored = store.read_pull_request_snapshot(key()).await.expect("read").expect("pinned");
    assert!(stored.resources.is_empty());
}

#[tokio::test]
async fn recording_without_a_manifest_is_a_typed_not_pinned_error() {
    let directory = scratch();
    let store = open_store(directory.path());
    let refused = store
        .record_pull_request_snapshot_resource(
            key(),
            complete(SnapshotResource::Metadata),
            HEAD.to_owned(),
        )
        .await;
    assert!(matches!(refused, Err(Error::RecordNotFound { .. })));
}

fn numbered_key(number: u64) -> PullRequestSnapshotKey {
    PullRequestSnapshotKey { number, ..key() }
}

fn unpinned_manifest(number: u64, opened_at: i64) -> PullRequestSnapshotManifest {
    PullRequestSnapshotManifest {
        key: numbered_key(number),
        pinned: false,
        opened_at,
        ..manifest()
    }
}

#[tokio::test]
async fn pinning_protects_a_snapshot_from_eviction_and_unpinning_releases_it() {
    let directory = scratch();
    let store = open_store(directory.path());
    store.cache_pull_request_snapshot(unpinned_manifest(1, 1)).await.expect("cache");
    store.cache_pull_request_snapshot(unpinned_manifest(2, 1)).await.expect("cache");
    assert_eq!(store.list_pull_request_snapshots("repository".to_owned()).await.unwrap().len(), 2);

    let pinned = store.set_pull_request_snapshot_pinned(numbered_key(1), true).await.expect("pin");
    assert!(pinned.pinned);
    let protected = store.evict_pull_request_snapshot(numbered_key(1), 1).await.expect("evict");
    let evicted = store.evict_pull_request_snapshot(numbered_key(2), 1).await.expect("evict");
    assert_eq!(protected, store::SnapshotEvictionOutcome::Protected);
    assert_eq!(evicted, store::SnapshotEvictionOutcome::Evicted);
    assert!(store.read_pull_request_snapshot(numbered_key(1)).await.unwrap().is_some());
    assert!(store.read_pull_request_snapshot(numbered_key(2)).await.unwrap().is_none());

    let unpinned =
        store.set_pull_request_snapshot_pinned(numbered_key(1), false).await.expect("unpin");
    assert!(!unpinned.pinned);
    let released = store.evict_pull_request_snapshot(numbered_key(1), 1).await.expect("evict");
    assert_eq!(released, store::SnapshotEvictionOutcome::Evicted);
}

#[tokio::test]
async fn touching_a_snapshot_moves_its_last_opened_order_and_stales_a_planned_eviction() {
    let directory = scratch();
    let store = open_store(directory.path());
    store.cache_pull_request_snapshot(unpinned_manifest(1, 1)).await.expect("cache");
    store.cache_pull_request_snapshot(unpinned_manifest(2, 2)).await.expect("cache");
    let before = store.list_pull_request_snapshots("repository".to_owned()).await.unwrap();
    assert_eq!(before.len(), 2);
    let oldest_before = before.iter().min_by_key(|manifest| manifest.opened_at).unwrap();
    assert_eq!(oldest_before.key, numbered_key(1));

    let touched = store.touch_pull_request_snapshot(numbered_key(1), 3).await.expect("touch");
    assert_eq!(touched.opened_at, 3);
    let after = store.list_pull_request_snapshots("repository".to_owned()).await.unwrap();
    assert_eq!(after.len(), 2);
    let oldest_after = after.iter().min_by_key(|manifest| manifest.opened_at).unwrap();
    assert_eq!(oldest_after.key, numbered_key(2));

    let stale = store.evict_pull_request_snapshot(numbered_key(1), 1).await.expect("evict");
    assert_eq!(stale, store::SnapshotEvictionOutcome::Protected);
    assert!(store.read_pull_request_snapshot(numbered_key(1)).await.unwrap().is_some());
}

#[tokio::test]
async fn pinning_or_touching_an_uncached_snapshot_is_a_typed_not_found_error() {
    let directory = scratch();
    let store = open_store(directory.path());
    let pinned = store.set_pull_request_snapshot_pinned(key(), true).await;
    let touched = store.touch_pull_request_snapshot(key(), 1).await;
    assert!(matches!(pinned, Err(Error::RecordNotFound { .. })));
    assert!(matches!(touched, Err(Error::RecordNotFound { .. })));
}
