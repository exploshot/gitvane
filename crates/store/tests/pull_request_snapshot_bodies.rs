use std::collections::HashSet;

use serde_json::json;
use shared_types::{
    CommitNode,
    provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment},
    pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest},
};
use store::SqlStore;

use crate::sql_support::{open_store, scratch};

const HEAD: &str = "aaaa";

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

fn comment(id: &str) -> ProviderReviewComment {
    serde_json::from_value(json!({
        "id": id,
        "author": { "login": "reviewer", "kind": null },
        "body": "body",
        "createdAt": "2026-12-10T00:00:00Z",
        "minimized": { "kind": "unspecified" },
        "reactions": []
    }))
    .expect("comment")
}

fn check(id: &str) -> ProviderCheck {
    serde_json::from_value(json!({
        "id": id,
        "name": "build",
        "status": "completed",
        "conclusion": "success",
        "headOid": "aaaa",
        "webUrl": null
    }))
    .expect("check")
}

fn file(path: &str) -> ProviderChangedFile {
    serde_json::from_value(json!({ "path": path, "kind": "modified" })).expect("file")
}

fn commit(sha: &str) -> CommitNode {
    let signature = json!({ "name": "a", "email": "a@a", "timestamp": 1, "offsetMinutes": 0 });
    serde_json::from_value(json!({
        "sha": sha,
        "parents": [],
        "author": signature,
        "committer": signature,
        "summary": "summary"
    }))
    .expect("commit")
}

fn ids(listed: &[&str]) -> HashSet<String> {
    listed.iter().map(|id| (*id).to_owned()).collect()
}

async fn seed_all(store: &SqlStore) -> usize {
    store
        .upsert_pull_request_snapshot_bodies(
            key(),
            HEAD.to_owned(),
            vec![comment("c1"), comment("c2")],
        )
        .await
        .expect("comments");
    store
        .upsert_pull_request_snapshot_bodies(key(), HEAD.to_owned(), vec![check("k1"), check("k2")])
        .await
        .expect("checks");
    store
        .upsert_pull_request_snapshot_bodies(
            key(),
            HEAD.to_owned(),
            vec![file("a.rs"), file("b.rs")],
        )
        .await
        .expect("files");
    store
        .upsert_pull_request_snapshot_bodies(
            key(),
            HEAD.to_owned(),
            vec![commit("o1"), commit("o2")],
        )
        .await
        .expect("commits");
    8
}

async fn population(store: &SqlStore) -> usize {
    let comments = store.read_pull_request_snapshot_bodies::<ProviderReviewComment>(key()).await;
    let checks = store.read_pull_request_snapshot_bodies::<ProviderCheck>(key()).await;
    let files = store.read_pull_request_snapshot_bodies::<ProviderChangedFile>(key()).await;
    let commits = store.read_pull_request_snapshot_bodies::<CommitNode>(key()).await;
    comments.expect("comments").len()
        + checks.expect("checks").len()
        + files.expect("files").len()
        + commits.expect("commits").len()
}

#[tokio::test]
async fn upserting_twice_keeps_one_record_per_stable_id() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    store
        .upsert_pull_request_snapshot_bodies(key(), HEAD.to_owned(), vec![check("k1")])
        .await
        .expect("first");
    store
        .upsert_pull_request_snapshot_bodies(key(), HEAD.to_owned(), vec![check("k1")])
        .await
        .expect("second");
    let stored =
        store.read_pull_request_snapshot_bodies::<ProviderCheck>(key()).await.expect("read");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, "k1");
}

#[tokio::test]
async fn pruning_removes_ids_absent_from_the_full_listing() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    store
        .upsert_pull_request_snapshot_bodies(
            key(),
            HEAD.to_owned(),
            vec![comment("c1"), comment("c2"), comment("c3")],
        )
        .await
        .expect("upsert");
    let pruned = store
        .prune_pull_request_snapshot_bodies::<ProviderReviewComment>(
            key(),
            HEAD.to_owned(),
            ids(&["c1", "c3"]),
        )
        .await
        .expect("prune");
    let stored = store
        .read_pull_request_snapshot_bodies::<ProviderReviewComment>(key())
        .await
        .expect("read");
    assert_eq!(pruned, 1);
    assert_eq!(stored.iter().map(|body| body.id.as_str()).collect::<Vec<_>>(), ["c1", "c3"]);
}

#[tokio::test]
async fn unpinning_keeps_every_body_record() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    let seeded = seed_all(&store).await;
    let before = population(&store).await;
    assert!(before > 0);
    assert_eq!(before, seeded);
    assert!(!store.set_pull_request_snapshot_pinned(key(), false).await.expect("unpin").pinned);
    assert_eq!(population(&store).await, before);
    let stored = store.read_pull_request_snapshot(key()).await.expect("read").expect("cached");
    assert!(!stored.pinned);
}

#[tokio::test]
async fn upserting_after_unpin_still_writes_to_the_cached_snapshot() {
    let directory = scratch();
    let store = open_store(directory.path());
    let cached = store.cache_pull_request_snapshot(manifest()).await.expect("cache");
    store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
    assert!(!store.set_pull_request_snapshot_pinned(key(), false).await.expect("unpin").pinned);
    store
        .upsert_pull_request_snapshot_bodies(key(), HEAD.to_owned(), vec![check("k3")])
        .await
        .expect("upsert");
    let stale = store
        .upsert_pull_request_snapshot_bodies(key(), "bbbb".to_owned(), vec![check("k4")])
        .await;
    let stored =
        store.read_pull_request_snapshot_bodies::<ProviderCheck>(key()).await.expect("read");
    assert!(stale.is_err());
    assert_eq!(stored.len(), 1);
}
