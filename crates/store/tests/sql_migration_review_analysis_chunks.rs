use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{Binary, Integer, Text};
use diesel_migrations::MigrationHarness;
use serde_json::{json, Value};
use shared_types::{ReviewAnalysisManifest, ReviewAnalysisPage};
use store::{
    get_review_analysis_file, get_review_analysis_manifest, get_review_analysis_page,
    replace_current_review_comparison, MIGRATIONS,
};

use crate::sql_review_analysis::{
    analysis, capture, inventory, large_analysis_and_inventory_for, scope,
};
use crate::sql_support::{open_in, scratch, seed_chain, seeded_id, seeded_oid};

const CHUNK_MIGRATION_VERSION: &str = "00000000000043";
const GENERATION_MIGRATION_VERSION: &str = "00000000000044";
const FILE_INDEX_MIGRATION_VERSION: &str = "00000000000045";
const LARGE_MIGRATION_FILE_COUNT: usize = 5_000;
const LARGE_MIGRATION_STACK_COUNT: usize = 300;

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
    preindex_manifest(connection, &manifest);
    preindex_chunk(connection, 0, &analysis.stacks[0].id, chunk_payload);
}

fn preindex_manifest(connection: &mut SqliteConnection, manifest: &ReviewAnalysisManifest) {
    let manifest_payload = serde_json::to_vec(&manifest).expect("manifest JSON");
    let analysis_id = seeded_id("f6");
    let scope = scope();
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
    let analysis_id = seeded_id("f6");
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

#[test]
fn file_index_migration_indexes_every_file_in_large_analysis() {
    use store::sql_schema::review_analysis_file_index;

    let directory = scratch();
    let mut connection = open_in(directory.path());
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
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
    assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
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
fn file_index_migration_discards_analysis_with_empty_file_inventory() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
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
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 1);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
    assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
    assert_eq!(count(&mut connection, "review_analysis"), 0);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 0);
    assert_eq!(count(&mut connection, "review_analysis_file_index"), 0);
}

#[test]
fn file_index_migration_discards_duplicate_stack_ids() {
    const FILE_COUNT: usize = 4;
    const STACK_COUNT: usize = 2;
    let migration = include_str!("../migrations/00000000000045_review_analysis_file_index/up.sql");
    assert!(migration.contains("GROUP BY analysis_id, stack_id HAVING COUNT(*) > 1"));
    let directory = scratch();
    let mut connection = open_in(directory.path());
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
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    assert_eq!(
        count(&mut connection, "review_analysis_chunk"),
        i64::try_from(STACK_COUNT).expect("stack count fits")
    );
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
    assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
    assert_eq!(count(&mut connection, "review_analysis"), 0);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 0);
    assert_eq!(count(&mut connection, "review_analysis_file_index"), 0);
}

#[test]
fn file_index_migration_discards_duplicate_stack_file_ids() {
    const FILE_COUNT: usize = 2;
    const STACK_COUNT: usize = 1;
    let directory = scratch();
    let mut connection = open_in(directory.path());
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
    assert_eq!(count(&mut connection, "review_analysis"), 1);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
    assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
    assert_eq!(count(&mut connection, "review_analysis"), 0);
    assert_eq!(count(&mut connection, "review_analysis_chunk"), 0);
    assert_eq!(count(&mut connection, "review_analysis_file_index"), 0);
}

#[test]
fn file_index_migration_round_trips_generated_large_analyses() {
    const CASES: [(usize, usize); 3] = [(1_668, 668), (1_666, 666), (1_666, 666)];
    const TOTAL_FILES: usize = 5_000;
    const TOTAL_STACKS: usize = 2_000;
    assert_eq!(CASES.iter().map(|(files, _)| files).sum::<usize>(), TOTAL_FILES);
    assert_eq!(CASES.iter().map(|(_, stacks)| stacks).sum::<usize>(), TOTAL_STACKS);
    let mut surviving = 0;
    for (file_count, stack_count) in CASES {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
        assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
        seed_chain(&mut connection, &seeded_oid("b2"));
        replace_current_review_comparison(&mut connection, &scope(), &capture("main"))
            .expect("comparison saved");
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
        let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
        assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
        assert_eq!(count(&mut connection, "review_analysis"), 1);
        assert_eq!(count(&mut connection, "review_analysis_chunk"), stack_count as i64);
        assert_eq!(count(&mut connection, "review_analysis_file_index"), file_count as i64);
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

#[test]
fn file_index_migration_discards_invalid_json_shapes_without_losing_valid_analysis() {
    let (manifest, _) =
        analysis().manifest_and_pages(&inventory(), "test-generation").expect("valid pages");
    let valid_page = page_payload();
    let file_id = analysis().files[0].id.clone();
    let invalid_cases = [
        ("scalar fileIds", json!("bad"), false),
        ("object fileIds", json!({"0": file_id.clone()}), false),
        ("scalar chunk files", Value::Null, true),
        ("non-integer ordinal key", json!({"not-an-ordinal": file_id}), false),
    ];
    assert_eq!(invalid_cases.len(), 4);
    for (name, file_ids, invalid_chunk_files) in invalid_cases {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert file index");
        assert_eq!(reverted.to_string(), FILE_INDEX_MIGRATION_VERSION);
        seed_chain(&mut connection, &seeded_oid("b2"));
        preindex_analysis(&mut connection, &valid_page);
        let valid_id = seeded_id("f6");
        let invalid_id = seeded_id("f7");
        let mut invalid_manifest = serde_json::to_value(&manifest).expect("manifest value");
        if !invalid_chunk_files {
            invalid_manifest["fileIds"] = file_ids;
        }
        let invalid_manifest = serde_json::to_vec(&invalid_manifest).expect("invalid manifest");
        let mut invalid_page: Value = serde_json::from_slice(&valid_page).expect("page value");
        if invalid_chunk_files {
            invalid_page["files"] = json!("bad");
        }
        let invalid_page = serde_json::to_vec(&invalid_page).expect("invalid page");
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
        assert_eq!(count(&mut connection, "review_analysis"), 2, "{name}");
        assert_eq!(count(&mut connection, "review_analysis_chunk"), 2, "{name}");
        let applied = connection.run_next_migration(MIGRATIONS).expect("apply file index");
        assert_eq!(applied.to_string(), FILE_INDEX_MIGRATION_VERSION);
        assert_eq!(count(&mut connection, "review_analysis"), 1, "{name}");
        assert_eq!(count(&mut connection, "review_analysis_chunk"), 1, "{name}");
        assert_eq!(count(&mut connection, "review_analysis_file_index"), 1, "{name}");
        let surviving_id: String = diesel::sql_query("SELECT id FROM review_analysis")
            .get_result::<IdRow>(&mut connection)
            .expect("surviving analysis")
            .id;
        assert_eq!(surviving_id, valid_id.as_str(), "{name}");
    }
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
        .split_once("pub(crate) fn fetch_review_analysis_payload(")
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
