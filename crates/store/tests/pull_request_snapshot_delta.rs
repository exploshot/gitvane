use serde_json::json;
use shared_types::{
    provider::ProviderChangedFile,
    pull_request_snapshot::{
        PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotDelta, SnapshotMark,
        SnapshotResource, SnapshotUpsert,
    },
};

use crate::sql_support::{open_store, scratch};

const HEAD: &str = "aaaa";
const STALE_HEAD: &str = "bbbb";
const CURSOR: &str = "page-2";
const SERVER_AT: i64 = 9;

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

fn file(path: &str) -> ProviderChangedFile {
    serde_json::from_value(json!({ "path": path, "kind": "modified" })).expect("file")
}

fn delta(
    synced_head: &str,
    upserts: &[&str],
    deletes: &[&str],
) -> SnapshotDelta<ProviderChangedFile> {
    SnapshotDelta {
        resource: SnapshotResource::FilesAndDiff,
        synced_head: synced_head.to_owned(),
        mark: SnapshotMark {
            validator: None,
            cursor: Some(CURSOR.to_owned()),
            server_at: SERVER_AT,
        },
        upserts: upserts
            .iter()
            .map(|path| SnapshotUpsert {
                id: (*path).to_owned(),
                provider_version: None,
                body: file(path),
            })
            .collect(),
        deletes: deletes.iter().map(|path| (*path).to_owned()).collect(),
        replace: false,
    }
}

async fn stored_paths(store: &store::SqlStore) -> Vec<String> {
    let mut paths: Vec<String> = store
        .read_pull_request_snapshot_bodies::<ProviderChangedFile>(key())
        .await
        .expect("read")
        .into_iter()
        .map(|file| file.path)
        .collect();
    paths.sort();
    paths
}

#[tokio::test]
async fn delta_applies_upserts_deletes_and_cursor_in_one_commit() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    store
        .commit_snapshot_delta(key(), delta(HEAD, &["a.rs", "b.rs"], &[]), None)
        .await
        .expect("seed");
    assert_eq!(stored_paths(&store).await.len(), 2);

    let committed = store
        .commit_snapshot_delta(key(), delta(HEAD, &["c.rs"], &["a.rs"]), None)
        .await
        .expect("delta");

    assert_eq!(stored_paths(&store).await, ["b.rs", "c.rs"]);
    let state = committed
        .resources
        .iter()
        .find(|state| state.resource == SnapshotResource::FilesAndDiff)
        .expect("resource recorded");
    assert_eq!(state.cursor.as_deref(), Some(CURSOR));
    assert!(!state.complete);
    assert_eq!(state.synced_head.as_deref(), Some(HEAD));
    assert_eq!(state.fetched_at, Some(SERVER_AT));
}

#[tokio::test]
async fn delta_fenced_on_a_stale_head_is_refused_and_writes_nothing() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    store.commit_snapshot_delta(key(), delta(HEAD, &["a.rs"], &[]), None).await.expect("seed");
    let before = stored_paths(&store).await;
    assert_eq!(before.len(), 1);

    let refused =
        store.commit_snapshot_delta(key(), delta(STALE_HEAD, &["b.rs"], &["a.rs"]), None).await;

    assert!(refused.is_err());
    assert_eq!(stored_paths(&store).await, before);
}

#[tokio::test]
async fn delta_whose_upsert_id_differs_from_the_body_is_refused() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    let mut mismatched = delta(HEAD, &["a.rs"], &[]);
    mismatched.upserts[0].id = "other.rs".to_owned();

    let refused = store.commit_snapshot_delta(key(), mismatched, None).await;

    assert!(refused.is_err());
    assert!(stored_paths(&store).await.is_empty());
}
