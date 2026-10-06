use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::Error;
use store::{
    MIGRATIONS, StackOperationRecord, StackOperationStateRecord, StackOperationStepRecord,
    StoredStackResolutionDetail, StoredStackResolutionProvenance, StoredStackResolutionTier,
    StoredStackStepState,
};

use crate::sql_support::{
    STACK_BINDING_SOURCE_REPOSITORY_VERSION, STACK_REPOSITORY_IDENTITY, applied_migration_versions,
    migration_number, open_in, open_with_stack_step_structural_resolution, revert_after, scratch,
    seed_historical_stack, seed_historical_stack_without_edges, stack_operation, stack_step,
    stack_step_resolved,
};

const FROZEN_BRANCHES_VERSION: &str = "00000000000034";
const STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";
const MIGRATION_COUNT: usize = 82;
const WAITING_MIGRATION_VERSION: &str = "00000000000084";
const STACK_ID: &str = "stack-structural-resolution";
const EXPECTED_LEGACY_RESOLUTIONS: [Option<&str>; 3] =
    [None, Some("cherry_pick"), Some("synthetic_anchor")];
const EXPECTED_LEGACY_TIERS: [Option<StoredStackResolutionTier>; 3] = [
    None,
    Some(StoredStackResolutionTier::CherryPick),
    Some(StoredStackResolutionTier::SyntheticAnchor),
];
const CHECK_CONSTRAINT_FAILED: &str = "CHECK constraint failed";
const REJECTED_STEP_UPDATES: [&str; 6] = [
    "UPDATE stack_operation_step SET resolution = 'structural'",
    "UPDATE stack_operation_step SET resolution = 'structural', resolution_engine_version = 1",
    "UPDATE stack_operation_step SET resolution = 'structural', \
     resolution_provenance = 'automatic'",
    "UPDATE stack_operation_step SET resolution_engine_version = 1, \
     resolution_provenance = 'automatic'",
    "UPDATE stack_operation_step SET resolution = 'structural', \
     resolution_engine_version = 4294967296, resolution_provenance = 'automatic'",
    "UPDATE stack_operation_step SET resolution = 'structural', \
     resolution_engine_version = 1, resolution_provenance = 'guessed'",
];

type StepRow = (String, i32, String, String, String, Option<String>, i32);
type DetailRow = (i32, Option<String>, Option<i64>, Option<String>);

fn legacy_resolution_rank(tier: Option<StoredStackResolutionTier>) -> usize {
    match tier {
        None => 0,
        Some(StoredStackResolutionTier::CherryPick) => 1,
        Some(StoredStackResolutionTier::SyntheticAnchor) => 2,
        Some(StoredStackResolutionTier::Structural) => 3,
    }
}

fn legacy_population_floor() -> usize {
    legacy_resolution_rank(Some(StoredStackResolutionTier::SyntheticAnchor)) + 1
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

fn detail_rows(connection: &mut SqliteConnection) -> Vec<DetailRow> {
    use store::sql_schema::stack_operation_step::dsl;

    dsl::stack_operation_step
        .order(dsl::ordinal.asc())
        .select((
            dsl::ordinal,
            dsl::resolution,
            dsl::resolution_engine_version,
            dsl::resolution_provenance,
        ))
        .load(connection)
        .expect("resolution detail columns read")
}

fn legacy_steps() -> Vec<StackOperationStepRecord> {
    vec![
        stack_step(0, "base", StoredStackStepState::Pending),
        stack_step_resolved(
            1,
            "feature",
            StoredStackStepState::Applied,
            StoredStackResolutionTier::CherryPick,
        ),
        stack_step_resolved(
            2,
            "feature",
            StoredStackStepState::Applied,
            StoredStackResolutionTier::SyntheticAnchor,
        ),
    ]
}

fn structural_step(
    ordinal: i32,
    engine_version: u32,
    provenance: StoredStackResolutionProvenance,
) -> StackOperationStepRecord {
    StackOperationStepRecord {
        resolution_detail: Some(StoredStackResolutionDetail { engine_version, provenance }),
        ..stack_step_resolved(
            ordinal,
            "feature",
            StoredStackStepState::Applied,
            StoredStackResolutionTier::Structural,
        )
    }
}

fn journal(steps: Vec<StackOperationStepRecord>) -> StackOperationRecord {
    stack_operation(STACK_ID, STACK_REPOSITORY_IDENTITY, StackOperationStateRecord::Planned, steps)
}

fn operation_count(connection: &mut SqliteConnection) -> i64 {
    store::sql_schema::stack_operation::table
        .count()
        .get_result(connection)
        .expect("operation count")
}

#[test]
fn structural_resolution_precedes_the_latest_gap_free_migration_and_reverts_cleanly() {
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
        versions[migration_number(STACK_BINDING_SOURCE_REPOSITORY_VERSION) - 1],
        STACK_BINDING_SOURCE_REPOSITORY_VERSION
    );
    assert_eq!(
        versions[migration_number(STRUCTURAL_RESOLUTION_VERSION) - 1],
        STRUCTURAL_RESOLUTION_VERSION
    );

    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, STRUCTURAL_RESOLUTION_VERSION);
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.len(), migration_number(STRUCTURAL_RESOLUTION_VERSION));
    assert_eq!(applied.last().map(String::as_str), Some(STRUCTURAL_RESOLUTION_VERSION));
    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert structural resolution");
    assert_eq!(reverted.to_string(), STRUCTURAL_RESOLUTION_VERSION);
    let after_revert = applied_migration_versions(&mut connection);
    assert_eq!(after_revert.len(), migration_number(STRUCTURAL_RESOLUTION_VERSION) - 1);
    assert_eq!(after_revert.last().map(String::as_str), Some(FROZEN_BRANCHES_VERSION));
    let reapplied =
        connection.run_next_migration(MIGRATIONS).expect("re-apply structural resolution");
    assert_eq!(reapplied.to_string(), STRUCTURAL_RESOLUTION_VERSION);
}

#[test]
fn structural_resolution_migration_preserves_every_legacy_tier_and_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, FROZEN_BRANCHES_VERSION);
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.last().map(String::as_str), Some(FROZEN_BRANCHES_VERSION));
    seed_historical_stack_without_edges(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY);
    let operation = journal(legacy_steps());
    store::begin_stack_operation(&mut connection, &operation).expect("legacy rows seeded at 34");

    let before = step_rows(&mut connection);
    assert!(before.len() >= legacy_population_floor());
    assert_eq!(before.len(), operation.steps.len());
    let resolutions_before: Vec<Option<&str>> = before.iter().map(|row| row.5.as_deref()).collect();
    assert_eq!(resolutions_before, EXPECTED_LEGACY_RESOLUTIONS);

    let migrated = connection.run_next_migration(MIGRATIONS).expect("apply structural resolution");
    assert_eq!(migrated.to_string(), STRUCTURAL_RESOLUTION_VERSION);
    let after = step_rows(&mut connection);
    assert_eq!(after.len(), before.len());
    assert_eq!(after, before);
    let details = detail_rows(&mut connection);
    assert_eq!(details.len(), before.len());
    assert!(details.iter().all(|row| row.2.is_none() && row.3.is_none()));

    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("migrated journal read")
            .expect("migrated operation retained");
    assert!(loaded.steps.len() >= legacy_population_floor());
    assert_eq!(loaded.steps.len(), EXPECTED_LEGACY_TIERS.len());
    let tiers: Vec<Option<StoredStackResolutionTier>> =
        loaded.steps.iter().map(|step| step.resolution).collect();
    assert_eq!(tiers, EXPECTED_LEGACY_TIERS);
    assert!(loaded.steps.iter().all(|step| step.resolution_detail.is_none()));
    assert_eq!(loaded.steps, operation.steps);
}

#[test]
fn structural_resolution_round_trips_each_provenance_through_the_step_journal() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_historical_stack(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY);
    let operation = journal(vec![
        structural_step(0, 0, StoredStackResolutionProvenance::Automatic),
        structural_step(1, u32::MAX, StoredStackResolutionProvenance::HumanApproved),
        stack_step_resolved(
            2,
            "feature",
            StoredStackStepState::Applied,
            StoredStackResolutionTier::CherryPick,
        ),
    ]);
    store::begin_stack_operation(&mut connection, &operation).expect("structural journal stored");
    drop(connection);

    let mut connection = open_in(directory.path());
    let details = detail_rows(&mut connection);
    assert_eq!(details.len(), operation.steps.len());
    assert_eq!(
        details,
        vec![
            (0, Some("structural".to_string()), Some(0), Some("automatic".to_string())),
            (
                1,
                Some("structural".to_string()),
                Some(i64::from(u32::MAX)),
                Some("human_approved".to_string()),
            ),
            (2, Some("cherry_pick".to_string()), None, None),
        ]
    );
    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("structural journal read")
            .expect("structural operation exists");
    assert_eq!(loaded.steps.len(), operation.steps.len());
    assert_eq!(loaded.steps, operation.steps);
}

#[test]
fn store_refuses_a_resolution_detail_that_disagrees_with_its_tier() {
    let detail = StoredStackResolutionDetail {
        engine_version: 1,
        provenance: StoredStackResolutionProvenance::Automatic,
    };
    let mismatched = [
        StackOperationStepRecord {
            resolution_detail: None,
            ..structural_step(0, 1, detail.provenance)
        },
        StackOperationStepRecord {
            resolution_detail: Some(detail),
            ..stack_step_resolved(
                0,
                "feature",
                StoredStackStepState::Applied,
                StoredStackResolutionTier::CherryPick,
            )
        },
        StackOperationStepRecord {
            resolution_detail: Some(detail),
            ..stack_step_resolved(
                0,
                "feature",
                StoredStackStepState::Applied,
                StoredStackResolutionTier::SyntheticAnchor,
            )
        },
        StackOperationStepRecord {
            resolution_detail: Some(detail),
            ..stack_step(0, "feature", StoredStackStepState::Pending)
        },
    ];
    assert!(!mismatched.is_empty());
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_historical_stack(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY);
    for step in mismatched {
        let operation = journal(vec![step]);
        let refused = store::begin_stack_operation(&mut connection, &operation)
            .expect_err("a tier/detail mismatch must be refused");
        assert!(matches!(refused, Error::Validation { .. }));
    }
    assert_eq!(operation_count(&mut connection), 0);
    assert!(step_rows(&mut connection).is_empty());
}

#[test]
fn structural_resolution_check_rejects_a_partial_or_mismatched_raw_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_historical_stack(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY);
    let operation = journal(legacy_steps());
    store::begin_stack_operation(&mut connection, &operation).expect("legacy rows seeded");
    let before = detail_rows(&mut connection);
    assert!(before.len() >= legacy_population_floor());
    assert!(!REJECTED_STEP_UPDATES.is_empty());
    for update in REJECTED_STEP_UPDATES {
        let error = diesel::sql_query(update)
            .execute(&mut connection)
            .expect_err("a partial or mismatched detail must fail its check");
        assert!(error.to_string().contains(CHECK_CONSTRAINT_FAILED), "{update}: {error}");
    }
    let after = detail_rows(&mut connection);
    assert_eq!(after.len(), before.len());
    assert_eq!(after, before);
}

#[test]
fn structural_resolution_downgrade_refuses_a_structural_row_and_keeps_it() {
    let directory = scratch();
    let mut connection = open_with_stack_step_structural_resolution(directory.path());
    seed_historical_stack_without_edges(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY);
    let operation =
        journal(vec![structural_step(0, 1, StoredStackResolutionProvenance::HumanApproved)]);
    store::begin_stack_operation(&mut connection, &operation).expect("structural journal stored");
    let before = detail_rows(&mut connection);
    assert_eq!(before.len(), operation.steps.len());

    let error = connection
        .revert_last_migration(MIGRATIONS)
        .expect_err("a structural row must refuse the downgrade");
    assert!(error.to_string().contains(CHECK_CONSTRAINT_FAILED));
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.last().map(String::as_str), Some(STRUCTURAL_RESOLUTION_VERSION));
    let after = detail_rows(&mut connection);
    assert_eq!(after.len(), before.len());
    assert_eq!(after, before);
    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("journal read after refused downgrade")
            .expect("operation survives refused downgrade");
    assert_eq!(loaded.steps, operation.steps);
}

#[test]
fn structural_resolution_downgrade_carries_legacy_rows_back_to_34() {
    let directory = scratch();
    let mut connection = open_with_stack_step_structural_resolution(directory.path());
    seed_historical_stack_without_edges(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY);
    let operation = journal(legacy_steps());
    store::begin_stack_operation(&mut connection, &operation).expect("legacy rows seeded");
    let before = step_rows(&mut connection);
    assert!(before.len() >= legacy_population_floor());
    assert_eq!(before.len(), operation.steps.len());

    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert structural resolution");
    assert_eq!(reverted.to_string(), STRUCTURAL_RESOLUTION_VERSION);
    let after_down = step_rows(&mut connection);
    assert_eq!(after_down.len(), before.len());
    assert_eq!(after_down, before);
    let resolutions: Vec<Option<&str>> = after_down.iter().map(|row| row.5.as_deref()).collect();
    assert_eq!(resolutions, EXPECTED_LEGACY_RESOLUTIONS);

    connection.run_next_migration(MIGRATIONS).expect("re-apply structural resolution");
    let after_up = step_rows(&mut connection);
    assert_eq!(after_up.len(), before.len());
    assert_eq!(after_up, before);
}
