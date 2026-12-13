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
