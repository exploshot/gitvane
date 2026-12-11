use shared_errors::Error;
use shared_types::{
    LocalCommitOid, LocalPullRequestId, LocalPullRequestRecord, LocalPullRequestRevisionOid,
    LocalPullRequestState, LocalRepositoryIdentity,
};
use store::{
    LocalPullRequestProjectionRecord, SqlStore, delete_local_pull_request_projection,
    delete_local_pull_request_projection_if_unchanged, get_local_pull_request_projection,
    list_local_pull_request_projections, open_app_sql_store, upsert_local_pull_request_projection,
    upsert_local_pull_request_projection_if_unchanged,
};

use crate::sql_support::scratch;

fn open(directory: &std::path::Path) -> SqlStore {
    open_app_sql_store(directory).expect("open store")
}

fn projection(
    repository_identity: &str,
    id: &str,
    revision: u64,
    title: &str,
    projected_at: i64,
) -> LocalPullRequestProjectionRecord {
    LocalPullRequestProjectionRecord {
        record: LocalPullRequestRecord {
            repository_identity: LocalRepositoryIdentity::new(repository_identity),
            id: LocalPullRequestId::new(id),
            title: title.to_string(),
            state: LocalPullRequestState::Open,
            base_oid: LocalCommitOid::new("base"),
            head_oid: LocalCommitOid::new("head"),
            revision,
            revision_oid: LocalPullRequestRevisionOid::new(format!("revision-{revision}")),
        },
        projected_at,
        generation: None,
    }
}

fn without_generation(
    mut projection: LocalPullRequestProjectionRecord,
) -> LocalPullRequestProjectionRecord {
    projection.generation = None;
    projection
}

fn snapshot_of(
    store: &SqlStore,
    projection: &LocalPullRequestProjectionRecord,
) -> LocalPullRequestProjectionRecord {
    get_local_pull_request_projection(
        store,
        &projection.record.repository_identity,
        &projection.record.id,
    )
    .expect("read projection")
    .expect("projection exists")
}

#[test]
fn stale_projection_snapshot_cannot_delete_a_replacement() {
    let directory = scratch();
    let store = open(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    let replacement = projection("repo", "review", 2, "Replacement", 11);
    upsert_local_pull_request_projection(&store, &original).expect("original projection");
    let original_snapshot = snapshot_of(&store, &original);
    upsert_local_pull_request_projection(&store, &replacement).expect("replacement projection");

    assert!(
        !delete_local_pull_request_projection_if_unchanged(&store, &original_snapshot)
            .expect("compare and delete original")
    );
    assert_eq!(
        get_local_pull_request_projection(
            &store,
            &LocalRepositoryIdentity::new("repo"),
            &LocalPullRequestId::new("review"),
        )
        .expect("read replacement")
        .map(without_generation),
        Some(replacement.clone())
    );
    let replacement_snapshot = snapshot_of(&store, &replacement);
    assert!(
        delete_local_pull_request_projection_if_unchanged(&store, &replacement_snapshot)
            .expect("compare and delete replacement")
    );
}

#[test]
fn stale_projection_snapshot_cannot_replace_a_newer_revision() {
    let directory = scratch();
    let store = open(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    let newer = projection("repo", "review", 3, "Newer", 12);
    let stale = projection("repo", "review", 2, "Stale", 11);
    upsert_local_pull_request_projection(&store, &original).expect("original projection");
    let snapshot = snapshot_of(&store, &original);
    upsert_local_pull_request_projection(&store, &newer).expect("newer projection");
    assert!(
        !upsert_local_pull_request_projection_if_unchanged(&store, &stale, Some(&snapshot))
            .expect("compare and update stale projection")
    );
    assert_eq!(
        get_local_pull_request_projection(
            &store,
            &newer.record.repository_identity,
            &newer.record.id,
        )
        .expect("read newer")
        .map(without_generation),
        Some(newer),
    );
}

#[test]
fn same_second_recreation_survives_stale_projection_snapshot() {
    let directory = scratch();
    let store = open(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    upsert_local_pull_request_projection(&store, &original).expect("original projection");
    let snapshot = snapshot_of(&store, &original);
    upsert_local_pull_request_projection(&store, &original).expect("recreate same projection");

    assert!(
        !delete_local_pull_request_projection_if_unchanged(&store, &snapshot)
            .expect("compare and delete stale snapshot")
    );
    let recreated = snapshot_of(&store, &original);
    assert_eq!(recreated.record, original.record);
    assert_eq!(recreated.projected_at, original.projected_at);
}

#[test]
fn deleted_row_generation_is_not_reused_on_same_second_recreation() {
    let directory = scratch();
    let store = open(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    upsert_local_pull_request_projection(&store, &original).expect("original projection");
    let snapshot = snapshot_of(&store, &original);
    assert!(
        delete_local_pull_request_projection(
            &store,
            &original.record.repository_identity,
            &original.record.id,
        )
        .expect("delete original")
    );
    upsert_local_pull_request_projection(&store, &original).expect("recreate same projection");

    assert!(
        !delete_local_pull_request_projection_if_unchanged(&store, &snapshot)
            .expect("compare and delete stale snapshot")
    );
    assert_ne!(snapshot_of(&store, &original).generation, snapshot.generation);
}

#[test]
fn delete_if_unchanged_rejects_a_snapshot_without_generation() {
    let directory = scratch();
    let store = open(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    upsert_local_pull_request_projection(&store, &original).expect("original projection");

    assert!(matches!(
        delete_local_pull_request_projection_if_unchanged(&store, &original),
        Err(Error::Validation { .. })
    ));
    assert!(
        get_local_pull_request_projection(
            &store,
            &original.record.repository_identity,
            &original.record.id,
        )
        .expect("read projection")
        .is_some()
    );
}

#[test]
fn local_pull_request_projection_survives_reopen() {
    let directory = scratch();
    let original = projection("repo", "review", 4, "Durable", 20);
    {
        let store = open(directory.path());
        upsert_local_pull_request_projection(&store, &original).expect("projection written");
        tokio::runtime::Runtime::new()
            .expect("runtime")
            .block_on(store.close())
            .expect("close store");
    }
    let reopened = open(directory.path());
    assert_eq!(
        get_local_pull_request_projection(
            &reopened,
            &original.record.repository_identity,
            &original.record.id,
        )
        .expect("read after reopen")
        .map(without_generation),
        Some(original)
    );
}

#[test]
fn local_pull_request_projection_round_trips_replaces_drift_and_scopes_exact_deletes() {
    let directory = scratch();
    let store = open(directory.path());
    let first = projection("repo-a", "review-1", 1, "Initial", 10);
    let second = projection("repo-a", "review-2", 1, "Sibling", 11);
    let other_repository = projection("repo-b", "review-1", 1, "Other repository", 12);

    upsert_local_pull_request_projection(&store, &first).expect("first projection");
    upsert_local_pull_request_projection(&store, &second).expect("sibling projection");
    upsert_local_pull_request_projection(&store, &other_repository)
        .expect("other repository projection");

    let replacement = projection("repo-a", "review-1", 2, "Retargeted", 13);
    upsert_local_pull_request_projection(&store, &replacement).expect("replacement projection");
    assert_eq!(
        get_local_pull_request_projection(
            &store,
            &LocalRepositoryIdentity::new("repo-a"),
            &LocalPullRequestId::new("review-1"),
        )
        .expect("load replacement")
        .map(without_generation),
        Some(replacement.clone())
    );
    let scoped =
        list_local_pull_request_projections(&store, &LocalRepositoryIdentity::new("repo-a"))
            .expect("list scoped projections");
    assert_eq!(scoped.len(), 2);
    assert_eq!(
        scoped.into_iter().map(without_generation).collect::<Vec<_>>(),
        vec![replacement.clone(), second.clone()]
    );

    assert!(
        delete_local_pull_request_projection(
            &store,
            &LocalRepositoryIdentity::new("repo-a"),
            &LocalPullRequestId::new("review-1"),
        )
        .expect("delete exact projection")
    );
    assert!(
        !delete_local_pull_request_projection(
            &store,
            &LocalRepositoryIdentity::new("repo-a"),
            &LocalPullRequestId::new("review-1"),
        )
        .expect("delete absent projection")
    );
    let remaining =
        list_local_pull_request_projections(&store, &LocalRepositoryIdentity::new("repo-a"))
            .expect("remaining scoped projection");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining.into_iter().map(without_generation).collect::<Vec<_>>(), vec![second]);
    assert_eq!(
        get_local_pull_request_projection(
            &store,
            &LocalRepositoryIdentity::new("repo-b"),
            &LocalPullRequestId::new("review-1"),
        )
        .expect("other repository remains")
        .map(without_generation),
        Some(other_repository)
    );
}

#[tokio::test]
async fn local_pull_request_projection_worker_preserves_projection_boundaries() {
    let directory = scratch();
    let sql_store = open_app_sql_store(directory.path()).expect("open sql worker");
    let stored = projection("repo-worker", "review", 7, "Worker review", 99);

    sql_store
        .upsert_local_pull_request_projection(stored.clone())
        .await
        .expect("worker projection write");
    assert_eq!(
        sql_store
            .get_local_pull_request_projection(
                LocalRepositoryIdentity::new("repo-worker"),
                LocalPullRequestId::new("review"),
            )
            .await
            .expect("worker projection read")
            .map(without_generation),
        Some(stored)
    );
}
