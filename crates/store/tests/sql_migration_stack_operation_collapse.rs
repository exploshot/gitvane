// see NGG-449
mod sql_support;

use diesel::prelude::*;
use store::{
    StackOperationRecord, StackOperationStateRecord, StoredStackMergeBaseCollapse,
    StoredStackStepState, StoredStackSyntheticAnchorVerdict,
};

use crate::sql_support::{
    open_before_durable, revert_through, scratch, seeded_id, stack, stack_edge, stack_node,
    stack_operation, stack_step, STACK_REPOSITORY_IDENTITY,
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
const V23_OPERATION_INSERT: &str = "INSERT INTO stack_operation \
     (id, stack_id, repository_identity, kind, state, paused_json, failure_detail, created_at, \
      updated_at, merge_base_collapse_json) VALUES ($1, $2, $3, 'restack', 'planned', NULL, NULL, 0, 0, $4)";
const V23_STEP_INSERT: &str = "INSERT INTO stack_operation_step \
     (operation_id, ordinal, branch_name, action_json, state, resolution) \
     VALUES ($1, $2, $3, $4, 'pending', NULL)";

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

fn insert_operation_at_v23(connection: &mut SqliteConnection, operation: &StackOperationRecord) {
    let collapse_json = serde_json::to_string(&operation.merge_base_collapses)
        .expect("collapse fixture serializes");
    diesel::sql_query(V23_OPERATION_INSERT)
        .bind::<diesel::sql_types::Text, _>(operation.id.as_str())
        .bind::<diesel::sql_types::Text, _>(operation.stack_id.as_str())
        .bind::<diesel::sql_types::Text, _>(operation.repository_identity.as_str())
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(
            collapse_json.as_str(),
        ))
        .execute(connection)
        .expect("v23 operation inserted");
    for step in &operation.steps {
        diesel::sql_query(V23_STEP_INSERT)
            .bind::<diesel::sql_types::Text, _>(operation.id.as_str())
            .bind::<diesel::sql_types::Integer, _>(step.ordinal)
            .bind::<diesel::sql_types::Text, _>(step.branch_name.as_str())
            .bind::<diesel::sql_types::Text, _>(LEGACY_ACTION_JSON)
            .execute(connection)
            .expect("v23 step inserted");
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
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, COLLAPSE_VERSION);
    assert!(
        !collapse_column_present(&mut connection),
        "the reverted schema must not already carry the collapse column"
    );

    insert_legacy_operation(&mut connection);
    let before = branches_in_order(&mut connection);
    assert_eq!(before.len(), LEGACY_STEPS, "the migration must have legacy steps to carry forward");

    crate::sql_support::apply_remaining_historical_migrations(&mut connection);

    assert!(collapse_column_present(&mut connection), "the migration must add the column");
    let after = collapses_in_order(&mut connection);
    assert_eq!(after.len(), 1, "the legacy operation must survive the upgrade");
    assert!(after.iter().all(Option::is_none), "no legacy collapse may be invented: {after:?}");
    assert_eq!(branches_in_order(&mut connection), before);
}

#[test]
fn reverting_the_collapse_migration_drops_the_column_and_keeps_every_operation() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());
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
    insert_operation_at_v23(&mut connection, &operation);
    let stored = collapses_in_order(&mut connection);
    assert_eq!(stored.len(), 1, "the journal must hold the operation this test reverts");
    let serialized = stored[0].as_deref().expect("the journalled collapse must be stored");
    assert!(serialized.contains(FORK_OID), "the stored json must carry the fork: {serialized}");
    let reloaded: Vec<StoredStackMergeBaseCollapse> =
        serde_json::from_str(serialized).expect("the journalled collapse must parse");
    assert_eq!(reloaded, vec![collapse_of("feature")]);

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
    let mut connection = open_before_durable(directory.path());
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
    insert_operation_at_v23(&mut connection, &operation);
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

    #[derive(QueryableByName)]
    struct RawCollapse {
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
        merge_base_collapse_json: Option<String>,
    }
    let reloaded =
        diesel::sql_query("SELECT merge_base_collapse_json FROM stack_operation WHERE id = $1")
            .bind::<diesel::sql_types::Text, _>(operation.id.as_str())
            .get_result::<RawCollapse>(&mut connection)
            .expect("operation collapse reloaded");
    let collapse = reloaded.merge_base_collapse_json.expect("collapse present");
    let parsed: Vec<StoredStackMergeBaseCollapse> =
        serde_json::from_str(&collapse).expect("legacy collapse parses");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].fork_oid, FORK_OID);
    assert_eq!(parsed[0].anchor_verdict, StoredStackSyntheticAnchorVerdict::Unrecorded);
}
