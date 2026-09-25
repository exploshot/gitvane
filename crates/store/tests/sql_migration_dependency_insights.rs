mod sql_support;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{
    created_table_names, open_before_stack_binding_source_repository, scratch, user_table_names,
};

const DEPENDENCY_INSIGHTS_VERSION: &str = "00000000000029";
const REVIEW_MARKS_VERSION: &str = "00000000000030";
const LOCAL_CHECKS_VERSION: &str = "00000000000031";
const STEP_DISPATCH_VERSION: &str = "00000000000032";
const PROVIDER_REPOSITORY_CASE_VERSION: &str = "00000000000033";
const FROZEN_BRANCHES_VERSION: &str = "00000000000034";
const STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";
const UP_SQL: &str = include_str!("../migrations/00000000000029_dependency_insights/up.sql");
const REVIEW_MARKS_TABLES: [&str; 2] = ["review_mark_head", "review_mark"];
const LOCAL_CHECKS_TABLES: [&str; 2] = ["local_check_definitions", "local_check_runs"];
const CORPUS_POINTER_TABLE: &str = "advisory_corpus_pointer";
const ANALYSIS_PROVENANCE_TABLE: &str = "dependency_analysis_provenance";
const MIGRATION_TABLES: [&str; 2] = [CORPUS_POINTER_TABLE, ANALYSIS_PROVENANCE_TABLE];
const DIGEST_HEX_LENGTH: usize = 64;
const REPOSITORY_IDENTITY: &str = "/workspace/ngg";
const HEAD_OID: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const ANALYZED_AT: i64 = 1_700_000_000;

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

fn row_count(connection: &mut SqliteConnection, table: &str) -> i64 {
    diesel::sql_query(format!("SELECT COUNT(*) AS count FROM {table}"))
        .get_result::<Count>(connection)
        .expect("row count query")
        .count
}

fn digest() -> String {
    "a".repeat(DIGEST_HEX_LENGTH)
}

fn insert_corpus_pointer(
    connection: &mut SqliteConnection,
    singleton: i64,
    source: &str,
    revision: &str,
    freshness: &str,
    occupied_bytes: i64,
    budget_bytes: i64,
) -> QueryResult<()> {
    connection.batch_execute(&format!(
        "INSERT INTO advisory_corpus_pointer (singleton, corpus_path, advisory_source, \
         bundle_revision_sha256, fetched_at, freshness, occupied_bytes, budget_bytes, \
         record_count) VALUES ({singleton}, 'advisories.sqlite3', '{source}', '{revision}', \
         {ANALYZED_AT}, '{freshness}', {occupied_bytes}, {budget_bytes}, 1)"
    ))
}

fn insert_analysis_provenance(
    connection: &mut SqliteConnection,
    head_oid: &str,
    ecosystem: &str,
    schema_version: i64,
    freshness: &str,
) -> QueryResult<()> {
    connection.batch_execute(&format!(
        "INSERT INTO dependency_analysis_provenance (repository_identity, head_oid, ecosystem, \
         schema_version, advisory_source, bundle_revision_sha256, fetched_at, freshness, \
         analyzed_at) VALUES ('{REPOSITORY_IDENTITY}', '{head_oid}', '{ecosystem}', \
         {schema_version}, 'osvBulkExport', '{}', {ANALYZED_AT}, '{freshness}', {ANALYZED_AT})",
        digest()
    ))
}

#[test]
fn dependency_insights_migration_drops_only_its_own_tables() {
    let mut declared = created_table_names(UP_SQL);
    declared.sort();
    let mut expected = MIGRATION_TABLES.map(str::to_owned).to_vec();
    expected.sort();
    assert_eq!(declared, expected);

    let directory = scratch();
    let mut connection = open_before_stack_binding_source_repository(directory.path());
    let reverted_structural =
        connection.revert_last_migration(MIGRATIONS).expect("revert structural resolution");
    assert_eq!(reverted_structural.to_string(), STRUCTURAL_RESOLUTION_VERSION);
    let reverted_frozen =
        connection.revert_last_migration(MIGRATIONS).expect("revert frozen branches");
    assert_eq!(reverted_frozen.to_string(), FROZEN_BRANCHES_VERSION);
    let reverted_case =
        connection.revert_last_migration(MIGRATIONS).expect("revert provider repository case");
    assert_eq!(reverted_case.to_string(), PROVIDER_REPOSITORY_CASE_VERSION);
    let reverted_dispatch =
        connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    assert_eq!(reverted_dispatch.to_string(), STEP_DISPATCH_VERSION);
    let before_local_checks_revert = user_table_names(&mut connection);
    assert!(before_local_checks_revert.len() > LOCAL_CHECKS_TABLES.len());
    for table in LOCAL_CHECKS_TABLES {
        assert!(before_local_checks_revert.iter().any(|name| name == table));
    }
    let reverted_local_checks =
        connection.revert_last_migration(MIGRATIONS).expect("revert local checks");
    assert_eq!(reverted_local_checks.to_string(), LOCAL_CHECKS_VERSION);
    let after_local_checks_revert = user_table_names(&mut connection);
    assert_eq!(
        after_local_checks_revert.len(),
        before_local_checks_revert.len() - LOCAL_CHECKS_TABLES.len()
    );
    for table in LOCAL_CHECKS_TABLES {
        assert!(!after_local_checks_revert.iter().any(|name| name == table));
    }

    let before_review_marks_revert = after_local_checks_revert;
    assert!(before_review_marks_revert.len() > REVIEW_MARKS_TABLES.len());
    for table in REVIEW_MARKS_TABLES {
        assert!(
            before_review_marks_revert.iter().any(|name| name == table),
            "{table} must exist once migrated"
        );
    }
    let reverted_review_marks =
        connection.revert_last_migration(MIGRATIONS).expect("revert review marks");
    assert_eq!(reverted_review_marks.to_string(), REVIEW_MARKS_VERSION);
    let after_review_marks_revert = user_table_names(&mut connection);
    for table in REVIEW_MARKS_TABLES {
        assert!(
            !after_review_marks_revert.iter().any(|name| name == table),
            "{table} must not survive a revert of the migration that created it"
        );
    }
    assert_eq!(
        after_review_marks_revert.len(),
        before_review_marks_revert.len() - REVIEW_MARKS_TABLES.len()
    );
    let surviving_review_marks: Vec<&String> = before_review_marks_revert
        .iter()
        .filter(|name| !REVIEW_MARKS_TABLES.contains(&name.as_str()))
        .collect();
    assert!(!surviving_review_marks.is_empty());
    for table in surviving_review_marks {
        assert!(after_review_marks_revert.contains(table));
    }

    let before_revert = user_table_names(&mut connection);
    assert!(
        before_revert.len() > MIGRATION_TABLES.len(),
        "the migrated database must carry the whole schema, not only these tables"
    );
    for table in MIGRATION_TABLES {
        assert!(before_revert.iter().any(|name| name == table), "{table} must exist once migrated");
    }

    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert dependency insights");
    assert_eq!(reverted.to_string(), DEPENDENCY_INSIGHTS_VERSION);
    let after_revert = user_table_names(&mut connection);
    for table in MIGRATION_TABLES {
        assert!(
            !after_revert.iter().any(|name| name == table),
            "{table} must not survive a revert of the migration that created it"
        );
    }
    let surviving: Vec<&String> =
        before_revert.iter().filter(|name| !MIGRATION_TABLES.contains(&name.as_str())).collect();
    assert!(
        !surviving.is_empty(),
        "the pre-existing schema must be non-empty for this to prove anything"
    );
    for table in surviving {
        assert!(
            after_revert.contains(table),
            "the down script must drop nothing but its own tables, yet {table} is gone"
        );
    }

    let applied = connection.run_next_migration(MIGRATIONS).expect("re-apply dependency insights");
    assert_eq!(applied.to_string(), DEPENDENCY_INSIGHTS_VERSION);
    let reapplied_review_marks =
        connection.run_next_migration(MIGRATIONS).expect("re-apply review marks");
    assert_eq!(reapplied_review_marks.to_string(), REVIEW_MARKS_VERSION);
    let reapplied_local_checks =
        connection.run_next_migration(MIGRATIONS).expect("re-apply local checks");
    assert_eq!(reapplied_local_checks.to_string(), LOCAL_CHECKS_VERSION);
    let reapplied_dispatch =
        connection.run_next_migration(MIGRATIONS).expect("re-apply dispatch states");
    assert_eq!(reapplied_dispatch.to_string(), STEP_DISPATCH_VERSION);
    let reapplied_case =
        connection.run_next_migration(MIGRATIONS).expect("re-apply provider repository case");
    assert_eq!(reapplied_case.to_string(), PROVIDER_REPOSITORY_CASE_VERSION);
    let reapplied = user_table_names(&mut connection);
    assert_eq!(reapplied.len(), before_local_checks_revert.len());
    for table in REVIEW_MARKS_TABLES {
        assert_eq!(row_count(&mut connection, table), 0);
    }
    for table in MIGRATION_TABLES {
        assert_eq!(row_count(&mut connection, table), 0);
    }
    for table in LOCAL_CHECKS_TABLES {
        assert_eq!(row_count(&mut connection, table), 0);
    }
}

#[test]
fn the_corpus_pointer_is_a_single_budgeted_row_naming_a_known_source() {
    let directory = scratch();
    let mut connection = open_before_stack_binding_source_repository(directory.path());
    insert_corpus_pointer(
        &mut connection,
        1,
        "osvBulkExport",
        &digest(),
        "fresh",
        1_024,
        1_073_741_824,
    )
    .expect("a budgeted corpus pointer is accepted");
    assert_eq!(row_count(&mut connection, CORPUS_POINTER_TABLE), 1);

    let refused = [
        (
            "a second singleton row",
            2_i64,
            "osvBulkExport",
            digest(),
            "fresh",
            1_024_i64,
            100_000_000_i64,
        ),
        ("an unknown advisory source", 1, "npmRegistry", digest(), "fresh", 1_024, 100_000_000),
        (
            "a truncated bundle digest",
            1,
            "osvBulkExport",
            "a".repeat(63),
            "fresh",
            1_024,
            100_000_000,
        ),
        ("an unmodelled freshness", 1, "osvBulkExport", digest(), "recent", 1_024, 100_000_000),
        (
            "occupancy beyond the budget",
            1,
            "osvBulkExport",
            digest(),
            "fresh",
            200_000_000,
            100_000_000,
        ),
        ("a budget below the minimum", 1, "osvBulkExport", digest(), "fresh", 1_024, 67_108_863),
        ("a budget above the maximum", 1, "osvBulkExport", digest(), "fresh", 1_024, 8_589_934_593),
    ];
    assert_eq!(refused.len(), 7, "each refusal clause in the up script needs its own case");
    for (case, singleton, source, revision, freshness, occupied, budget) in refused {
        assert!(
            insert_corpus_pointer(
                &mut connection,
                singleton,
                source,
                &revision,
                freshness,
                occupied,
                budget
            )
            .is_err(),
            "the corpus pointer must refuse {case}"
        );
    }
    assert_eq!(row_count(&mut connection, CORPUS_POINTER_TABLE), 1);
}

#[test]
fn analysis_provenance_is_keyed_by_repository_head_and_ecosystem() {
    let directory = scratch();
    let mut connection = open_before_stack_binding_source_repository(directory.path());
    let ecosystems = ["npm", "cratesIo"];
    assert_eq!(ecosystems.len(), 2, "provenance is recorded per enabled ecosystem");
    for ecosystem in ecosystems {
        insert_analysis_provenance(&mut connection, HEAD_OID, ecosystem, 1, "fresh")
            .expect("one provenance row per ecosystem at a revision");
    }
    assert_eq!(row_count(&mut connection, ANALYSIS_PROVENANCE_TABLE), 2);

    let other_head = "c3".repeat(20);
    insert_analysis_provenance(&mut connection, &other_head, "npm", 1, "stale")
        .expect("a second revision keeps its own provenance");
    assert_eq!(row_count(&mut connection, ANALYSIS_PROVENANCE_TABLE), 3);

    assert!(
        insert_analysis_provenance(&mut connection, HEAD_OID, "npm", 1, "fresh").is_err(),
        "a repository, head and ecosystem may carry only one provenance row"
    );
    assert!(
        insert_analysis_provenance(&mut connection, HEAD_OID, "pypi", 1, "fresh").is_err(),
        "an ecosystem outside the modelled enum must be refused"
    );
    assert!(
        insert_analysis_provenance(&mut connection, HEAD_OID, "npm", 0, "fresh").is_err(),
        "a schema version below the first release must be refused"
    );
    assert!(
        insert_analysis_provenance(&mut connection, HEAD_OID, "npm", 1, "recent").is_err(),
        "an unmodelled freshness must be refused"
    );
    assert_eq!(row_count(&mut connection, ANALYSIS_PROVENANCE_TABLE), 3);
}

#[test]
fn invalid_freshness_is_accepted_alongside_the_other_advisory_states() {
    let directory = scratch();
    let mut connection = open_before_stack_binding_source_repository(directory.path());
    insert_corpus_pointer(
        &mut connection,
        1,
        "osvBulkExport",
        &digest(),
        "invalid",
        0,
        100_000_000,
    )
    .expect("the corpus pointer must model a future-dated fetch as invalid, not refuse it");
    assert_eq!(row_count(&mut connection, CORPUS_POINTER_TABLE), 1);

    insert_analysis_provenance(&mut connection, HEAD_OID, "npm", 1, "invalid")
        .expect("provenance must model a future-dated fetch as invalid, not refuse it");
    assert_eq!(row_count(&mut connection, ANALYSIS_PROVENANCE_TABLE), 1);
}
