use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{Binary, Integer, Text};
use diesel_migrations::MigrationHarness;
use serde_json::{Value, json};
use shared_types::{MAX_REVIEW_ANALYSIS_JSON_BYTES, ReviewAnalysisManifest, ReviewAnalysisPage};
use store::{
    MIGRATIONS, RecordId, backfill_review_analysis_file_index, backfill_review_analysis_sections,
    get_review_analysis_file, get_review_analysis_manifest, get_review_analysis_page,
    open_migrated, sql_database_path,
};

use crate::sql_review_analysis::{
    analysis, capture, inventory, large_analysis_and_inventory_for, scope,
};
use crate::sql_support::{
    open_in as open_current, revert_after, scratch, seed_chain, seeded_id, seeded_oid,
};

const CHUNK_MIGRATION_VERSION: &str = "00000000000043";
const GENERATION_MIGRATION_VERSION: &str = "00000000000044";
const FILE_INDEX_MIGRATION_VERSION: &str = "00000000000045";
const LARGE_MIGRATION_FILE_COUNT: usize = 5_001;
const LARGE_MIGRATION_STACK_COUNT: usize = 300;
const INSERT_COMPARISON: &str = "INSERT INTO pull_request_review_comparison (pull_request_id, provider_account_id, provider_repository_id, target_provider_repository_id, target_ref, target_tip_oid, head_oid, effective_base_oid, reconciliation_digest, candidate_metadata, captured_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

fn seed_current_comparison(connection: &mut SqliteConnection) {
    let selector = scope();
    let comparison = capture("main");
    diesel::sql_query(INSERT_COMPARISON)
        .bind::<Text, _>(&selector.pull_request_id)
        .bind::<Text, _>(&selector.provider_account_id)
        .bind::<Text, _>(&selector.provider_repository_id)
        .bind::<Text, _>(&comparison.target_provider_repository_id)
        .bind::<Text, _>(&comparison.target_ref)
        .bind::<Text, _>(&comparison.target_tip_oid)
        .bind::<Text, _>(&comparison.head_oid)
        .bind::<Text, _>(&comparison.effective_base_oid)
        .bind::<Text, _>(&comparison.reconciliation_digest)
        .bind::<Text, _>(&comparison.candidate_metadata)
        .bind::<diesel::sql_types::BigInt, _>(comparison.captured_at)
        .execute(connection)
        .expect("historical comparison saved");
}

fn open_in(directory: &std::path::Path) -> SqliteConnection {
    let database = sql_database_path(directory);
    if !database.exists() {
        let mut connection = open_current(directory);
        revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
        return connection;
    }
    let mut connection =
        SqliteConnection::establish(database.to_str().expect("utf-8 database path"))
            .expect("reopen legacy review analysis migration");
    connection.batch_execute("PRAGMA foreign_keys = ON").expect("enable foreign keys");
    let versions = connection.applied_migrations().expect("applied migrations");
    let latest = versions.iter().map(ToString::to_string).max().expect("migration history");
    if latest == GENERATION_MIGRATION_VERSION {
        let applied =
            connection.run_next_migration(MIGRATIONS).expect("apply file index migration");
        assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
        backfill_review_analysis_file_index(&mut connection).expect("backfill file index");
    } else {
        assert_eq!(latest, FILE_INDEX_MIGRATION_VERSION);
    }
    connection
}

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
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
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
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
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
    preindex_manifest(connection, &manifest);
    preindex_chunk(connection, 0, &analysis.stacks[0].id, chunk_payload);
}

fn preindex_manifest(connection: &mut SqliteConnection, manifest: &ReviewAnalysisManifest) {
    preindex_manifest_for(connection, &seeded_id("f6"), manifest);
}

fn preindex_manifest_for(
    connection: &mut SqliteConnection,
    analysis_id: &RecordId,
    manifest: &ReviewAnalysisManifest,
) {
    let manifest_payload = serde_json::to_vec(&manifest).expect("manifest JSON");
    let scope = &manifest.scope;
    let digest = "a".repeat(64);
    let manifest_bytes = i32::try_from(manifest_payload.len()).expect("manifest byte count");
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
}

fn preindex_chunk(
    connection: &mut SqliteConnection,
    ordinal: i32,
    stack_id: &str,
    chunk_payload: &[u8],
) {
    preindex_chunk_for(connection, &seeded_id("f6"), ordinal, stack_id, chunk_payload);
}

fn preindex_chunk_for(
    connection: &mut SqliteConnection,
    analysis_id: &RecordId,
    ordinal: i32,
    stack_id: &str,
    chunk_payload: &[u8],
) {
    let chunk_bytes = i32::try_from(chunk_payload.len()).expect("chunk byte count");
    diesel::sql_query(
        "INSERT INTO review_analysis_chunk \
         (review_analysis_id, ordinal, stack_id, payload, payload_bytes) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind::<Text, _>(analysis_id.as_str())
    .bind::<Integer, _>(ordinal)
    .bind::<Text, _>(stack_id)
    .bind::<Binary, _>(chunk_payload)
    .bind::<Integer, _>(chunk_bytes)
    .execute(connection)
    .expect("preindex page");
}

fn preindex_valid_sibling(connection: &mut SqliteConnection) {
    let (mut manifest, pages) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    assert_eq!(pages.len(), 1);
    manifest.scope.base_oid = seeded_oid("a2").as_str().to_string();
    let id = seeded_id("f7");
    preindex_manifest_for(connection, &id, &manifest);
    preindex_chunk_for(
        connection,
        &id,
        0,
        &pages[0].stack.id,
        &serde_json::to_vec(&pages[0]).expect("valid sibling page"),
    );
}

fn assert_surviving_sibling(
    directory: &std::path::Path,
    mut connection: SqliteConnection,
    valid_id: &RecordId,
) {
    use store::sql_schema::review_analysis;

    for _ in 0..2 {
        assert_eq!(count(&mut connection, "review_analysis"), 1);
        assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
        assert_eq!(count(&mut connection, "review_analysis_file_index"), 1);
        let surviving: IdRow = diesel::sql_query("SELECT id FROM review_analysis")
            .get_result(&mut connection)
            .expect("surviving analysis");
        assert_eq!(surviving.id, valid_id.as_str());
        let generation: String = review_analysis::table
            .find(valid_id)
            .select(review_analysis::generation)
            .first(&mut connection)
            .expect("indexed generation");
        assert_eq!(generation, "test-generation");
        drop(connection);
        connection = open_in(directory);
    }
}

fn assert_reopen_indexed(
    directory: &std::path::Path,
    mut connection: SqliteConnection,
    expected_files: i64,
    expected_chunks: i64,
) {
    use store::sql_schema::review_analysis;

    for _ in 0..2 {
        assert_eq!(count(&mut connection, "review_analysis"), 1);
        assert_eq!(count(&mut connection, "review_analysis_chunk"), expected_chunks);
        assert_eq!(count(&mut connection, "review_analysis_file_index"), expected_files);
        let generation: String = review_analysis::table
            .select(review_analysis::generation)
            .first(&mut connection)
            .expect("indexed generation");
        assert_eq!(generation, "test-generation");
        drop(connection);
        connection =
            open_migrated(&sql_database_path(directory)).expect("current database reopens");
    }
}

#[test]
fn file_index_migration_streams_pages_inside_the_analysis_transaction() {
    const FILE_COUNT: usize = 4;
    const STACK_COUNT: usize = 2;
    let source = include_str!("../src/sql/repositories/review_analysis.rs");
    let migration = source
        .split_once("fn validate_preindex_analysis(")
        .expect("backfill validator")
        .1
        .split_once("pub(crate) fn get_review_analysis_manifest(")
        .expect("backfill validator boundary")
        .0;
    assert!(migration.contains("ReviewAnalysisPageValidator::new(&manifest)"));
    assert!(migration.contains("validator.accept(&page)?"));
    assert!(migration.contains("validator.finish()?"));
    assert!(migration.contains(".first(connection)"));
    assert!(migration.contains("diesel::insert_into(review_analysis_file_index::table)"));
    assert!(!migration.contains("Vec<ReviewAnalysisPage>"));
    assert!(!migration.contains("ReviewAnalysis::from_pages"));
    assert!(!migration.contains(".load::<DbReviewAnalysisChunk>"));

    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    let (analysis, inventory) = large_analysis_and_inventory_for(FILE_COUNT, STACK_COUNT);
    let (manifest, mut pages) =
        analysis.manifest_and_pages(&inventory, "test-generation").expect("two-stack pages");
    assert_eq!(pages.len(), STACK_COUNT);
    assert_eq!(pages.iter().map(|page| page.files.len()).sum::<usize>(), FILE_COUNT);
    pages[1].files[0].path = pages[0].files[0].path.clone();
    preindex_manifest(&mut connection, &manifest);
    for page in pages {
        preindex_chunk(
            &mut connection,
            i32::try_from(page.ordinal).expect("ordinal fits"),
            &page.stack.id,
            &serde_json::to_vec(&page).expect("page JSON"),
        );
    }
    preindex_valid_sibling(&mut connection);
    assert_eq!(count(&mut connection, "review_analysis"), 2);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), STACK_COUNT as i64 + 1);
    drop(connection);
    let connection = open_in(directory.path());
    assert_surviving_sibling(directory.path(), connection, &seeded_id("f7"));
}

#[test]
fn file_index_migration_discards_malformed_identity_text_and_retains_indexed_sibling() {
    const MALFORMED_ID: &str = "not-a-record-id";
    const MALFORMED_HEAD: &str = "not-an-oid";
    for malformed_id in [false, true] {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
        let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
        assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
        seed_chain(&mut connection, &seeded_oid("b2"));
        preindex_analysis(&mut connection, &page_payload());
        preindex_valid_sibling(&mut connection);
        let invalid_id = seeded_id("f6");
        if malformed_id {
            diesel::sql_query(
                "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
                 pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
                 payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
                 SELECT ?1, provider_account_id, provider_repository_id, pull_request_id, \
                 effective_base_oid, head_oid, schema_version, 0, payload, payload_bytes, \
                 reconciliation_digest, candidate_metadata, saved_at, saved_at \
                 FROM review_analysis WHERE id = ?2",
            )
            .bind::<Text, _>(MALFORMED_ID)
            .bind::<Text, _>(invalid_id.as_str())
            .execute(&mut connection)
            .expect("malformed id fixture");
            diesel::sql_query("DELETE FROM review_analysis WHERE id = ?1")
                .bind::<Text, _>(invalid_id.as_str())
                .execute(&mut connection)
                .expect("remove valid source");
        } else {
            diesel::sql_query("UPDATE review_analysis SET head_oid = ?1 WHERE id = ?2")
                .bind::<Text, _>(MALFORMED_HEAD)
                .bind::<Text, _>(invalid_id.as_str())
                .execute(&mut connection)
                .expect("malformed head fixture");
        }
        assert_eq!(count(&mut connection, "review_analysis"), 2);
        drop(connection);
        let connection = open_in(directory.path());
        assert_surviving_sibling(directory.path(), connection, &seeded_id("f7"));
    }
}

#[test]
fn file_index_migration_indexes_every_file_in_large_analysis() {
    use store::sql_schema::review_analysis_file_index;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    let (analysis, inventory) =
        large_analysis_and_inventory_for(LARGE_MIGRATION_FILE_COUNT, LARGE_MIGRATION_STACK_COUNT);
    assert_eq!(analysis.files.len(), LARGE_MIGRATION_FILE_COUNT);
    assert_eq!(analysis.stacks.len(), LARGE_MIGRATION_STACK_COUNT);
    analysis.validated_against(&inventory).expect("large analysis validates");
    let (manifest, pages) =
        analysis.manifest_and_pages(&inventory, "test-generation").expect("large analysis pages");
    assert_eq!(pages.len(), LARGE_MIGRATION_STACK_COUNT);
    preindex_manifest(&mut connection, &manifest);
    for page in pages {
        let payload = serde_json::to_vec(&page).expect("page JSON");
        preindex_chunk(
            &mut connection,
            i32::try_from(page.ordinal).expect("page ordinal fits"),
            &page.stack.id,
            &payload,
        );
    }
    assert_eq!(
        count(&mut connection, "review_analysis_chunk"),
        i64::try_from(LARGE_MIGRATION_STACK_COUNT).expect("stack count fits")
    );
    drop(connection);
    let mut connection = open_in(directory.path());
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(
        count(&mut connection, "review_analysis_file_index"),
        i64::try_from(LARGE_MIGRATION_FILE_COUNT).expect("file count fits")
    );
    let indexed_ids: Vec<String> = review_analysis_file_index::table
        .select(review_analysis_file_index::file_id)
        .order(review_analysis_file_index::file_id.asc())
        .load(&mut connection)
        .expect("indexed file IDs");
    let mut expected_ids = manifest.file_ids;
    expected_ids.sort();
    assert_eq!(indexed_ids, expected_ids);
    assert_reopen_indexed(
        directory.path(),
        connection,
        i64::try_from(LARGE_MIGRATION_FILE_COUNT).expect("file count fits"),
        i64::try_from(LARGE_MIGRATION_STACK_COUNT).expect("stack count fits"),
    );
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
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    seed_current_comparison(&mut connection);
    preindex_analysis(&mut connection, &page_payload());
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
    drop(connection);
    let mut connection = open_in(directory.path());
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
    assert_eq!(count(&mut connection, "review_analysis_file_index"), 1);
    connection.run_pending_migrations(MIGRATIONS).expect("current migrations");
    assert_eq!(
        get_review_analysis_file(&mut connection, &scope(), &analysis().files[0].id)
            .expect("indexed file lookup"),
        Some(analysis().files[0].clone())
    );
    assert_reopen_indexed(directory.path(), connection, 1, 1);
}

#[test]
fn section_backfill_deletes_size_mismatched_and_oversized_manifests() {
    let oversized = vec![b' '; MAX_REVIEW_ANALYSIS_JSON_BYTES + 1];
    let oversized_bytes = i32::try_from(oversized.len()).expect("oversized payload byte count");
    let cases: [(Vec<u8>, i32); 2] = [(b"{".to_vec(), 2), (oversized, oversized_bytes)];
    for (payload, payload_bytes) in cases {
        let directory = scratch();
        let mut connection = open_current(directory.path());
        seed_chain(&mut connection, &seeded_oid("b2"));
        preindex_analysis(&mut connection, &page_payload());
        assert_eq!(count(&mut connection, "review_analysis"), 1);
        connection.batch_execute("PRAGMA user_version = 0").expect("reset section backfill");
        connection
            .batch_execute("PRAGMA ignore_check_constraints = ON")
            .expect("allow corrupt manifest fixture");
        let updated = diesel::sql_query(
            "UPDATE review_analysis SET payload = ?1, payload_bytes = ?2 WHERE id = ?3",
        )
        .bind::<Binary, _>(payload)
        .bind::<Integer, _>(payload_bytes)
        .bind::<Text, _>(seeded_id("f6").as_str())
        .execute(&mut connection)
        .expect("corrupt manifest fixture");
        assert_eq!(updated, 1);
        connection
            .batch_execute("PRAGMA ignore_check_constraints = OFF")
            .expect("restore manifest constraints");
        backfill_review_analysis_sections(&mut connection).expect("discard corrupt manifest");
        assert_eq!(count(&mut connection, "review_analysis"), 0);
    }
}

#[test]
fn file_index_migration_discards_manifest_with_different_repository_provenance() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    preindex_analysis(&mut connection, &page_payload());
    let (mut manifest, pages) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    manifest.scope.provider_repository_id = seeded_id("d5").as_str().to_owned();
    assert!(shared_types::ReviewAnalysis::from_pages(manifest.clone(), pages).is_ok());
    let payload = serde_json::to_vec(&manifest).expect("mismatched manifest JSON");
    let payload_bytes = i32::try_from(payload.len()).expect("manifest length");
    let invalid_id = seeded_id("f6");
    diesel::sql_query("UPDATE review_analysis SET payload = ?1, payload_bytes = ?2 WHERE id = ?3")
        .bind::<Binary, _>(payload)
        .bind::<Integer, _>(payload_bytes)
        .bind::<Text, _>(invalid_id.as_str())
        .execute(&mut connection)
        .expect("mismatched manifest fixture");
    preindex_valid_sibling(&mut connection);
    assert_eq!(count(&mut connection, "review_analysis"), 2);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 2);
    drop(connection);
    let connection = open_in(directory.path());
    assert_surviving_sibling(directory.path(), connection, &seeded_id("f7"));
}

#[test]
fn file_index_migration_discards_analysis_with_empty_file_inventory() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    let (mut manifest, mut pages) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    assert_eq!(pages.len(), 1);
    manifest.file_ids.clear();
    pages[0].files.clear();
    pages[0].stack.file_ids.clear();
    assert!(shared_types::ReviewAnalysis::from_pages(manifest.clone(), pages.clone()).is_err());
    preindex_manifest(&mut connection, &manifest);
    preindex_chunk(
        &mut connection,
        0,
        &pages[0].stack.id,
        &serde_json::to_vec(&pages[0]).expect("empty page JSON"),
    );
    preindex_valid_sibling(&mut connection);
    assert_eq!(count(&mut connection, "review_analysis"), 2);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 2);
    drop(connection);
    let connection = open_in(directory.path());
    assert_surviving_sibling(directory.path(), connection, &seeded_id("f7"));
}

#[test]
fn file_index_migration_discards_duplicate_stack_ids() {
    const FILE_COUNT: usize = 4;
    const STACK_COUNT: usize = 2;
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    connection
        .batch_execute(
            "DROP TABLE review_analysis_chunk; \
             CREATE TABLE review_analysis_chunk ( \
                 review_analysis_id TEXT NOT NULL REFERENCES review_analysis(id) ON DELETE CASCADE, \
                 ordinal INTEGER NOT NULL CHECK (ordinal >= 0), \
                 stack_id TEXT NOT NULL, \
                 payload BLOB NOT NULL, \
                 payload_bytes INTEGER NOT NULL CHECK (payload_bytes BETWEEN 1 AND 16777216), \
                 PRIMARY KEY (review_analysis_id, ordinal), \
                 CHECK (length(payload) = payload_bytes) \
             ) STRICT",
        )
        .expect("duplicate stack fixture table");
    seed_chain(&mut connection, &seeded_oid("b2"));
    let (analysis, inventory) = large_analysis_and_inventory_for(FILE_COUNT, STACK_COUNT);
    let (mut manifest, mut pages) =
        analysis.manifest_and_pages(&inventory, "test-generation").expect("valid pages");
    assert_eq!(manifest.stack_ids.len(), STACK_COUNT);
    assert_eq!(pages.len(), STACK_COUNT);
    let duplicate_id = manifest.stack_ids[0].clone();
    manifest.stack_ids[1] = duplicate_id.clone();
    manifest.file_tree_stack_ids[1] = duplicate_id.clone();
    pages[1].stack.id = duplicate_id.clone();
    pages[1].file_tree.stack_id = duplicate_id.clone();
    preindex_manifest(&mut connection, &manifest);
    for page in pages {
        preindex_chunk(
            &mut connection,
            i32::try_from(page.ordinal).expect("ordinal fits"),
            &page.stack.id,
            &serde_json::to_vec(&page).expect("page JSON"),
        );
    }
    preindex_valid_sibling(&mut connection);
    assert_eq!(count(&mut connection, "review_analysis"), 2);
    assert_eq!(
        count(&mut connection, "review_analysis_chunk"),
        i64::try_from(STACK_COUNT + 1).expect("stack count fits")
    );
    drop(connection);
    let connection = open_in(directory.path());
    assert_surviving_sibling(directory.path(), connection, &seeded_id("f7"));
}

#[test]
fn file_index_migration_discards_duplicate_stack_file_ids() {
    const FILE_COUNT: usize = 2;
    const STACK_COUNT: usize = 1;
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    let (analysis, inventory) = large_analysis_and_inventory_for(FILE_COUNT, STACK_COUNT);
    let (manifest, mut pages) =
        analysis.manifest_and_pages(&inventory, "test-generation").expect("valid pages");
    assert_eq!(pages.len(), STACK_COUNT);
    assert_eq!(pages[0].stack.file_ids.len(), FILE_COUNT);
    pages[0].stack.file_ids[1] = pages[0].stack.file_ids[0].clone();
    preindex_manifest(&mut connection, &manifest);
    preindex_chunk(
        &mut connection,
        0,
        &pages[0].stack.id,
        &serde_json::to_vec(&pages[0]).expect("duplicate stack file ids JSON"),
    );
    preindex_valid_sibling(&mut connection);
    assert_eq!(count(&mut connection, "review_analysis"), 2);
    drop(connection);
    let connection = open_in(directory.path());
    assert_surviving_sibling(directory.path(), connection, &seeded_id("f7"));
}

#[test]
fn file_index_migration_round_trips_generated_large_analyses() {
    const CASES: [(usize, usize); 3] = [(1_669, 668), (1_666, 666), (1_666, 666)];
    const TOTAL_FILES: usize = 5_001;
    const TOTAL_STACKS: usize = 2_000;
    assert_eq!(CASES.iter().map(|(files, _)| files).sum::<usize>(), TOTAL_FILES);
    assert_eq!(CASES.iter().map(|(_, stacks)| stacks).sum::<usize>(), TOTAL_STACKS);
    let mut surviving = 0;
    for (file_count, stack_count) in CASES {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
        let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
        assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
        seed_chain(&mut connection, &seeded_oid("b2"));
        seed_current_comparison(&mut connection);
        let (analysis, inventory) = large_analysis_and_inventory_for(file_count, stack_count);
        analysis.validated_against(&inventory).expect("generated analysis validates");
        let (manifest, pages) =
            analysis.manifest_and_pages(&inventory, "test-generation").expect("generated pages");
        assert_eq!(pages.len(), stack_count);
        preindex_manifest(&mut connection, &manifest);
        for page in &pages {
            preindex_chunk(
                &mut connection,
                i32::try_from(page.ordinal).expect("ordinal fits"),
                &page.stack.id,
                &serde_json::to_vec(page).expect("page JSON"),
            );
        }
        drop(connection);
        let mut connection = open_in(directory.path());
        assert_eq!(count(&mut connection, "review_analysis"), 1);
        assert_eq!(count(&mut connection, "review_analysis_chunk"), stack_count as i64);
        assert_eq!(count(&mut connection, "review_analysis_file_index"), file_count as i64);
        connection.run_pending_migrations(MIGRATIONS).expect("current migrations");
        let loaded_manifest = get_review_analysis_manifest(&mut connection, &scope())
            .expect("manifest read")
            .expect("manifest exists");
        assert_eq!(loaded_manifest, manifest);
        let page = get_review_analysis_page(
            &mut connection,
            &scope(),
            u32::try_from(stack_count - 1).expect("last ordinal fits"),
        )
        .expect("page read")
        .expect("page exists");
        assert_eq!(page, pages[stack_count - 1]);
        let last_file = analysis.files.last().expect("last file exists");
        assert_eq!(
            get_review_analysis_file(&mut connection, &scope(), &last_file.id)
                .expect("file lookup"),
            Some(last_file.clone()),
        );
        assert_reopen_indexed(directory.path(), connection, file_count as i64, stack_count as i64);
        surviving += 1;
    }
    assert_eq!(surviving, CASES.len());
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
        revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
        let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
        assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
        seed_chain(&mut connection, &seeded_oid("b2"));
        preindex_analysis(&mut connection, &payload);
        preindex_valid_sibling(&mut connection);
        assert_eq!(count(&mut connection, "review_analysis"), 2);
        assert_eq!(count(&mut connection, "review_analysis_chunk"), 2);
        drop(connection);
        let connection = open_in(directory.path());
        assert_surviving_sibling(directory.path(), connection, &seeded_id("f7"));
    }
}

fn assert_invalid_sibling_payloads(manifest: Value, page: Value) {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    preindex_analysis(&mut connection, &page_payload());
    let valid_id = seeded_id("f6");
    let invalid_id = seeded_id("f7");
    let mut manifest = manifest;
    manifest["scope"]["baseOid"] = json!(seeded_oid("a2").as_str());
    let invalid_manifest = serde_json::to_vec(&manifest).expect("invalid manifest JSON");
    let invalid_page = serde_json::to_vec(&page).expect("invalid page JSON");
    if let Ok(decoded_manifest) =
        serde_json::from_slice::<ReviewAnalysisManifest>(&invalid_manifest)
        && let Ok(decoded_page) = serde_json::from_slice::<ReviewAnalysisPage>(&invalid_page)
    {
        assert!(
            shared_types::ReviewAnalysis::from_pages(decoded_manifest, vec![decoded_page]).is_err()
        );
    }
    diesel::sql_query(
        "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
         pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
         payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
         SELECT ?1, provider_account_id, provider_repository_id, pull_request_id, ?2, \
         head_oid, schema_version, is_valid, ?3, ?4, reconciliation_digest, \
         candidate_metadata, saved_at, invalidated_at FROM review_analysis WHERE id = ?5",
    )
    .bind::<Text, _>(invalid_id.as_str())
    .bind::<Text, _>(seeded_oid("a2"))
    .bind::<Binary, _>(invalid_manifest.clone())
    .bind::<Integer, _>(i32::try_from(invalid_manifest.len()).expect("manifest length"))
    .bind::<Text, _>(valid_id.as_str())
    .execute(&mut connection)
    .expect("invalid manifest fixture");
    diesel::sql_query(
        "INSERT INTO review_analysis_chunk \
         (review_analysis_id, ordinal, stack_id, payload, payload_bytes) \
         SELECT ?1, ordinal, stack_id, ?2, ?3 FROM review_analysis_chunk \
         WHERE review_analysis_id = ?4",
    )
    .bind::<Text, _>(invalid_id.as_str())
    .bind::<Binary, _>(invalid_page.clone())
    .bind::<Integer, _>(i32::try_from(invalid_page.len()).expect("page length"))
    .bind::<Text, _>(valid_id.as_str())
    .execute(&mut connection)
    .expect("invalid page fixture");
    assert_eq!(count(&mut connection, "review_analysis"), 2);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 2);
    drop(connection);
    let connection = open_in(directory.path());
    assert_surviving_sibling(directory.path(), connection, &valid_id);
}

#[test]
fn file_index_migration_discards_invalid_json_shapes_without_losing_valid_analysis() {
    let (manifest, _) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    let manifest = serde_json::to_value(&manifest).expect("manifest value");
    let page: Value = serde_json::from_slice(&page_payload()).expect("page value");
    let file_id = analysis().files[0].id.clone();
    let cases = [
        ("scalar fileIds", Some(json!("bad")), None),
        ("object fileIds", Some(json!({"0": file_id.clone()})), None),
        ("null chunk files", None, Some(Value::Null)),
        ("non-integer ordinal key", Some(json!({"not-an-ordinal": file_id})), None),
    ];
    assert_eq!(cases.len(), 4);
    for (_name, file_ids, files) in cases {
        let mut invalid_manifest = manifest.clone();
        let mut invalid_page = page.clone();
        if let Some(file_ids) = file_ids {
            invalid_manifest["fileIds"] = file_ids;
        }
        if let Some(files) = files {
            invalid_page["files"] = files;
        }
        assert_invalid_sibling_payloads(invalid_manifest, invalid_page);
    }
}

#[test]
fn file_index_migration_discards_unknown_manifest_fields_and_text_confidence() {
    let (manifest, _) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    let manifest = serde_json::to_value(&manifest).expect("manifest value");
    let page: Value = serde_json::from_slice(&page_payload()).expect("page value");
    let mut text_confidence = manifest.clone();
    text_confidence["confidence"] = json!("high");
    assert_invalid_sibling_payloads(text_confidence, page.clone());
    let mut unknown_field = manifest.clone();
    unknown_field["unknownField"] = json!(true);
    assert_invalid_sibling_payloads(unknown_field, page.clone());
    let mut combined = manifest;
    combined["confidence"] = json!("high");
    combined["unknownField"] = json!(true);
    assert_invalid_sibling_payloads(combined, page);
}

#[test]
fn file_index_migration_discards_non_repository_relative_page_path() {
    let (manifest, _) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    let manifest = serde_json::to_value(&manifest).expect("manifest value");
    let mut page: Value = serde_json::from_slice(&page_payload()).expect("page value");
    page["files"][0]["path"] = json!("../outside.rs");
    assert_invalid_sibling_payloads(manifest, page);
}

#[test]
fn file_index_migration_discards_invalid_nested_review_structures() {
    let (manifest, _) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    let manifest = serde_json::to_value(&manifest).expect("manifest value");
    let page: Value = serde_json::from_slice(&page_payload()).expect("page value");
    let mut nested_file = page.clone();
    nested_file["files"][0]["unknownField"] = json!(true);
    let mut ranking = page.clone();
    ranking["files"][0]["ranking"]["orderRank"] = json!(7);
    let mut section = page.clone();
    section["files"][0]["sectionTree"] = json!({"sections": [], "branches": []});
    let mut relation = page.clone();
    relation["relations"] = json!([{
        "fromNodeId": {"kind": "file", "fileId": "file-unavailable"},
        "toNodeId": {"kind": "file", "fileId": "file-unavailable"},
        "kind": "siblingPath",
        "weight": 1,
        "evidence": {"kind": "pathAffinity", "sharedPrefix": "src"}
    }]);
    let mut tree = page.clone();
    tree["fileTree"]["tree"]["branches"] = json!([{
        "parentId": "file-unavailable",
        "childId": "file-unavailable",
        "order": 0,
        "explanation": "Invalid self edge"
    }]);
    let cases = [nested_file, ranking, section, relation, tree];
    assert_eq!(cases.len(), 5);
    for case in cases {
        assert_invalid_sibling_payloads(manifest.clone(), case);
    }
}

#[test]
fn file_index_migration_propagates_storage_failure_without_deleting_analysis() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FILE_INDEX_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
    assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
    seed_chain(&mut connection, &seeded_oid("b2"));
    preindex_analysis(&mut connection, &page_payload());
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    connection.batch_execute("DROP TABLE review_analysis_chunk").expect("remove chunk storage");
    drop(connection);
    let database = sql_database_path(directory.path());
    let outcome = open_migrated(&database);
    assert!(matches!(outcome, Err(shared_errors::Error::Store { .. })));
    let mut connection =
        SqliteConnection::establish(database.to_str().expect("utf-8 database path"))
            .expect("inspect failed migration");
    assert_eq!(count(&mut connection, "review_analysis"), 1);
}

#[derive(diesel::QueryableByName)]
struct IdRow {
    #[diesel(sql_type = Text)]
    id: String,
}

#[test]
fn indexed_file_lookup_projects_generation_without_manifest_payload() {
    let source = include_str!("../src/sql/repositories/review_analysis.rs");
    let lookup = source
        .split_once("fn get_review_analysis_file_cached(")
        .expect("file lookup")
        .1
        .split_once("pub(crate) fn current_review_analysis_scope(")
        .expect("file lookup boundary")
        .0;
    assert!(lookup.contains("fetch_review_analysis_file_header(connection, scope)"));
    assert!(!lookup.contains("fetch_review_analysis_row("));
    assert!(!lookup.contains("serde_json::"));
    assert!(!lookup.contains("row.payload"));
    let header = source
        .split_once("struct DbReviewAnalysisFileHeader {")
        .expect("file header")
        .1
        .split_once("struct DbNewReviewAnalysis")
        .expect("file header boundary")
        .0;
    assert!(header.contains("generation: String"));
    assert!(header.contains("order_rule_digest: String"));
    assert!(!header.contains("payload: Vec<u8>"));
}
