use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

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

#[test]
fn file_index_migration_discards_preindex_analysis_and_cascades_chunks() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    let account = seeded_id("c3");
    let repository = seeded_id("d4");
    let pull_request = seeded_id("e5");
    let analysis_id = seeded_id("f6");
    let base = seeded_oid("a1");
    let head = seeded_oid("b2");
    let digest = "a".repeat(64);
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
             pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
             payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
             VALUES ('{analysis_id}', '{account}', '{repository}', '{pull_request}', '{base}', \
             '{head}', 'pr-review-analysis/v4', 1, X'7b7d', 2, '{digest}', '{{}}', 1700000000, NULL); \
             INSERT INTO review_analysis_chunk \
             (review_analysis_id, ordinal, stack_id, payload, payload_bytes) \
             VALUES ('{analysis_id}', 0, 'legacy-stack', X'7b7d', 2)"
        ))
        .expect("preindex analysis fixture");
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
    assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
    assert_eq!(count(&mut connection, "review_analysis"), 0);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 0);
    assert_eq!(count(&mut connection, "review_analysis_file_index"), 0);
}
