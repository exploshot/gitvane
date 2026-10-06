use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel::sql_types::Text;
use diesel_migrations::MigrationHarness;
use shared_types::{StackSubmissionLayer, StackSubmissionRemoteTip};
use store::{
    MIGRATIONS, StackOperationStateRecord, StoredStackOperationKind, StoredStackResolutionTier,
    StoredStackStepAction, StoredStackStepState,
};

use crate::sql_support::{
    STACK_BINDING_SOURCE_REPOSITORY_VERSION, STACK_REPOSITORY_IDENTITY, applied_migration_versions,
    migration_number, open_before_stack_binding_source_repository, open_in, revert_after, scratch,
    stack_operation, stack_step, stack_step_resolved,
};

const STEP_DISPATCH_VERSION: &str = "00000000000032";
const STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";
const LOCAL_CHECKS_VERSION: &str = "00000000000031";
const RECORDED_RESOLUTION_VERSION: &str = "00000000000037";
const MIGRATION_COUNT: usize = 82;
const WAITING_MIGRATION_VERSION: &str = "00000000000084";
const STACK_ID: &str = "stack-step-dispatch";
const STEP_STATES: [StoredStackStepState; 2] =
    [StoredStackStepState::Dispatching, StoredStackStepState::Uncertain];

type StepRow = (String, i32, String, String, String, Option<String>, i32);
type ForeignKeyRow = (i32, i32, String, String, String, String, String, String);

fn seed_stack(connection: &mut SqliteConnection) {
    crate::sql_support::seed_historical_stack_without_edges(
        connection,
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
    );
}

fn step_rows(connection: &mut SqliteConnection) -> Vec<StepRow> {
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

#[derive(QueryableByName)]
struct TableColumn {
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Text)]
    r#type: String,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    notnull: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pk: i32,
}

#[derive(QueryableByName)]
struct ForeignKey {
    #[diesel(sql_type = diesel::sql_types::Integer)]
    id: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    seq: i32,
    #[diesel(sql_type = Text)]
    table: String,
    #[diesel(sql_type = Text)]
    from: String,
    #[diesel(sql_type = Text)]
    to: String,
    #[diesel(sql_type = Text)]
    on_update: String,
    #[diesel(sql_type = Text)]
    on_delete: String,
    #[diesel(column_name = "match")]
    #[diesel(sql_type = Text)]
    match_rule: String,
}

#[derive(QueryableByName)]
struct TableDefinition {
    #[diesel(sql_type = Text)]
    sql: String,
}

#[derive(Debug, PartialEq, Eq)]
struct StepTableStructure {
    columns: Vec<(String, String, i32, i32)>,
    foreign_keys: Vec<ForeignKeyRow>,
    sql: String,
}

fn step_table_structure(connection: &mut SqliteConnection) -> StepTableStructure {
    let columns = diesel::sql_query("PRAGMA table_xinfo('stack_operation_step')")
        .load::<TableColumn>(connection)
        .expect("step table columns read")
        .into_iter()
        .map(|column| (column.name, column.r#type, column.notnull, column.pk))
        .collect();
    let foreign_keys = diesel::sql_query("PRAGMA foreign_key_list('stack_operation_step')")
        .load::<ForeignKey>(connection)
        .expect("step table foreign keys read")
        .into_iter()
        .map(|key| {
            (
                key.id,
                key.seq,
                key.table,
                key.from,
                key.to,
                key.on_update,
                key.on_delete,
                key.match_rule,
            )
        })
        .collect();
    let definition = diesel::sql_query(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'stack_operation_step'",
    )
    .get_result::<TableDefinition>(connection)
    .expect("step table definition read");
    StepTableStructure { columns, foreign_keys, sql: definition.sql }
}

fn normalize_state_check(sql: &str) -> String {
    let start = sql.find("state TEXT NOT NULL CHECK (").expect("state check exists");
    let end = sql[start..].find("),").expect("state check ends before resolution") + start + 1;
    let mut normalized = sql.to_string();
    normalized.replace_range(start..end, "state TEXT NOT NULL CHECK (<state-values>)");
    normalized
}

fn assert_step_table_structure_matches(expected: &StepTableStructure, actual: &StepTableStructure) {
    assert_eq!(actual.columns, expected.columns);
    assert_eq!(actual.foreign_keys, expected.foreign_keys);
    assert_eq!(normalize_state_check(&actual.sql), normalize_state_check(&expected.sql));
    assert_eq!(actual.foreign_keys.len(), 1);
    assert_eq!(actual.foreign_keys[0].2, "stack_operation");
    assert_eq!(actual.foreign_keys[0].3, "operation_id");
    assert_eq!(actual.foreign_keys[0].4, "id");
    assert_eq!(actual.foreign_keys[0].6, "CASCADE");
}

#[test]
fn stack_step_dispatch_states_precedes_the_latest_gap_free_migration_and_reverts_cleanly() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), MIGRATION_COUNT);
    let versions: Vec<String> =
        embedded.iter().map(|migration| migration.name().version().to_string()).collect();
    let expected_versions: Vec<String> = (1..MIGRATION_COUNT)
        .map(|version| format!("{version:014}"))
        .chain([WAITING_MIGRATION_VERSION.to_owned()])
        .collect();
    assert_eq!(versions, expected_versions);
    assert_eq!(
        versions[migration_number(RECORDED_RESOLUTION_VERSION) - 1],
        RECORDED_RESOLUTION_VERSION
    );
    assert_eq!(
        versions[migration_number(STACK_BINDING_SOURCE_REPOSITORY_VERSION) - 1],
        STACK_BINDING_SOURCE_REPOSITORY_VERSION
    );
    assert_eq!(
        versions[migration_number(STRUCTURAL_RESOLUTION_VERSION) - 1],
        STRUCTURAL_RESOLUTION_VERSION
    );
    assert_eq!(versions[migration_number(STEP_DISPATCH_VERSION) - 1], STEP_DISPATCH_VERSION);

    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, STEP_DISPATCH_VERSION);
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.len(), migration_number(STEP_DISPATCH_VERSION));
    assert_eq!(applied.last().map(String::as_str), Some(STEP_DISPATCH_VERSION));
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    assert_eq!(reverted.to_string(), STEP_DISPATCH_VERSION);
    let after_revert = applied_migration_versions(&mut connection);
    assert_eq!(after_revert.len(), migration_number(STEP_DISPATCH_VERSION) - 1);
    assert_eq!(after_revert.last().map(String::as_str), Some(LOCAL_CHECKS_VERSION));
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("re-apply dispatch states");
    assert_eq!(reapplied.to_string(), STEP_DISPATCH_VERSION);
}

#[test]
fn stack_step_dispatch_states_preserve_table_structure_and_cascade_foreign_key() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, STEP_DISPATCH_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    assert_eq!(reverted.to_string(), STEP_DISPATCH_VERSION);
    let after_31 = step_table_structure(&mut connection);

    connection.run_next_migration(MIGRATIONS).expect("apply dispatch states");
    let after_up = step_table_structure(&mut connection);
    assert_step_table_structure_matches(&after_31, &after_up);

    connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    let after_down = step_table_structure(&mut connection);
    assert_step_table_structure_matches(&after_31, &after_down);
}

#[test]
fn stack_step_dispatch_states_round_trip_through_the_step_journal() {
    let directory = scratch();
    let mut connection = open_before_stack_binding_source_repository(directory.path());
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

    let mut connection = open_before_stack_binding_source_repository(directory.path());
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
    let expected_dispatch_states = syn::parse_file(include_str!("../src/sql/types/labels.rs"))
        .expect("stored state labels parse")
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Macro(item) if item.mac.path.is_ident("labelled_enum") => {
                let tokens = item.mac.tokens.to_string();
                let count = tokens
                    .split(',')
                    .filter(|label| label.contains("Dispatching") || label.contains("Uncertain"))
                    .count();
                (count > 0).then_some(count)
            }
            _ => None,
        })
        .expect("stored step state labels exist");
    assert_eq!(STEP_STATES.len(), expected_dispatch_states);
    for state in STEP_STATES {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        revert_after(&mut connection, STEP_DISPATCH_VERSION);
        seed_stack(&mut connection);
        let operation = stack_operation(
            STACK_ID,
            STACK_REPOSITORY_IDENTITY,
            StackOperationStateRecord::Planned,
            vec![stack_step(0, "feature", state)],
        );
        store::begin_stack_operation(&mut connection, &operation).expect("step journal seeded");
        let error = connection
            .revert_last_migration(MIGRATIONS)
            .expect_err("dispatch-state downgrade must fail its state check");
        assert!(error.to_string().contains("CHECK constraint failed"));
        let applied = applied_migration_versions(&mut connection);
        assert_eq!(applied.last().map(String::as_str), Some(STEP_DISPATCH_VERSION));
        let rows = step_rows(&mut connection);
        assert_eq!(rows.len(), operation.steps.len());
        assert_eq!(rows[0].4, state.as_str());
    }
}

#[test]
fn stack_step_dispatch_states_carry_legacy_rows_through_up_and_down() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, STEP_DISPATCH_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    seed_stack(&mut connection);
    let steps = vec![
        stack_step(0, "feature-a", StoredStackStepState::Pending),
        stack_step_resolved(
            1,
            "feature",
            StoredStackStepState::Applied,
            StoredStackResolutionTier::SyntheticAnchor,
        ),
        stack_step(2, "feature-c", StoredStackStepState::Failed),
    ];
    let expected_population = steps.len();
    let mut operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        steps,
    );
    operation.kind = StoredStackOperationKind::Submit;
    operation.steps[0].action = StoredStackStepAction::Push {
        remote_name: "origin".to_string(),
        expected_remote_oid: None,
        new_oid: "a".repeat(40),
    };
    operation.steps[1].action = StoredStackStepAction::LeasePush {
        remote_name: "origin".to_string(),
        layer: StackSubmissionLayer {
            branch_name: "feature".to_string(),
            tip_oid: "a".repeat(40),
            provider_binding: None,
        },
        lease_fence: StackSubmissionRemoteTip::Absent,
    };
    operation.steps[2].action = StoredStackStepAction::Push {
        remote_name: "origin".to_string(),
        expected_remote_oid: None,
        new_oid: "c".repeat(40),
    };
    store::begin_stack_operation(&mut connection, &operation).expect("legacy rows seeded");
    diesel::sql_query(
        "UPDATE stack_operation_step SET action_version = 2 WHERE operation_id = ? AND ordinal = 1",
    )
    .bind::<Text, _>(STACK_ID)
    .execute(&mut connection)
    .expect("legacy action version seeded");
    let before = step_rows(&mut connection);
    assert!(expected_population >= 3);
    assert_eq!(before.len(), expected_population);
    assert_eq!(before[0].5, None);
    assert_eq!(before[0].6, 1);
    assert_eq!(before[1].5.as_deref(), Some("synthetic_anchor"));
    assert_eq!(before[1].6, 2);
    assert_eq!(before[2].5, None);
    assert_eq!(before[2].6, 1);

    connection.run_next_migration(MIGRATIONS).expect("apply dispatch states");
    let after_up = step_rows(&mut connection);
    assert_eq!(after_up.len(), expected_population);
    assert_eq!(after_up, before);
    connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    let after_down = step_rows(&mut connection);
    assert_eq!(after_down.len(), expected_population);
    assert_eq!(after_down, before);
}

#[test]
fn stack_step_dispatch_states_preserve_resolution_and_action_version_columns() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, STEP_DISPATCH_VERSION);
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
