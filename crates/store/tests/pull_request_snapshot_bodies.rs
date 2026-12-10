use std::collections::HashSet;

use serde_json::json;
use shared_types::{
    CommitNode,
    provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment},
    pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest},
};
use store::SqlStore;

use crate::sql_support::{open_store, scratch};

fn key() -> PullRequestSnapshotKey {
    PullRequestSnapshotKey { provider_repository_id: "repository".to_owned(), number: 7 }
}

fn manifest() -> PullRequestSnapshotManifest {
    PullRequestSnapshotManifest {
        key: key(),
        provider_account_id: "account".to_owned(),
        head_oid: "aaaa".to_owned(),
        base_oid: None,
        pinned_at: 1,
        resources: Vec::new(),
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
        .upsert_pull_request_snapshot_bodies(key(), vec![comment("c1"), comment("c2")])
        .await
        .expect("comments");
    store
        .upsert_pull_request_snapshot_bodies(key(), vec![check("k1"), check("k2")])
        .await
        .expect("checks");
    store
        .upsert_pull_request_snapshot_bodies(key(), vec![file("a.rs"), file("b.rs")])
        .await
        .expect("files");
    store
        .upsert_pull_request_snapshot_bodies(key(), vec![commit("o1"), commit("o2")])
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
    store.upsert_pull_request_snapshot_bodies(key(), vec![check("k1")]).await.expect("first");
    store.upsert_pull_request_snapshot_bodies(key(), vec![check("k1")]).await.expect("second");
    let stored =
        store.read_pull_request_snapshot_bodies::<ProviderCheck>(key()).await.expect("read");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, "k1");
}

#[tokio::test]
async fn pruning_removes_ids_absent_from_the_full_listing() {
    let directory = scratch();
    let store = open_store(directory.path());
    store
        .upsert_pull_request_snapshot_bodies(
            key(),
            vec![comment("c1"), comment("c2"), comment("c3")],
        )
        .await
        .expect("upsert");
    let pruned = store
        .prune_pull_request_snapshot_bodies::<ProviderReviewComment>(key(), ids(&["c1", "c3"]))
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
async fn unpinning_deletes_every_body_record() {
    let directory = scratch();
    let store = open_store(directory.path());
    store.pin_pull_request_snapshot(manifest()).await.expect("pin");
    let seeded = seed_all(&store).await;
    let before = population(&store).await;
    assert!(before > 0);
    assert_eq!(before, seeded);
    assert!(store.unpin_pull_request_snapshot(key()).await.expect("unpin"));
    assert_eq!(population(&store).await, 0);
}

#[tokio::test]
async fn bodies_of_other_pull_requests_survive_a_delete() {
    let directory = scratch();
    let store = open_store(directory.path());
    let other = PullRequestSnapshotKey { number: 8, ..key() };
    store.upsert_pull_request_snapshot_bodies(key(), vec![file("a.rs")]).await.expect("first");
    store
        .upsert_pull_request_snapshot_bodies(other.clone(), vec![file("a.rs")])
        .await
        .expect("other");
    store.delete_pull_request_snapshot_bodies(key()).await.expect("delete");
    let survivors =
        store.read_pull_request_snapshot_bodies::<ProviderChangedFile>(other).await.expect("read");
    assert_eq!(survivors.len(), 1);
}
