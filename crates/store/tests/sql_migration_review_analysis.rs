use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::{open_migrated, sql_database_path};

use crate::sql_support::{
    added_names, applied_migration_versions, apply_next_migration, open_before_review_analysis,
    revert_through, scratch, seed_chain_before_review_publication, seeded_oid, user_table_names,
};

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

const REVIEW_ANALYSIS_VERSION: &str = "00000000000025";
const REVIEW_PUBLICATION_VERSION: &str = "00000000000026";
const REVIEW_PUBLICATION_STATE_TABLE: &str = "pull_request_review_publication_state";
const REVIEW_PUBLICATION_TRIGGERS: [&str; 3] = [
    "pull_request_review_comparison_projection_insert",
    "pull_request_review_comparison_projection_update",
    "pull_request_review_comparison_projection_delete",
];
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

fn trigger_names(connection: &mut diesel::SqliteConnection) -> Vec<String> {
    use crate::sql_support::catalog::sqlite_master::dsl;

    dsl::sqlite_master
        .filter(dsl::object_type.eq("trigger"))
        .select(dsl::name)
        .load(connection)
        .expect("trigger names")
}

#[test]
fn review_analysis_migration_adds_the_five_private_projection_tables() {
    let directory = scratch();
    let mut connection = open_before_review_analysis(directory.path());
    let seeded_head = seeded_oid("b2");
    seed_chain_before_review_publication(&mut connection, &seeded_head);
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty(), "the migration seam must begin with application tables");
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
    let populated_expansions =
        diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis_node_expansion")
            .get_result::<Count>(&mut connection)
            .expect("populated expansion count")
            .count;
    assert_eq!(populated_expansions, 2, "valid expansion rows must be present");
    connection
        .batch_execute(&format!("DELETE FROM review_analysis WHERE id = '{analysis}'"))
        .expect("analysis deletion");
    let remaining_expansions =
        diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis_node_expansion")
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
    use store::sql_schema::pull_request::dsl as pull_request_dsl;
    assert!(
        pull_request_dsl::pull_request
            .find(crate::sql_support::seeded_id("e5"))
            .select(pull_request_dsl::id)
            .first::<store::RecordId>(&mut reopened)
            .optional()
            .expect("pre-migration pull request survives down migration")
            .is_some()
    );
    let migrated_again = apply_next_migration(&mut reopened);
    assert_eq!(migrated_again, REVIEW_ANALYSIS_VERSION);
    drop(reopened);
    let reopened_again = open_migrated(&path).expect("up-down-up database reopens");
    drop(reopened_again);
}

#[test]
fn review_publication_migration_round_trips_nonempty_and_refuses_lossy_down() {
    let directory = scratch();
    let mut connection = open_before_review_analysis(directory.path());
    let seeded_head = seeded_oid("b2");
    seed_chain_before_review_publication(&mut connection, &seeded_head);
    let head = seeded_head.as_str();
    assert_eq!(apply_next_migration(&mut connection), REVIEW_ANALYSIS_VERSION);

    let account = crate::sql_support::seeded_id("c3");
    let repository = crate::sql_support::seeded_id("d4");
    let pull_request = crate::sql_support::seeded_id("e5");
    let source_id = "11".repeat(32);
    let successor_id = "22".repeat(32);
    let base = "10".repeat(20);
    let digest = "a".repeat(64);
    let source_analysis = format!(
        "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
         pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
         payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
         VALUES ('{source_id}', '{account}', '{repository}', '{pull_request}', '{base}', \
         '{head}', '1', 1, x'01', 1, '{digest}', '{{}}', 1700000000, NULL)"
    );
    connection.batch_execute(&source_analysis).expect("v25 analysis fixture");
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis_node_expansion \
             (id, review_analysis_id, node_kind, file_id, section_id) \
             VALUES (1, '{source_id}', 'file', 'source-file', NULL)"
        ))
        .expect("v25 expansion fixture");

    assert_eq!(apply_next_migration(&mut connection), REVIEW_PUBLICATION_VERSION);
    let publication_triggers = trigger_names(&mut connection);
    for trigger in REVIEW_PUBLICATION_TRIGGERS {
        assert!(
            publication_triggers.iter().any(|existing| existing == trigger),
            "missing {trigger}"
        );
    }
    let published_states =
        diesel::sql_query("SELECT COUNT(*) AS count FROM pull_request_review_publication_state")
            .get_result::<Count>(&mut connection)
            .expect("publication state count")
            .count;
    assert_eq!(published_states, 1);
    let migrated_rows = diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis")
        .get_result::<Count>(&mut connection)
        .expect("migrated analysis count")
        .count;
    let migrated_expansions =
        diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis_node_expansion")
            .get_result::<Count>(&mut connection)
            .expect("migrated expansion count")
            .count;
    assert_eq!(migrated_rows, 1);
    assert_eq!(migrated_expansions, 1);

    connection
        .batch_execute(&format!(
            "UPDATE review_analysis SET is_valid = 0, invalidated_at = 1700000001 \
             WHERE id = '{source_id}'"
        ))
        .expect("source analysis invalidated");
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
             pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
             payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
             VALUES ('{successor_id}', '{account}', '{repository}', '{pull_request}', '{base}', \
             '{head}', '1', 0, x'01', 1, '{digest}', '{{}}', 1700000002, 1700000002)"
        ))
        .expect("v26 retained duplicate fixture");
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis_node_expansion \
             (id, review_analysis_id, node_kind, file_id, section_id) \
             VALUES (2, '{successor_id}', 'file', 'successor-file', NULL)"
        ))
        .expect("v26 successor expansion fixture");

    assert!(connection.revert_last_migration(store::MIGRATIONS).is_err());
    assert!(
        applied_migration_versions(&mut connection)
            .iter()
            .any(|version| version == REVIEW_PUBLICATION_VERSION)
    );
    assert!(
        user_table_names(&mut connection).iter().any(|name| name == REVIEW_PUBLICATION_STATE_TABLE)
    );
    let retained_rows = diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis")
        .get_result::<Count>(&mut connection)
        .expect("retained analysis count after failed down")
        .count;
    let retained_expansions =
        diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis_node_expansion")
            .get_result::<Count>(&mut connection)
            .expect("retained expansion count after failed down")
            .count;
    assert_eq!(retained_rows, 2);
    assert_eq!(retained_expansions, 2);

    connection
        .batch_execute(&format!("DELETE FROM review_analysis WHERE id = '{successor_id}'"))
        .expect("successor removed for representable down");
    assert_eq!(
        connection
            .revert_last_migration(store::MIGRATIONS)
            .expect("representable v26 down")
            .to_string(),
        REVIEW_PUBLICATION_VERSION
    );
    assert!(
        user_table_names(&mut connection).iter().all(|name| name != REVIEW_PUBLICATION_STATE_TABLE)
    );
    let downgraded_triggers = trigger_names(&mut connection);
    for trigger in REVIEW_PUBLICATION_TRIGGERS {
        assert!(
            downgraded_triggers.iter().all(|existing| existing != trigger),
            "retained {trigger} after down migration"
        );
    }
    let downgraded_rows = diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis")
        .get_result::<Count>(&mut connection)
        .expect("downgraded analysis count")
        .count;
    let downgraded_expansions =
        diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis_node_expansion")
            .get_result::<Count>(&mut connection)
            .expect("downgraded expansion count")
            .count;
    assert_eq!(downgraded_rows, 1);
    assert_eq!(downgraded_expansions, 1);

    assert_eq!(apply_next_migration(&mut connection), REVIEW_PUBLICATION_VERSION);
    let remigrated_triggers = trigger_names(&mut connection);
    for trigger in REVIEW_PUBLICATION_TRIGGERS {
        assert!(
            remigrated_triggers.iter().any(|existing| existing == trigger),
            "missing remigrated {trigger}"
        );
    }
    let remigrated_states =
        diesel::sql_query("SELECT COUNT(*) AS count FROM pull_request_review_publication_state")
            .get_result::<Count>(&mut connection)
            .expect("remigrated publication state count")
            .count;
    let remigrated_rows = diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis")
        .get_result::<Count>(&mut connection)
        .expect("remigrated analysis count")
        .count;
    let remigrated_expansions =
        diesel::sql_query("SELECT COUNT(*) AS count FROM review_analysis_node_expansion")
            .get_result::<Count>(&mut connection)
            .expect("remigrated expansion count")
            .count;
    assert_eq!(remigrated_states, 1);
    assert_eq!(remigrated_rows, 1);
    assert_eq!(remigrated_expansions, 1);
}
