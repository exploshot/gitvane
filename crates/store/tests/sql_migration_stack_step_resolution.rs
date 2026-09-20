// see NGG-403
mod sql_support;

use diesel::prelude::*;
use store::{StackOperationStateRecord, StoredStackResolutionTier, StoredStackStepState};

use crate::sql_support::{
    open_before_durable, revert_through, scratch, seeded_id, stack, stack_edge, stack_node,
    stack_operation, stack_step_resolved, STACK_REPOSITORY_IDENTITY,
};

const RESOLUTION_VERSION: &str = "00000000000020";
const STACK_ID: &str = "stack-resolution";
const OPERATION_SEED: &str = "21";
const LEGACY_STEPS: usize = 2;
const LEGACY_BRANCHES: [&str; LEGACY_STEPS] = ["feature", "base"];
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
     (id, stack_id, repository_identity, kind, state, paused_json, failure_detail, created_at, updated_at) \
     VALUES ($1, $2, $3, 'restack', 'planned', NULL, NULL, 0, 0)";
const V23_STEP_INSERT: &str = "INSERT INTO stack_operation_step \
     (operation_id, ordinal, branch_name, action_json, state, resolution) \
     VALUES ($1, $2, $3, $4, 'pending', $5)";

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

fn insert_operation_at_v23(
    connection: &mut SqliteConnection,
    operation: &store::StackOperationRecord,
) {
    diesel::sql_query(V23_OPERATION_INSERT)
        .bind::<diesel::sql_types::Text, _>(operation.id.as_str())
        .bind::<diesel::sql_types::Text, _>(operation.stack_id.as_str())
        .bind::<diesel::sql_types::Text, _>(operation.repository_identity.as_str())
        .execute(connection)
        .expect("v23 operation inserted");
    for step in &operation.steps {
        let resolution = match step.ordinal {
            0 => Some("synthetic_anchor"),
            _ => Some("cherry_pick"),
        };
        diesel::sql_query(V23_STEP_INSERT)
            .bind::<diesel::sql_types::Text, _>(operation.id.as_str())
            .bind::<diesel::sql_types::Integer, _>(step.ordinal)
            .bind::<diesel::sql_types::Text, _>(step.branch_name.as_str())
            .bind::<diesel::sql_types::Text, _>(LEGACY_ACTION_JSON)
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(resolution)
            .execute(connection)
            .expect("v23 step inserted");
    }
}

fn branches_in_order(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::stack_operation_step::dsl;

    dsl::stack_operation_step
        .order(dsl::ordinal.asc())
        .select(dsl::branch_name)
        .load::<String>(connection)
        .expect("stored step branches")
}

fn resolutions_in_order(connection: &mut SqliteConnection) -> Vec<Option<String>> {
    use store::sql_schema::stack_operation_step::dsl;

    dsl::stack_operation_step
        .order(dsl::ordinal.asc())
        .select(dsl::resolution)
        .load::<Option<String>>(connection)
        .expect("stored step resolutions")
}

fn resolution_column_present(connection: &mut SqliteConnection) -> bool {
    use store::sql_schema::stack_operation_step::dsl;

    dsl::stack_operation_step.select(dsl::resolution).load::<Option<String>>(connection).is_ok()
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

// see NGG-403: a step journalled before the column existed has no recorded
// tier, and inventing cherry_pick would claim a provenance nobody observed.
#[test]
fn upgrading_past_the_resolution_migration_leaves_every_legacy_step_unresolved() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, RESOLUTION_VERSION);
    assert!(
        !resolution_column_present(&mut connection),
        "the reverted schema must not already carry resolution"
    );

    insert_legacy_operation(&mut connection);
    let before = branches_in_order(&mut connection);
    assert_eq!(before.len(), LEGACY_STEPS, "the migration must have legacy steps to carry forward");

    crate::sql_support::apply_remaining_historical_migrations(&mut connection);

    assert!(resolution_column_present(&mut connection), "the migration must add the column");
    let after = resolutions_in_order(&mut connection);
    assert_eq!(after.len(), LEGACY_STEPS);
    assert!(after.iter().all(Option::is_none), "no legacy tier may be invented: {after:?}");
    assert_eq!(branches_in_order(&mut connection), before);
}

#[test]
fn reverting_the_resolution_migration_drops_the_column_and_keeps_every_step() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());
    seed_stack(&mut connection);

    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![
            stack_step_resolved(
                0,
                "feature",
                StoredStackStepState::Pending,
                StoredStackResolutionTier::SyntheticAnchor,
            ),
            stack_step_resolved(
                1,
                "base",
                StoredStackStepState::Pending,
                StoredStackResolutionTier::CherryPick,
            ),
        ],
    );
    insert_operation_at_v23(&mut connection, &operation);
    let stored = resolutions_in_order(&mut connection);
    assert_eq!(stored.len(), LEGACY_STEPS, "the journal must hold the steps this test reverts");
    assert_eq!(stored, vec![Some("synthetic_anchor".to_string()), Some("cherry_pick".to_string())]);

    revert_through(&mut connection, RESOLUTION_VERSION);

    assert!(!resolution_column_present(&mut connection), "the down must drop the column");
    assert_eq!(
        branches_in_order(&mut connection),
        vec!["feature".to_string(), "base".to_string()],
        "reverting must not drop the journalled steps"
    );
}
