mod sql_support;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{
    open_before_stack_binding_source_repository, scratch, seed_chain, seeded_id, seeded_oid,
};

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

const REVIEW_ANALYSIS_V2_VERSION: &str = "00000000000028";
const DEPENDENCY_INSIGHTS_VERSION: &str = "00000000000029";
const REVIEW_MARKS_VERSION: &str = "00000000000030";
const LOCAL_CHECKS_VERSION: &str = "00000000000031";
const STEP_DISPATCH_VERSION: &str = "00000000000032";
const PROVIDER_REPOSITORY_CASE_VERSION: &str = "00000000000033";
const FROZEN_BRANCHES_VERSION: &str = "00000000000034";
const STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";

fn row_count(connection: &mut SqliteConnection, query: &str) -> i64 {
    diesel::sql_query(query).get_result::<Count>(connection).expect("row count query").count
}

#[test]
fn v1_review_analysis_rows_are_purged_and_v2_rows_survive_the_migration() {
    let directory = scratch();
    let mut connection = open_before_stack_binding_source_repository(directory.path());
    let reverted_structural =
        connection.revert_last_migration(MIGRATIONS).expect("revert structural resolution");
    assert_eq!(reverted_structural.to_string(), STRUCTURAL_RESOLUTION_VERSION);
    let reverted_frozen =
        connection.revert_last_migration(MIGRATIONS).expect("revert frozen branches");
    assert_eq!(reverted_frozen.to_string(), FROZEN_BRANCHES_VERSION);
    let head = seeded_oid("b2");
    seed_chain(&mut connection, &head);
    let reverted_case =
        connection.revert_last_migration(MIGRATIONS).expect("revert provider repository case");
    assert_eq!(reverted_case.to_string(), PROVIDER_REPOSITORY_CASE_VERSION);
    let reverted_dispatch =
        connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states migration");
    assert_eq!(reverted_dispatch.to_string(), STEP_DISPATCH_VERSION);
    let reverted_local_checks =
        connection.revert_last_migration(MIGRATIONS).expect("revert local checks migration");
    assert_eq!(reverted_local_checks.to_string(), LOCAL_CHECKS_VERSION);
    let reverted_review_marks =
        connection.revert_last_migration(MIGRATIONS).expect("revert review marks migration");
    assert_eq!(reverted_review_marks.to_string(), REVIEW_MARKS_VERSION);
    let reverted_dependency_insights =
        connection.revert_last_migration(MIGRATIONS).expect("revert dependency insights migration");
    assert_eq!(reverted_dependency_insights.to_string(), DEPENDENCY_INSIGHTS_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert review analysis v2 migration");

    let account = seeded_id("c3");
    let repository = seeded_id("d4");
    let pull_request = seeded_id("e5");
    let v1_analysis = "11".repeat(32);
    let v2_analysis = "22".repeat(32);
    let base = "10".repeat(20);
    let v1_head = "b2".repeat(20);
    let v2_head = "c4".repeat(20);
    let digest = "a".repeat(64);

    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
             pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
             payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
             VALUES ('{v1_analysis}', '{account}', '{repository}', '{pull_request}', '{base}', \
             '{v1_head}', 'pr-review-analysis/v1', 1, x'01', 1, '{digest}', '{{}}', \
             1700000000, NULL)"
        ))
        .expect("v1 analysis fixture");
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis_node_expansion \
             (id, review_analysis_id, node_kind, file_id, section_id) \
             VALUES (1, '{v1_analysis}', 'file', 'v1-file', NULL)"
        ))
        .expect("v1 expansion fixture");
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis (id, provider_account_id, provider_repository_id, \
             pull_request_id, effective_base_oid, head_oid, schema_version, is_valid, payload, \
             payload_bytes, reconciliation_digest, candidate_metadata, saved_at, invalidated_at) \
             VALUES ('{v2_analysis}', '{account}', '{repository}', '{pull_request}', '{base}', \
             '{v2_head}', 'pr-review-analysis/v2', 1, x'01', 1, '{digest}', '{{}}', \
             1700000001, NULL)"
        ))
        .expect("v2 analysis fixture");
    connection
        .batch_execute(&format!(
            "INSERT INTO review_analysis_node_expansion \
             (id, review_analysis_id, node_kind, file_id, section_id) \
             VALUES (2, '{v2_analysis}', 'file', 'v2-file', NULL)"
        ))
        .expect("v2 expansion fixture");

    let seeded_analyses =
        row_count(&mut connection, "SELECT COUNT(*) AS count FROM review_analysis");
    assert_eq!(seeded_analyses, 2, "both fixture rows must exist before the migration runs");

    let applied = connection.run_next_migration(MIGRATIONS).expect("apply review analysis v2");
    assert_eq!(applied.to_string(), REVIEW_ANALYSIS_V2_VERSION);

    assert_eq!(
        row_count(
            &mut connection,
            &format!("SELECT COUNT(*) AS count FROM review_analysis WHERE id = '{v1_analysis}'"),
        ),
        0,
        "a v1 analysis row must not survive the schema v2 migration"
    );
    assert_eq!(
        row_count(
            &mut connection,
            &format!("SELECT COUNT(*) AS count FROM review_analysis WHERE id = '{v2_analysis}'"),
        ),
        1,
        "a v2 analysis row must survive the schema v2 migration unchanged"
    );
    assert_eq!(
        row_count(
            &mut connection,
            &format!(
                "SELECT COUNT(*) AS count FROM review_analysis_node_expansion \
                 WHERE review_analysis_id = '{v1_analysis}'"
            ),
        ),
        0,
        "the deleted v1 analysis must cascade-delete its node expansion rows"
    );
    assert_eq!(
        row_count(
            &mut connection,
            &format!(
                "SELECT COUNT(*) AS count FROM review_analysis_node_expansion \
                 WHERE review_analysis_id = '{v2_analysis}'"
            ),
        ),
        1,
        "the surviving v2 analysis must keep its node expansion rows"
    );
}
