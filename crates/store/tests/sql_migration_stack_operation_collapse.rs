// see NGG-449
mod sql_support;

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::{
    StackOperationRecord, StackOperationStateRecord, StoredStackMergeBaseCollapse,
    StoredStackStepState, StoredStackSyntheticAnchorVerdict,
};

use crate::sql_support::{
    open_in, revert_through, scratch, seeded_id, stack, stack_edge, stack_node, stack_operation,
    stack_step, STACK_REPOSITORY_IDENTITY,
};

const COLLAPSE_VERSION: &str = "00000000000021";
const STACK_ID: &str = "stack-collapse";
const OPERATION_SEED: &str = "23";
const LEGACY_STEPS: usize = 2;
const LEGACY_BRANCHES: [&str; LEGACY_STEPS] = ["feature", "base"];
const FORK_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const GRAPH_MERGE_BASE_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const RECOVERED_ANCHOR_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";
const ANCHOR_VERDICT_FIELD: &str = "anchor_verdict";
const LEGACY_COLLAPSE_JSON: &str = "[{\"branch_name\":\"feature\",\
     \"fork_oid\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\
     \"graph_merge_base_oid\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\
     \"recovered_anchor_oid\":\"cccccccccccccccccccccccccccccccccccccccc\"}]";
const LEGACY_COLLAPSE_UPDATE: &str =
    "UPDATE stack_operation SET merge_base_collapse_json = $1 WHERE id = $2";
const LEGACY_ACTION_JSON: &str = "{\"kind\":\"ref_update\",\"ref_name\":\"refs/heads/feature\",\
     \"expected_oid\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\
     \"new_oid\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\
     \"backup_ref\":\"refs/stack-backup/feature\"}";
const OPERATION_INSERT: &str = "INSERT INTO stack_operation \
     (id, stack_id, repository_identity, kind, state, paused_json, failure_detail, created_at, \
      updated_at) VALUES ($1, $2, $3, 'restack', 'completed', NULL, NULL, 0, 0)";
const STEP_INSERT: &str = "INSERT INTO stack_operation_step \
     (operation_id, ordinal, branch_name, action_json, state) \
     VALUES ($1, $2, $3, $4, 'applied')";

fn insert_legacy_operation(connection: &mut SqliteConnection) {
    diesel::sql_query(OPERATION_INSERT)
        .bind::<diesel::sql_types::Text, _>(seeded_id(OPERATION_SEED).as_str())
        .bind::<diesel::sql_types::Text, _>(STACK_ID)
        .bind::<diesel::sql_types::Text, _>(STACK_REPOSITORY_IDENTITY)
        .execute(connection)
        .expect("legacy stack operation inserted");
    for (ordinal, branch_name) in LEGACY_BRANCHES.iter().enumerate() {
        let ordinal = i32::try_from(ordinal).expect("fixture ordinal fits i32");
        diesel::sql_query(STEP_INSERT)
            .bind::<diesel::sql_types::Text, _>(seeded_id(OPERATION_SEED).as_str())
            .bind::<diesel::sql_types::Integer, _>(ordinal)
            .bind::<diesel::sql_types::Text, _>(*branch_name)
            .bind::<diesel::sql_types::Text, _>(LEGACY_ACTION_JSON)
            .execute(connection)
            .expect("legacy stack operation step inserted");
    }
}

fn operation_ids(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::stack_operation::dsl;

    dsl::stack_operation
        .order(dsl::id.asc())
        .select(dsl::id)
        .load::<String>(connection)
        .expect("stored operation ids")
}

fn branches_in_order(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::stack_operation_step::dsl;

    dsl::stack_operation_step
        .order(dsl::ordinal.asc())
        .select(dsl::branch_name)
        .load::<String>(connection)
        .expect("stored step branches")
}

fn collapses_in_order(connection: &mut SqliteConnection) -> Vec<Option<String>> {
    use store::sql_schema::stack_operation::dsl;

    dsl::stack_operation
        .order(dsl::id.asc())
        .select(dsl::merge_base_collapse_json)
        .load::<Option<String>>(connection)
        .expect("stored operation collapses")
}

fn collapse_column_present(connection: &mut SqliteConnection) -> bool {
    use store::sql_schema::stack_operation::dsl;

    dsl::stack_operation
        .select(dsl::merge_base_collapse_json)
        .load::<Option<String>>(connection)
        .is_ok()
}

fn seed_stack(connection: &mut SqliteConnection) {
    let record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    );
    store::write_stack(connection, &record).expect("stack seeded");
}

fn collapse_of(branch_name: &str) -> StoredStackMergeBaseCollapse {
    StoredStackMergeBaseCollapse {
        branch_name: branch_name.to_string(),
        fork_oid: FORK_OID.to_string(),
        graph_merge_base_oid: GRAPH_MERGE_BASE_OID.to_string(),
        recovered_anchor_oid: Some(RECOVERED_ANCHOR_OID.to_string()),
        anchor_verdict: StoredStackSyntheticAnchorVerdict::Recovered,
    }
}

// see NGG-449: an operation journalled before the column existed observed no
// collapse, and inventing one would claim a diagnostic nobody computed.
#[test]
fn upgrading_past_the_collapse_migration_leaves_every_legacy_operation_without_one() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, COLLAPSE_VERSION);
    assert!(
        !collapse_column_present(&mut connection),
        "the reverted schema must not already carry the collapse column"
    );

    insert_legacy_operation(&mut connection);
    let before = branches_in_order(&mut connection);
    assert_eq!(before.len(), LEGACY_STEPS, "the migration must have legacy steps to carry forward");

    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");

    assert!(collapse_column_present(&mut connection), "the migration must add the column");
    let after = collapses_in_order(&mut connection);
    assert_eq!(after.len(), 1, "the legacy operation must survive the upgrade");
    assert!(after.iter().all(Option::is_none), "no legacy collapse may be invented: {after:?}");
    assert_eq!(branches_in_order(&mut connection), before);
}

#[test]
fn reverting_the_collapse_migration_drops_the_column_and_keeps_every_operation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let operation = StackOperationRecord {
        merge_base_collapses: vec![collapse_of("feature")],
        ..stack_operation(
            STACK_ID,
            STACK_REPOSITORY_IDENTITY,
            StackOperationStateRecord::Planned,
            vec![
                stack_step(0, "feature", StoredStackStepState::Pending),
                stack_step(1, "base", StoredStackStepState::Pending),
            ],
        )
    };
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");
    let stored = collapses_in_order(&mut connection);
    assert_eq!(stored.len(), 1, "the journal must hold the operation this test reverts");
    let serialized = stored[0].as_deref().expect("the journalled collapse must be stored");
    assert!(serialized.contains(FORK_OID), "the stored json must carry the fork: {serialized}");

    let reloaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation reloaded")
            .expect("operation present");
    assert_eq!(reloaded.merge_base_collapses, vec![collapse_of("feature")]);

    revert_through(&mut connection, COLLAPSE_VERSION);

    assert!(!collapse_column_present(&mut connection), "the down must drop the column");
    assert_eq!(
        operation_ids(&mut connection),
        vec![operation.id.as_str().to_string()],
        "reverting must not cascade the operation away"
    );
    assert_eq!(
        branches_in_order(&mut connection),
        vec!["feature".to_string(), "base".to_string()],
        "reverting must not drop the journalled steps"
    );
}

// see NGG-427: the verdict rides the existing json payload, not a new column, so
// a collapse journalled before it existed must read back as Unrecorded.
#[test]
fn a_collapse_journalled_before_the_anchor_verdict_reads_back_as_unrecorded() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let operation = StackOperationRecord {
        merge_base_collapses: vec![collapse_of("feature")],
        ..stack_operation(
            STACK_ID,
            STACK_REPOSITORY_IDENTITY,
            StackOperationStateRecord::Planned,
            vec![stack_step(0, "feature", StoredStackStepState::Pending)],
        )
    };
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");
    let journalled = collapses_in_order(&mut connection);
    assert_eq!(journalled.len(), 1, "the journal must hold the operation this test rewrites");
    let serialized = journalled[0].as_deref().expect("the journalled collapse must be stored");
    assert!(
        serialized.contains(ANCHOR_VERDICT_FIELD),
        "a freshly journalled collapse must carry the verdict: {serialized}"
    );

    let rewritten = diesel::sql_query(LEGACY_COLLAPSE_UPDATE)
        .bind::<diesel::sql_types::Text, _>(LEGACY_COLLAPSE_JSON)
        .bind::<diesel::sql_types::Text, _>(operation.id.as_str())
        .execute(&mut connection)
        .expect("legacy collapse payload written");
    assert_eq!(rewritten, 1, "the legacy payload must replace exactly one row");
    assert!(!LEGACY_COLLAPSE_JSON.contains(ANCHOR_VERDICT_FIELD));

    let reloaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation reloaded")
            .expect("operation present");
    assert_eq!(reloaded.merge_base_collapses.len(), 1);
    assert_eq!(reloaded.merge_base_collapses[0].fork_oid, FORK_OID);
    assert_eq!(
        reloaded.merge_base_collapses[0].anchor_verdict,
        StoredStackSyntheticAnchorVerdict::Unrecorded
    );
}
