use crate::sql_support::{open_store, scratch};
use serde_json::json;
use shared_types::{
    CommitNode,
    provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment},
    pull_request_snapshot::{
        PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotDelta, SnapshotMark,
        SnapshotUpsert,
    },
};
use store::{SnapshotBody, SqlStore};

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

async fn seed<T: SnapshotBody + Send + 'static>(store: &SqlStore, bodies: Vec<T>) {
    let delta = SnapshotDelta {
        resource: T::RESOURCE,
        synced_head: HEAD.to_owned(),
        mark: SnapshotMark { validator: None, cursor: None, server_at: 1 },
        upserts: bodies
            .into_iter()
            .map(|body| SnapshotUpsert {
                id: body.stable_id().to_owned(),
                provider_version: None,
                body,
            })
            .collect(),
        deletes: Vec::new(),
        replace: false,
    };
    store.commit_snapshot_delta(key(), delta, None).await.expect("seed");
}

async fn seed_all(store: &SqlStore) -> usize {
    seed(store, vec![comment("c1"), comment("c2")]).await;
    seed(store, vec![check("k1"), check("k2")]).await;
    seed(store, vec![file("a.rs"), file("b.rs")]).await;
    seed(store, vec![commit("o1"), commit("o2")]).await;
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
async fn snapshot_revision_changes_keep_incremental_bodies_and_pins_but_invalidate_checks() {
    let directory = scratch();
    let store = open_store(directory.path());
    for change_base in [false, true] {
        store.cache_pull_request_snapshot(manifest()).await.expect("cache");
        store.set_pull_request_snapshot_pinned(key(), true).await.expect("pin");
        seed::<ProviderReviewComment>(&store, Vec::new()).await;
        seed::<ProviderCheck>(&store, Vec::new()).await;
        seed::<ProviderChangedFile>(&store, Vec::new()).await;
        seed::<CommitNode>(&store, Vec::new()).await;
        let empty = store.pull_request_snapshot_body_bytes(key()).await.expect("empty bytes");
        seed(&store, vec![check("k1"), check("k2")]).await;
        let check_bytes =
            store.pull_request_snapshot_body_bytes(key()).await.expect("check bytes") - empty;
        seed_all(&store).await;
        let before = population(&store).await;
        assert_eq!(before, 8);
        let bytes = store.pull_request_snapshot_body_bytes(key()).await.expect("seeded bytes");
        assert!(bytes > empty);
        store.cache_pull_request_snapshot(manifest()).await.expect("same revision");
        assert_eq!(population(&store).await, before);
        assert_eq!(store.pull_request_snapshot_body_bytes(key()).await.expect("same bytes"), bytes);
        let mut next = manifest();
        if change_base {
            next.base_oid = Some("bbbb".to_owned());
        } else {
            next.head_oid = "bbbb".to_owned();
        }
        assert!(
            store.cache_pull_request_snapshot(next.clone()).await.expect("changed revision").pinned
        );
        let comments = store
            .read_pull_request_snapshot_bodies::<ProviderReviewComment>(key())
            .await
            .expect("retained comments");
        assert_eq!(
            serde_json::to_value(&comments).expect("comments"),
            json!([comment("c1"), comment("c2")])
        );
        let files = store
            .read_pull_request_snapshot_bodies::<ProviderChangedFile>(key())
            .await
            .expect("retained files");
        let commits = store
            .read_pull_request_snapshot_bodies::<CommitNode>(key())
            .await
            .expect("retained commits");
        assert_eq!(
            serde_json::to_value(&files).expect("files"),
            json!([file("a.rs"), file("b.rs")])
        );
        assert_eq!(
            serde_json::to_value(&commits).expect("commits"),
            json!([commit("o1"), commit("o2")])
        );
        assert_eq!(population(&store).await, comments.len() + files.len() + commits.len());
        assert!(
            store
                .read_pull_request_snapshot_bodies::<ProviderCheck>(key())
                .await
                .expect("invalidated checks")
                .is_empty()
        );
        let retained = store.pull_request_snapshot_body_bytes(key()).await.expect("retained bytes");
        let retained_bodies = bytes - empty - check_bytes;
        store.set_pull_request_snapshot_pinned(key(), false).await.expect("unpin");
        assert_eq!(
            store.evict_pull_request_snapshot(key(), next.opened_at).await.expect("evict"),
            store::SnapshotEvictionOutcome::Evicted
        );
        store.cache_pull_request_snapshot(next).await.expect("fresh revision");
        store.set_pull_request_snapshot_pinned(key(), true).await.expect("pin");
        assert_eq!(population(&store).await, 0);
        assert_eq!(
            store.pull_request_snapshot_body_bytes(key()).await.expect("fresh bytes"),
            retained - retained_bodies
        );
    }
}
