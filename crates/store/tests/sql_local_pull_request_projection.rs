use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_types::{
    LocalCommitOid, LocalPullRequestId, LocalPullRequestRecord, LocalPullRequestRevisionOid,
    LocalPullRequestState, LocalRepositoryIdentity,
};
use store::{
    LocalPullRequestProjectionRecord, MIGRATIONS, delete_local_pull_request_projection,
    delete_local_pull_request_projection_if_unchanged, get_local_pull_request_projection,
    list_local_pull_request_projections, open_app_sql_store, upsert_local_pull_request_projection,
    upsert_local_pull_request_projection_if_unchanged,
};

use crate::sql_support::{open_in, revert_after, scratch};

const LOCAL_PULL_REQUEST_PROJECTION_VERSION: &str = "00000000000027";
const PROJECTION_GENERATION_VERSION: &str = "00000000000042";
const PREVIOUS_MIGRATION_VERSION: &str = "00000000000041";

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

#[test]
fn stale_projection_snapshot_cannot_delete_a_replacement() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    let replacement = projection("repo", "review", 2, "Replacement", 11);
    upsert_local_pull_request_projection(&mut connection, &original).expect("original projection");
    let original_snapshot = get_local_pull_request_projection(
        &mut connection,
        &original.record.repository_identity,
        &original.record.id,
    )
    .expect("read original")
    .expect("original exists");
    upsert_local_pull_request_projection(&mut connection, &replacement)
        .expect("replacement projection");

    assert!(
        !delete_local_pull_request_projection_if_unchanged(&mut connection, &original_snapshot)
            .expect("compare and delete original")
    );
    assert_eq!(
        get_local_pull_request_projection(
            &mut connection,
            &LocalRepositoryIdentity::new("repo"),
            &LocalPullRequestId::new("review"),
        )
        .expect("read replacement")
        .map(without_generation),
        Some(replacement.clone())
    );
    let replacement_snapshot = get_local_pull_request_projection(
        &mut connection,
        &replacement.record.repository_identity,
        &replacement.record.id,
    )
    .expect("read replacement snapshot")
    .expect("replacement exists");
    assert!(
        delete_local_pull_request_projection_if_unchanged(&mut connection, &replacement_snapshot)
            .expect("compare and delete replacement")
    );
}

#[test]
fn stale_projection_snapshot_cannot_replace_a_newer_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    let newer = projection("repo", "review", 3, "Newer", 12);
    let stale = projection("repo", "review", 2, "Stale", 11);
    upsert_local_pull_request_projection(&mut connection, &original).expect("original projection");
    let snapshot = get_local_pull_request_projection(
        &mut connection,
        &original.record.repository_identity,
        &original.record.id,
    )
    .expect("read original")
    .expect("original exists");
    upsert_local_pull_request_projection(&mut connection, &newer).expect("newer projection");
    assert!(
        !upsert_local_pull_request_projection_if_unchanged(
            &mut connection,
            &stale,
            Some(&snapshot),
        )
        .expect("compare and update stale projection")
    );
    assert_eq!(
        get_local_pull_request_projection(
            &mut connection,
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
    let mut connection = open_in(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    upsert_local_pull_request_projection(&mut connection, &original).expect("original projection");
    let snapshot = get_local_pull_request_projection(
        &mut connection,
        &original.record.repository_identity,
        &original.record.id,
    )
    .expect("read original")
    .expect("original exists");
    upsert_local_pull_request_projection(&mut connection, &original)
        .expect("recreate same projection");

    assert!(
        !delete_local_pull_request_projection_if_unchanged(&mut connection, &snapshot)
            .expect("compare and delete stale snapshot")
    );
    let recreated = get_local_pull_request_projection(
        &mut connection,
        &original.record.repository_identity,
        &original.record.id,
    )
    .expect("read recreated")
    .expect("recreated projection survives");
    assert_eq!(recreated.record, original.record);
    assert_eq!(recreated.projected_at, original.projected_at);
}

#[test]
fn deleted_row_generation_is_not_reused_on_same_second_recreation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let original = projection("repo", "review", 1, "Original", 10);
    upsert_local_pull_request_projection(&mut connection, &original).expect("original projection");
    let snapshot = get_local_pull_request_projection(
        &mut connection,
        &original.record.repository_identity,
        &original.record.id,
    )
    .expect("read original")
    .expect("original exists");
    assert!(
        delete_local_pull_request_projection(
            &mut connection,
            &original.record.repository_identity,
            &original.record.id,
        )
        .expect("delete original")
    );
    upsert_local_pull_request_projection(&mut connection, &original)
        .expect("recreate same projection");

    assert!(
        !delete_local_pull_request_projection_if_unchanged(&mut connection, &snapshot)
            .expect("compare and delete stale snapshot")
    );
    assert!(
        get_local_pull_request_projection(
            &mut connection,
            &original.record.repository_identity,
            &original.record.id,
        )
        .expect("read recreated")
        .is_some()
    );
}

#[test]
fn projection_generation_migration_preserves_existing_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_MIGRATION_VERSION);
    connection
        .batch_execute(
            "INSERT INTO local_pull_request_projection \
             (repository_identity, local_pull_request_id, title, state, base_oid, head_oid, \
              revision, revision_oid, projected_at) \
             VALUES ('repo', 'review', 'Original', 'open', 'base', 'head', 1, 'revision-1', 10)",
        )
        .expect("seed previous projection schema");
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply generation migration");
    assert_eq!(applied.to_string(), PROJECTION_GENERATION_VERSION);

    let stored = get_local_pull_request_projection(
        &mut connection,
        &LocalRepositoryIdentity::new("repo"),
        &LocalPullRequestId::new("review"),
    )
    .expect("read migrated projection")
    .expect("projection preserved");
    assert_eq!(without_generation(stored.clone()), projection("repo", "review", 1, "Original", 10));
    assert!(stored.generation.is_some());
}

#[test]
fn local_pull_request_projection_migration_adds_only_the_rebuildable_projection_table() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, LOCAL_PULL_REQUEST_PROJECTION_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert local projection migration");

    let before: i64 = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'table' \
         AND name = 'local_pull_request_projection'",
    )
    .get_result::<Count>(&mut connection)
    .expect("projection table count before migration")
    .count;
    assert_eq!(before, 0);

    let applied =
        connection.run_next_migration(MIGRATIONS).expect("apply local projection migration");
    assert_eq!(applied.to_string(), LOCAL_PULL_REQUEST_PROJECTION_VERSION);

    connection
        .batch_execute(
            "INSERT INTO local_pull_request_projection \
             (repository_identity, local_pull_request_id, title, state, base_oid, head_oid, \
              revision, revision_oid, projected_at) \
             VALUES ('repo', 'local', 'Local review', 'open', 'base', 'head', 0, 'revision', 1)",
        )
        .expect("projection row accepted");
    assert!(
        connection
            .batch_execute(
                "INSERT INTO local_pull_request_projection \
                 (repository_identity, local_pull_request_id, title, state, base_oid, head_oid, \
                  revision, revision_oid, projected_at) \
                 VALUES ('repo', 'bad', 'Bad', 'merged', 'base', 'head', 0, 'revision', 1)",
            )
            .is_err(),
        "the projection state must remain a closed local lifecycle"
    );
}

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

#[test]
fn local_pull_request_projection_round_trips_replaces_drift_and_scopes_exact_deletes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    connection
        .batch_execute(
            "INSERT INTO provider_account \
             (id, provider_kind, deployment, host, origin, remote_account_id, credential_reference, login) \
             VALUES ('provider-account', 'github', 'cloud', 'github.com', 'https://api.github.com:443', 'account', \
             'keychain://provider-account', 'octocat')",
        )
        .expect("provider row independent of local projection");
    let first = projection("repo-a", "review-1", 1, "Initial", 10);
    let second = projection("repo-a", "review-2", 1, "Sibling", 11);
    let other_repository = projection("repo-b", "review-1", 1, "Other repository", 12);

    upsert_local_pull_request_projection(&mut connection, &first).expect("first projection");
    upsert_local_pull_request_projection(&mut connection, &second).expect("sibling projection");
    upsert_local_pull_request_projection(&mut connection, &other_repository)
        .expect("other repository projection");

    let replacement = projection("repo-a", "review-1", 2, "Retargeted", 13);
    upsert_local_pull_request_projection(&mut connection, &replacement)
        .expect("replacement projection");
    assert_eq!(
        get_local_pull_request_projection(
            &mut connection,
            &LocalRepositoryIdentity::new("repo-a"),
            &LocalPullRequestId::new("review-1"),
        )
        .expect("load replacement")
        .map(without_generation),
        Some(replacement.clone())
    );
    assert_eq!(
        list_local_pull_request_projections(
            &mut connection,
            &LocalRepositoryIdentity::new("repo-a"),
        )
        .expect("list scoped projections")
        .into_iter()
        .map(without_generation)
        .collect::<Vec<_>>(),
        vec![replacement.clone(), second.clone()]
    );

    assert!(
        delete_local_pull_request_projection(
            &mut connection,
            &LocalRepositoryIdentity::new("repo-a"),
            &LocalPullRequestId::new("review-1"),
        )
        .expect("delete exact projection")
    );
    assert_eq!(
        list_local_pull_request_projections(
            &mut connection,
            &LocalRepositoryIdentity::new("repo-a"),
        )
        .expect("remaining scoped projection")
        .into_iter()
        .map(without_generation)
        .collect::<Vec<_>>(),
        vec![second]
    );
    assert_eq!(
        get_local_pull_request_projection(
            &mut connection,
            &LocalRepositoryIdentity::new("repo-b"),
            &LocalPullRequestId::new("review-1"),
        )
        .expect("other repository remains")
        .map(without_generation),
        Some(other_repository)
    );
    let provider_rows = diesel::sql_query("SELECT COUNT(*) AS count FROM provider_account")
        .get_result::<Count>(&mut connection)
        .expect("provider row count")
        .count;
    assert_eq!(provider_rows, 1, "local projection cleanup must not touch provider rows");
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
