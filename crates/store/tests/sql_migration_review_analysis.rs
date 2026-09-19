mod sql_support;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use store::{open_migrated, sql_database_path};

use crate::sql_support::{
    added_names, apply_next_migration, open_before_review_analysis, revert_through, scratch,
    seed_chain, seeded_oid, user_table_names,
};

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

const REVIEW_ANALYSIS_VERSION: &str = "00000000000025";
const REVIEW_ANALYSIS_TABLES: [&str; 5] = [
    "pull_request_review_comparison",
    "review_analysis",
    "review_analysis_node_expansion",
    "review_analysis_settings",
    "review_analysis_configured_teammate",
];
const REVIEW_ANALYSIS_INDEXES: [&str; 3] = [
    "review_analysis_current_lookup",
    "review_analysis_invalid_head_pruning",
    "review_analysis_node_expansion_shape",
];

fn index_names(connection: &mut diesel::SqliteConnection) -> Vec<String> {
    use crate::sql_support::catalog::sqlite_master::dsl;

    dsl::sqlite_master
        .filter(dsl::object_type.eq("index"))
        .select(dsl::name)
        .load(connection)
        .expect("index names")
}

#[test]
fn review_analysis_migration_adds_the_five_private_projection_tables() {
    let directory = scratch();
    let mut connection = open_before_review_analysis(directory.path());
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let before = user_table_names(&mut connection);
    assert!(before.len() >= 1, "the migration seam must begin with application tables");
    let existing_before: Vec<&str> = REVIEW_ANALYSIS_TABLES
        .iter()
        .filter(|name| before.iter().any(|existing| existing == **name))
        .copied()
        .collect();
    assert!(existing_before.is_empty(), "review analysis tables already exist before migration");

    let applied = apply_next_migration(&mut connection);
    assert_eq!(applied, REVIEW_ANALYSIS_VERSION);
    let after = user_table_names(&mut connection);
    let added = added_names(&after, &before);
    assert_eq!(added.len(), REVIEW_ANALYSIS_TABLES.len());
    for table in REVIEW_ANALYSIS_TABLES {
        assert!(added.iter().any(|existing| existing == table), "missing {table}");
    }
    let indexes = index_names(&mut connection);
    for index in REVIEW_ANALYSIS_INDEXES {
        assert!(indexes.iter().any(|existing| existing == index), "missing {index}");
    }
    let account = crate::sql_support::seeded_id("c3");
    let repository = crate::sql_support::seeded_id("d4");
    let pull_request = crate::sql_support::seeded_id("e5");
    let analysis = "11".repeat(32);
    let strict_analysis = "22".repeat(32);
    let length_analysis = "33".repeat(32);
    let size_analysis = "44".repeat(32);
    let state_analysis = "55".repeat(32);
    let state_null_analysis = "66".repeat(32);
    let base = "10".repeat(20);
    let head = "b2".repeat(20);
    let strict_head = "c4".repeat(20);
    let length_head = "d5".repeat(20);
    let size_head = "e6".repeat(20);
    let state_head = "f7".repeat(20);
    let state_null_head = "08".repeat(20);
    let digest = "a".repeat(64);
    let metadata = "{}";
    let valid_analysis = format!(
        "INSERT INTO review_analysis (id, provider_account_id, \
         provider_repository_id, pull_request_id, effective_base_oid, head_oid, \
         schema_version, is_valid, payload, payload_bytes, \
         reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
         VALUES ('{analysis}', '{account}', '{repository}', '{pull_request}', \
         '{base}', '{head}', '1', 1, x'01', 1, '{digest}', '{metadata}', \
         1700000000, NULL)"
    );
    connection.batch_execute(&valid_analysis).expect("valid analysis row");

    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis_settings \
                 (provider_account_id, density) VALUES ('{account}', 'invalid')"
            ))
            .is_err(),
        "density check must reject an existing account"
    );
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis (id, provider_account_id, \
                 provider_repository_id, pull_request_id, effective_base_oid, \
                 head_oid, schema_version, is_valid, payload, payload_bytes, \
                 reconciliation_digest, candidate_metadata, saved_at, \
                 invalidated_at) VALUES ('{strict_analysis}', '{account}', \
                 '{repository}', '{pull_request}', '{base}', '{strict_head}', '1', 1, \
                 'text', 4, '{digest}', '{metadata}', 1700000001, NULL)"
            ))
            .is_err(),
        "STRICT typing must reject text in a BLOB column"
    );
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis (id, provider_account_id, \
                 provider_repository_id, pull_request_id, effective_base_oid, \
                 head_oid, schema_version, is_valid, payload, payload_bytes, \
                 reconciliation_digest, candidate_metadata, saved_at, \
                 invalidated_at) VALUES ('{length_analysis}', '{account}', \
                 '{repository}', '{pull_request}', '{base}', '{length_head}', '1', 1, \
                 x'01', 2, '{digest}', '{metadata}', 1700000001, NULL)"
            ))
            .is_err(),
        "payload length check must reject mismatched byte counts"
    );
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis (id, provider_account_id, \
                 provider_repository_id, pull_request_id, effective_base_oid, \
                 head_oid, schema_version, is_valid, payload, payload_bytes, \
                 reconciliation_digest, candidate_metadata, saved_at, \
                 invalidated_at) VALUES ('{size_analysis}', '{account}', \
                 '{repository}', '{pull_request}', '{base}', '{size_head}', '1', 1, \
                 zeroblob(16777217), 16777217, '{digest}', '{metadata}', \
                 1700000001, NULL)"
            ))
            .is_err(),
        "payload size check must reject oversized rows"
    );
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis (id, provider_account_id, \
                 provider_repository_id, pull_request_id, effective_base_oid, \
                 head_oid, schema_version, is_valid, payload, payload_bytes, \
                 reconciliation_digest, candidate_metadata, saved_at, \
                 invalidated_at) VALUES ('{state_analysis}', '{account}', \
                 '{repository}', '{pull_request}', '{base}', '{state_head}', '1', 1, \
                 x'01', 1, '{digest}', '{metadata}', 1700000001, 1700000001)"
            ))
            .is_err(),
        "valid rows must not carry an invalidation timestamp"
    );
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis (id, provider_account_id, \
                 provider_repository_id, pull_request_id, effective_base_oid, \
                 head_oid, schema_version, is_valid, payload, payload_bytes, \
                 reconciliation_digest, candidate_metadata, saved_at, \
                 invalidated_at) VALUES ('{state_analysis}', '{account}', \
                 '{repository}', '{pull_request}', '{base}', '{state_head}', '1', 0, \
                 x'01', 1, '{digest}', '{metadata}', 1700000001, NULL)"
            ))
            .is_err(),
        "invalid rows must carry an invalidation timestamp"
    );
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis_settings \
             (provider_account_id, density) VALUES ('{account}', '1x')"
        ))
        .expect("valid density control");
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis (id, provider_account_id, \
             provider_repository_id, pull_request_id, effective_base_oid, \
             head_oid, schema_version, is_valid, payload, payload_bytes, \
             reconciliation_digest, candidate_metadata, saved_at, \
             invalidated_at) VALUES ('{state_null_analysis}', '{account}', \
             '{repository}', '{pull_request}', '{base}', '{state_null_head}', \
             '1', 1, x'01', 1, '{digest}', '{metadata}', 1700000002, NULL)"
        ))
        .expect("valid analysis control");

    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis_node_expansion \
             (review_analysis_id, node_kind, file_id, section_id) \
             VALUES ('{analysis}', 'file', 'file-1', NULL)"
        ))
        .expect("valid file expansion");
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis_node_expansion \
                 (review_analysis_id, node_kind, file_id, section_id) \
                 VALUES ('{analysis}', 'file', 'file-1', 'section-1')"
            ))
            .is_err(),
        "file nodes must not carry a section id"
    );
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis_node_expansion \
                 (review_analysis_id, node_kind, file_id, section_id) \
                 VALUES ('{analysis}', 'section', 'file-2', NULL)"
            ))
            .is_err(),
        "section nodes must carry a section id"
    );
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis_node_expansion \
             (review_analysis_id, node_kind, file_id, section_id) \
             VALUES ('{analysis}', 'section', 'file-2', 'section-1')"
        ))
        .expect("valid section expansion");
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis_node_expansion \
                 (review_analysis_id, node_kind, file_id, section_id) \
                 VALUES ('{analysis}', 'section', 'file-2', 'section-1')"
            ))
            .is_err(),
        "duplicate section nodes must be rejected"
    );
    assert!(
        connection
            .batch_execute(&format!(
                "INSERT INTO review_analysis_node_expansion \
                 (review_analysis_id, node_kind, file_id, section_id) \
                 VALUES ('{analysis}', 'file', 'file-1', NULL)"
            ))
            .is_err(),
        "duplicate file nodes must be rejected"
    );
    let populated_expansions = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM review_analysis_node_expansion",
    )
    .get_result::<Count>(&mut connection)
    .expect("populated expansion count")
    .count;
    assert_eq!(populated_expansions, 2, "valid expansion rows must be present");
    connection
        .batch_execute(&format!(
            "DELETE FROM review_analysis WHERE id = '{analysis}'"
        ))
        .expect("analysis deletion");
    let remaining_expansions = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM review_analysis_node_expansion",
    )
    .get_result::<Count>(&mut connection)
    .expect("expansion count")
    .count;
    assert_eq!(remaining_expansions, 0, "analysis deletion cascades expansions");
    drop(connection);

    let path = sql_database_path(directory.path());
    let mut reopened = open_migrated(&path).expect("current database reopens after migration");
    assert!(
        store::find_pull_request(&mut reopened, &crate::sql_support::seeded_id("e5"))
            .expect("pre-migration pull request reads")
            .is_some(),
        "pre-migration data must survive migration 25"
    );
    revert_through(&mut reopened, REVIEW_ANALYSIS_VERSION);
    let reverted_tables = user_table_names(&mut reopened);
    assert!(
        REVIEW_ANALYSIS_TABLES
            .iter()
            .all(|table| !reverted_tables.iter().any(|existing| existing == table)),
        "migration 25 down must remove its tables"
    );
    assert!(
        store::find_pull_request(&mut reopened, &crate::sql_support::seeded_id("e5"))
            .expect("pre-migration pull request survives down migration")
            .is_some()
    );
    let migrated_again = apply_next_migration(&mut reopened);
    assert_eq!(migrated_again, REVIEW_ANALYSIS_VERSION);
    drop(reopened);
    let reopened_again = open_migrated(&path).expect("up-down-up database reopens");
    drop(reopened_again);
}
