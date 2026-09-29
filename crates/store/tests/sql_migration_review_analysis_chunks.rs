use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{Binary, Integer, Text};
use diesel_migrations::MigrationHarness;
use shared_types::ReviewAnalysisPage;
use store::{get_review_analysis_file, replace_current_review_comparison, MIGRATIONS};

use crate::sql_review_analysis::{analysis, capture, inventory, scope};
use crate::sql_support::{open_in, scratch, seed_chain, seeded_id, seeded_oid};

const CHUNK_MIGRATION_VERSION: &str = "00000000000043";
const GENERATION_MIGRATION_VERSION: &str = "00000000000044";
const FILE_INDEX_MIGRATION_VERSION: &str = "00000000000045";

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

fn count(connection: &mut SqliteConnection, table: &str) -> i64 {
    diesel::sql_query(format!("SELECT COUNT(*) AS count FROM {table}"))
        .get_result::<Count>(connection)
        .expect("count query")
        .count
}

#[test]
fn legacy_payloads_and_expansions_are_dropped_before_chunked_recomputation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let index_reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert file index migration");
    assert_eq!(index_reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    let generation_reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert generation migration");
    assert_eq!(generation_reverted.to_string(), GENERATION_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert chunk migration");
    assert_eq!(reverted.to_string(), CHUNK_MIGRATION_VERSION);
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let account = seeded_id("c3");
    let repository = seeded_id("d4");
    let pull_request = seeded_id("e5");
    let analysis_id = seeded_id("f6");
    let base = seeded_oid("a1");
    let digest = "a".repeat(64);
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
             pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
             payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
             VALUES ('{analysis_id}', '{account}', '{repository}', '{pull_request}', '{base}', \
             '{head}', 'pr-review-analysis/v3', 1, X'7b7d', 2, '{digest}', '{{}}', 1700000000, NULL); \
             INSERT INTO review_analysis_node_expansion \
             (review_analysis_id, node_kind, file_id, section_id) \
             VALUES ('{analysis_id}', 'file', 'legacy-file', NULL)"
        ))
        .expect("legacy cache fixture");
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(count(&mut connection, "review_analysis_node_expansion"), 1);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply chunk migration");
    assert_eq!(applied.to_string(), CHUNK_MIGRATION_VERSION);
    assert_eq!(count(&mut connection, "review_analysis"), 0);
    assert_eq!(count(&mut connection, "review_analysis_node_expansion"), 0);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 0);
}

#[test]
fn generation_migration_drops_legacy_manifest_and_pages_together() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let index_reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert file index migration");
    assert_eq!(index_reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert generation migration");
    assert_eq!(reverted.to_string(), GENERATION_MIGRATION_VERSION);
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let account = seeded_id("c3");
    let repository = seeded_id("d4");
    let pull_request = seeded_id("e5");
    let analysis_id = seeded_id("f6");
    let base = seeded_oid("a1");
    let digest = "a".repeat(64);
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
             pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
             payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
             VALUES ('{analysis_id}', '{account}', '{repository}', '{pull_request}', '{base}', \
             '{head}', 'pr-review-analysis/v3', 1, X'7b7d', 2, '{digest}', '{{}}', 1700000000, NULL); \
             INSERT INTO review_analysis_chunk \
             (review_analysis_id, ordinal, stack_id, payload, payload_bytes) \
             VALUES ('{analysis_id}', 0, 'legacy-stack', X'7b7d', 2)"
        ))
        .expect("legacy generation fixture");
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply generation migration");
    assert_eq!(applied.to_string(), GENERATION_MIGRATION_VERSION);
    assert_eq!(count(&mut connection, "review_analysis"), 0);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 0);
}

fn preindex_analysis(connection: &mut SqliteConnection, chunk_payload: &[u8]) {
    let analysis = analysis();
    let (manifest, _) =
        analysis.manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    let manifest_payload = serde_json::to_vec(&manifest).expect("manifest JSON");
    let analysis_id = seeded_id("f6");
    let scope = scope();
    let digest = "a".repeat(64);
    let manifest_bytes = i32::try_from(manifest_payload.len()).expect("manifest byte count");
    let chunk_bytes = i32::try_from(chunk_payload.len()).expect("chunk byte count");
    diesel::sql_query(
        "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
         pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
         payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9, ?10, '{}', 1700000000, NULL)",
    )
    .bind::<Text, _>(analysis_id.as_str())
    .bind::<Text, _>(&scope.provider_account_id)
    .bind::<Text, _>(&scope.provider_repository_id)
    .bind::<Text, _>(&scope.pull_request_id)
    .bind::<Text, _>(&scope.base_oid)
    .bind::<Text, _>(&scope.head_oid)
    .bind::<Text, _>(&manifest.schema_version)
    .bind::<Binary, _>(manifest_payload)
    .bind::<Integer, _>(manifest_bytes)
    .bind::<Text, _>(digest)
    .execute(connection)
    .expect("preindex manifest");
    diesel::sql_query(
        "INSERT INTO review_analysis_chunk \
         (review_analysis_id, ordinal, stack_id, payload, payload_bytes) \
         VALUES (?1, 0, ?2, ?3, ?4)",
    )
    .bind::<Text, _>(analysis_id.as_str())
    .bind::<Text, _>(&analysis.stacks[0].id)
    .bind::<Binary, _>(chunk_payload)
    .bind::<Integer, _>(chunk_bytes)
    .execute(connection)
    .expect("preindex page");
}

fn page_payload() -> Vec<u8> {
    let (_, pages) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    assert_eq!(pages.len(), 1);
    serde_json::to_vec(&pages[0]).expect("page JSON")
}

#[test]
fn file_index_migration_backfills_valid_analysis_for_point_lookup() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
        .expect("comparison saved");
    preindex_analysis(&mut connection, &page_payload());
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
    assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
    assert_eq!(count(&mut connection, "review_analysis_file_index"), 1);
    assert_eq!(
        get_review_analysis_file(&mut connection, &scope(), &analysis().files[0].id)
            .expect("indexed file lookup"),
        Some(analysis().files[0].clone())
    );
}

#[test]
fn file_index_migration_removes_unindexable_analysis_and_cascades_chunks() {
    let mut missing_manifest_file: ReviewAnalysisPage =
        serde_json::from_slice(&page_payload()).expect("page JSON");
    missing_manifest_file.files[0].id = "unlisted-file".to_string();
    let mut duplicate_file: ReviewAnalysisPage =
        serde_json::from_slice(&page_payload()).expect("page JSON");
    duplicate_file.files.push(duplicate_file.files[0].clone());
    let payloads = [
        vec![b'{'],
        serde_json::to_vec(&missing_manifest_file).expect("missing file JSON"),
        serde_json::to_vec(&duplicate_file).expect("duplicate file JSON"),
    ];
    assert_eq!(payloads.len(), 3);
    for payload in payloads {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
        assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
        seed_chain(&mut connection, &seeded_oid("b2"));
        preindex_analysis(&mut connection, &payload);
        assert_eq!(count(&mut connection, "review_analysis"), 1);
        assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
        let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
        assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
        assert_eq!(count(&mut connection, "review_analysis"), 0);
        assert_eq!(count(&mut connection, "review_analysis_chunk"), 0);
        assert_eq!(count(&mut connection, "review_analysis_file_index"), 0);
    }
}
