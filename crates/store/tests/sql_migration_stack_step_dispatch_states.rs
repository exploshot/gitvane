mod sql_support;

use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_types::{StackSubmissionLayer, StackSubmissionRemoteTip};
use store::{
    StackOperationStateRecord, StoredStackOperationKind, StoredStackResolutionTier,
    StoredStackStepAction, StoredStackStepState, MIGRATIONS,
};

use crate::sql_support::{
    applied_migration_versions, open_in, scratch, stack, stack_edge, stack_node, stack_operation,
    stack_step, STACK_REPOSITORY_IDENTITY,
};

const STEP_DISPATCH_VERSION: &str = "00000000000032";
const LOCAL_CHECKS_VERSION: &str = "00000000000031";
const MIGRATION_COUNT: usize = 32;
const STACK_ID: &str = "stack-step-dispatch";
const STEP_STATES: [StoredStackStepState; 2] =
    [StoredStackStepState::Dispatching, StoredStackStepState::Uncertain];

fn seed_stack(connection: &mut SqliteConnection) {
    let record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    );
    store::write_stack(connection, &record).expect("stack seeded");
}

fn step_rows(
    connection: &mut SqliteConnection,
) -> Vec<(String, i32, String, String, String, Option<String>, i32)> {
    use store::sql_schema::stack_operation_step::dsl;

    dsl::stack_operation_step
        .order(dsl::ordinal.asc())
        .select((
            dsl::operation_id,
            dsl::ordinal,
            dsl::branch_name,
            dsl::action_json,
            dsl::state,
            dsl::resolution,
            dsl::action_version,
        ))
        .load(connection)
        .expect("step columns read")
}

#[test]
fn stack_step_dispatch_states_is_the_latest_gap_free_migration_and_reverts_cleanly() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), MIGRATION_COUNT);
    let versions: Vec<String> =
        embedded.iter().map(|migration| migration.name().version().to_string()).collect();
    let expected_versions: Vec<String> =
        (1..=MIGRATION_COUNT).map(|version| format!("{version:014}")).collect();
    assert_eq!(versions, expected_versions);
    assert_eq!(versions[MIGRATION_COUNT - 1], STEP_DISPATCH_VERSION);

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.len(), MIGRATION_COUNT);
    assert_eq!(applied.last().map(String::as_str), Some(STEP_DISPATCH_VERSION));
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    assert_eq!(reverted.to_string(), STEP_DISPATCH_VERSION);
    let after_revert = applied_migration_versions(&mut connection);
    assert_eq!(after_revert.len(), MIGRATION_COUNT - 1);
    assert_eq!(after_revert.last().map(String::as_str), Some(LOCAL_CHECKS_VERSION));
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("re-apply dispatch states");
    assert_eq!(reapplied.to_string(), STEP_DISPATCH_VERSION);
}

#[test]
fn stack_step_dispatch_states_round_trip_through_the_step_journal() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);
    let steps = STEP_STATES
        .iter()
        .enumerate()
        .map(|(ordinal, state)| stack_step(i32::try_from(ordinal).unwrap(), "feature", *state))
        .collect();
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        steps,
    );
    store::begin_stack_operation(&mut connection, &operation).expect("step journal seeded");
    drop(connection);

    let mut connection = open_in(directory.path());
    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("step journal read")
            .expect("operation exists");
    assert_eq!(loaded.steps.len(), operation.steps.len());
    assert_eq!(loaded.steps.len(), STEP_STATES.len());
    let states: Vec<StoredStackStepState> = loaded.steps.iter().map(|step| step.state).collect();
    assert_eq!(states, STEP_STATES);
}

#[test]
fn stack_step_dispatch_states_revert_refuses_a_dispatching_or_uncertain_row() {
    assert!(!STEP_STATES.is_empty());
    for state in STEP_STATES {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        seed_stack(&mut connection);
        let operation = stack_operation(
            STACK_ID,
            STACK_REPOSITORY_IDENTITY,
            StackOperationStateRecord::Planned,
            vec![stack_step(0, "feature", state)],
        );
        store::begin_stack_operation(&mut connection, &operation).expect("step journal seeded");
        assert!(connection.revert_last_migration(MIGRATIONS).is_err());
        let applied = applied_migration_versions(&mut connection);
        assert_eq!(applied.last().map(String::as_str), Some(STEP_DISPATCH_VERSION));
        let loaded =
            store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
                .expect("journal read after refused downgrade")
                .expect("operation survives refused downgrade");
        assert_eq!(loaded.steps.len(), operation.steps.len());
        assert_eq!(loaded.steps[0].state, state);
    }
}

#[test]
fn stack_step_dispatch_states_preserve_resolution_and_action_version_columns() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    assert_eq!(reverted.to_string(), STEP_DISPATCH_VERSION);
    seed_stack(&mut connection);
    let mut operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![stack_step(0, "feature", StoredStackStepState::Pending)],
    );
    operation.kind = StoredStackOperationKind::Submit;
    operation.steps[0].action = StoredStackStepAction::LeasePush {
        remote_name: "origin".to_string(),
        layer: StackSubmissionLayer {
            branch_name: "feature".to_string(),
            tip_oid: "a".repeat(40),
            provider_binding: None,
        },
        lease_fence: StackSubmissionRemoteTip::Absent,
    };
    operation.steps[0].resolution = Some(StoredStackResolutionTier::SyntheticAnchor);
    store::begin_stack_operation(&mut connection, &operation).expect("operation seeded at 31");
    let before = step_rows(&mut connection);
    assert!(!before.is_empty(), "the seeded step set must be populated");
    assert_eq!(before.len(), operation.steps.len());
    assert_eq!(before[0].5.as_deref(), Some("synthetic_anchor"));
    assert_eq!(before[0].6, 2);

    let applied = connection.run_next_migration(MIGRATIONS).expect("apply dispatch states");
    assert_eq!(applied.to_string(), STEP_DISPATCH_VERSION);
    let after = step_rows(&mut connection);
    assert_eq!(after.len(), before.len());
    assert_eq!(after, before);
}
