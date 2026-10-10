use diesel::prelude::*;
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    ProviderRepositoryKey, StackProjectedBase, StackProjectedChain, StackProviderBinding,
    StackSubmissionLayer, StackSubmissionRemoteTip,
};
use store::{
    CHANGE_REQUEST_STACK_STEP_ACTION_VERSION, LEGACY_STACK_STEP_ACTION_VERSION,
    SUBMISSION_STACK_STEP_ACTION_VERSION, StackOperationRecord, StackOperationStateRecord,
    StackOperationStepRecord, StoredStackOperationKind, StoredStackStepAction,
    StoredStackStepState,
};

use crate::sql_support::{
    STACK_REPOSITORY_IDENTITY, applied_migration_versions, apply_next_migration,
    open_before_stack_submission_actions, revert_after, scratch, seeded_id, stack_operation_id,
};

const SUBMISSION_ACTIONS_VERSION: &str = "00000000000024";
const CHANGE_REQUEST_ACTION_VERSION: &str = "00000000000062";
const OPERATION_SEED: &str = "24";
const LEGACY_REF_UPDATE_JSON: &str = "{\"kind\":\"ref_update\",\"ref_name\":\"refs/heads/topic-1\",\
     \"expected_oid\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\
     \"new_oid\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\
     \"backup_ref\":\"refs/stack-backup/topic-1\"}";
const LEGACY_PUSH_JSON: &str = "{\"kind\":\"push\",\"remote_name\":\"origin\",\
     \"expected_remote_oid\":null,\"new_oid\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}";
const LEGACY_RETARGET_JSON: &str = "{\"kind\":\"retarget_base\",\
     \"change_request_number\":11,\"target_branch\":\"main\"}";
const LEGACY_IMPORT_JSON: &str =
    "{\"kind\":\"record_import\",\"imported_stack_id\":\"imported-stack\"}";
const LEGACY_OPERATION_INSERT: &str = "INSERT INTO stack_operation \
     (id, stack_id, repository_identity, kind, state, paused_json, failure_detail, created_at, \
      updated_at) VALUES ($1, $2, $3, $4, 'completed', NULL, NULL, 0, 0)";
const LEGACY_STEP_INSERT: &str = "INSERT INTO stack_operation_step \
     (operation_id, ordinal, branch_name, action_json, state, resolution) \
     VALUES ($1, $2, $3, $4, $5, $6)";
const LEGACY_STACK_ID: &str = "stack-submission-legacy";
const ROUND_TRIP_STACK_ID: &str = "stack-submission-round-trip";
const ACTION_COUNT: usize = 5;
const LEGACY_ACTION_COUNT: usize = 4;

fn binding(number: u64) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: "account-1".to_string(),
        remote_repository_id: "repo-1".to_string(),
        source_repository_id: None,
        change_request_number: number,
        last_seen_head_oid: "a".repeat(40),
        target_branch: "main".to_string(),
        state: ProviderRequestState::Open,
    }
}

fn layer(number: u64) -> StackSubmissionLayer {
    StackSubmissionLayer {
        branch_name: format!("topic-{number}"),
        tip_oid: "b".repeat(40),
        provider_binding: Some(binding(number)),
    }
}

fn chain() -> StackProjectedChain {
    StackProjectedChain { bottom_to_top_branches: vec!["topic-1".into(), "topic-2".into()] }
}

fn submission_actions() -> Vec<StoredStackStepAction> {
    vec![
        StoredStackStepAction::LeasePush {
            remote_name: "origin".to_string(),
            layer: layer(1),
            lease_fence: StackSubmissionRemoteTip::Absent,
        },
        StoredStackStepAction::SubmissionRetargetBase {
            branch_name: "topic-1".to_string(),
            binding: binding(1),
            projected_base: StackProjectedBase {
                branch_name: "topic-1".to_string(),
                target_branch: "main".to_string(),
            },
        },
        StoredStackStepAction::UnstackPullRequest {
            branch_name: "topic-1".to_string(),
            binding: binding(1),
            projected_chain: chain(),
        },
        StoredStackStepAction::AddToNativeStack {
            branch_name: "topic-2".to_string(),
            binding: binding(2),
            projected_chain: chain(),
        },
        StoredStackStepAction::CreateNativeStack {
            projected_chain: chain(),
            bindings: vec![binding(1), binding(2)],
        },
    ]
}

fn submission_branches() -> [&'static str; ACTION_COUNT] {
    ["topic-1", "topic-1", "topic-1", "topic-2", "topic-1"]
}

fn operation(
    kind: StoredStackOperationKind,
    steps: Vec<StackOperationStepRecord>,
) -> StackOperationRecord {
    StackOperationRecord {
        id: stack_operation_id(),
        stack_id: ROUND_TRIP_STACK_ID.to_string(),
        repository_identity: STACK_REPOSITORY_IDENTITY.to_string(),
        kind,
        state: StackOperationStateRecord::Planned,
        steps,
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: 0,
        updated_at_unix_ms: 0,
    }
}

fn submission_steps() -> Vec<StackOperationStepRecord> {
    submission_actions()
        .into_iter()
        .zip(submission_branches())
        .enumerate()
        .map(|(ordinal, (action, branch_name))| StackOperationStepRecord {
            ordinal: i32::try_from(ordinal).expect("fixture ordinal fits store"),
            branch_name: branch_name.to_string(),
            action,
            state: StoredStackStepState::Pending,
            resolution: None,
            resolution_detail: None,
        })
        .collect()
}

fn step(action: StoredStackStepAction, branch_name: &str) -> StackOperationStepRecord {
    StackOperationStepRecord {
        ordinal: 0,
        branch_name: branch_name.to_string(),
        action,
        state: StoredStackStepState::Pending,
        resolution: None,
        resolution_detail: None,
    }
}

fn legacy_actions() -> Vec<(StoredStackOperationKind, StoredStackStepAction)> {
    vec![
        (
            StoredStackOperationKind::Restack,
            StoredStackStepAction::RefUpdate {
                ref_name: "refs/heads/topic-1".to_string(),
                expected_oid: "a".repeat(40),
                new_oid: "b".repeat(40),
                backup_ref: "refs/stack-backup/topic-1".to_string(),
            },
        ),
        (
            StoredStackOperationKind::Submit,
            StoredStackStepAction::Push {
                remote_name: "origin".to_string(),
                expected_remote_oid: None,
                new_oid: "b".repeat(40),
            },
        ),
        (
            StoredStackOperationKind::Submit,
            StoredStackStepAction::RetargetBase {
                change_request_number: 11,
                target_branch: "main".to_string(),
            },
        ),
        (
            StoredStackOperationKind::Import,
            StoredStackStepAction::RecordImport { imported_stack_id: "imported-stack".to_string() },
        ),
    ]
}

fn action_version_column_present(connection: &mut SqliteConnection) -> bool {
    use store::sql_schema::stack_operation_step::dsl;

    dsl::stack_operation_step.select(dsl::action_version).load::<i32>(connection).is_ok()
}

fn insert_legacy_operation(
    connection: &mut SqliteConnection,
    seed: &str,
    kind: &str,
    steps: &[(&str, &str, &str, Option<&str>)],
) {
    let id = seeded_id(seed);
    diesel::sql_query(LEGACY_OPERATION_INSERT)
        .bind::<diesel::sql_types::Text, _>(id.as_str())
        .bind::<diesel::sql_types::Text, _>(LEGACY_STACK_ID)
        .bind::<diesel::sql_types::Text, _>(STACK_REPOSITORY_IDENTITY)
        .bind::<diesel::sql_types::Text, _>(kind)
        .execute(connection)
        .expect("legacy operation inserted");
    for (ordinal, (branch_name, action_json, state, resolution)) in steps.iter().enumerate() {
        diesel::sql_query(LEGACY_STEP_INSERT)
            .bind::<diesel::sql_types::Text, _>(id.as_str())
            .bind::<diesel::sql_types::Integer, _>(
                i32::try_from(ordinal).expect("fixture ordinal fits store"),
            )
            .bind::<diesel::sql_types::Text, _>(*branch_name)
            .bind::<diesel::sql_types::Text, _>(*action_json)
            .bind::<diesel::sql_types::Text, _>(*state)
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(*resolution)
            .execute(connection)
            .expect("legacy step inserted");
    }
}

#[test]
fn migration_backfills_legacy_actions_as_version_one_without_reinterpretation() {
    let directory = scratch();
    let mut connection = open_before_stack_submission_actions(directory.path());
    assert!(
        !action_version_column_present(&mut connection),
        "the pre-versioned schema must not expose action_version"
    );
    insert_legacy_operation(
        &mut connection,
        OPERATION_SEED,
        "restack",
        &[("topic-1", LEGACY_REF_UPDATE_JSON, "applied", Some("cherry_pick"))],
    );
    insert_legacy_operation(
        &mut connection,
        "25",
        "submit",
        &[
            ("topic-1", LEGACY_PUSH_JSON, "pending", None),
            ("topic-1", LEGACY_RETARGET_JSON, "failed", None),
        ],
    );
    insert_legacy_operation(
        &mut connection,
        "26",
        "import",
        &[("topic-1", LEGACY_IMPORT_JSON, "rolled_back", None)],
    );

    let applied = apply_next_migration(&mut connection);
    assert_eq!(applied, SUBMISSION_ACTIONS_VERSION);
    assert!(
        action_version_column_present(&mut connection),
        "the migration must add the explicit action version"
    );

    use store::sql_schema::stack_operation_step::dsl;
    let versions = dsl::stack_operation_step
        .select(dsl::action_version)
        .load::<i32>(&mut connection)
        .expect("backfilled action versions");
    assert_eq!(versions.len(), LEGACY_ACTION_COUNT);
    assert!(versions.iter().all(|version| *version == LEGACY_STACK_STEP_ACTION_VERSION));

    use diesel_migrations::MigrationHarness;
    connection.run_pending_migrations(store::MIGRATIONS).expect("remaining migrations applied");
    let loaded = store::find_stack_operation(
        &mut connection,
        &seeded_id(OPERATION_SEED),
        STACK_REPOSITORY_IDENTITY,
    )
    .expect("legacy operation read")
    .expect("legacy operation retained");
    assert_eq!(loaded.steps.len(), 1);
    assert_eq!(loaded.kind, StoredStackOperationKind::Restack);
    assert_eq!(loaded.steps[0].state, StoredStackStepState::Applied);
    assert_eq!(loaded.steps[0].resolution, Some(store::StoredStackResolutionTier::CherryPick));
    assert_eq!(
        loaded.steps[0].action,
        StoredStackStepAction::RefUpdate {
            ref_name: "refs/heads/topic-1".to_string(),
            expected_oid: "a".repeat(40),
            new_oid: "b".repeat(40),
            backup_ref: "refs/stack-backup/topic-1".to_string(),
        }
    );
    let submitted =
        store::find_stack_operation(&mut connection, &seeded_id("25"), STACK_REPOSITORY_IDENTITY)
            .expect("legacy submit operation read")
            .expect("legacy submit operation retained");
    assert_eq!(submitted.kind, StoredStackOperationKind::Submit);
    assert_eq!(submitted.steps.len(), 2);
    assert_eq!(submitted.steps[0].state, StoredStackStepState::Pending);
    assert_eq!(submitted.steps[1].state, StoredStackStepState::Failed);
    assert_eq!(
        submitted.steps.into_iter().map(|step| step.action).collect::<Vec<_>>(),
        vec![
            StoredStackStepAction::Push {
                remote_name: "origin".to_string(),
                expected_remote_oid: None,
                new_oid: "b".repeat(40),
            },
            StoredStackStepAction::RetargetBase {
                change_request_number: 11,
                target_branch: "main".to_string(),
            },
        ]
    );
    let imported =
        store::find_stack_operation(&mut connection, &seeded_id("26"), STACK_REPOSITORY_IDENTITY)
            .expect("legacy import operation read")
            .expect("legacy import operation retained");
    assert_eq!(imported.kind, StoredStackOperationKind::Import);
    assert_eq!(imported.steps.len(), 1);
    assert_eq!(imported.steps[0].state, StoredStackStepState::RolledBack);
    assert_eq!(
        imported.steps[0].action,
        StoredStackStepAction::RecordImport { imported_stack_id: "imported-stack".to_string() }
    );
}

#[test]
fn every_submission_action_round_trips_with_its_version_two_payload() {
    let directory = scratch();
    let mut connection = crate::sql_support::open_in(directory.path());
    let actions = submission_actions();
    assert_eq!(actions.len(), ACTION_COUNT, "the fixture must cover every submission action");
    let operation = operation(StoredStackOperationKind::Submit, submission_steps());

    store::begin_stack_operation(&mut connection, &operation).expect("submission operation stored");

    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("submission operation read")
            .expect("submission operation retained");
    assert_eq!(loaded.steps.len(), ACTION_COUNT);
    assert_eq!(
        loaded.steps.iter().map(|step| &step.action).collect::<Vec<_>>(),
        actions.iter().collect::<Vec<_>>()
    );

    use store::sql_schema::stack_operation_step::dsl;
    let versions = dsl::stack_operation_step
        .filter(dsl::operation_id.eq(&operation.id))
        .select(dsl::action_version)
        .order(dsl::ordinal.asc())
        .load::<i32>(&mut connection)
        .expect("submission action versions");
    assert_eq!(versions.len(), ACTION_COUNT);
    assert!(
        versions.iter().all(|version| *version == SUBMISSION_STACK_STEP_ACTION_VERSION),
        "every submission payload must retain version two"
    );
}

#[test]
fn create_change_request_step_round_trips_after_migration_without_losing_existing_steps() {
    use diesel_migrations::MigrationHarness;

    let directory = scratch();
    let mut connection = crate::sql_support::open_in(directory.path());
    revert_after(&mut connection, "00000000000061");
    let existing = step(
        StoredStackStepAction::Push {
            remote_name: "origin".to_string(),
            expected_remote_oid: None,
            new_oid: "b".repeat(40),
        },
        "topic-1",
    );
    let journal = operation(StoredStackOperationKind::Submit, vec![existing.clone()]);
    store::begin_stack_operation(&mut connection, &journal).expect("existing step stored");

    let applied = connection.run_next_migration(store::MIGRATIONS).expect("migration applied");
    assert_eq!(applied.to_string(), CHANGE_REQUEST_ACTION_VERSION);
    let preserved =
        store::find_stack_operation(&mut connection, &journal.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation read after migration")
            .expect("operation retained after migration");
    assert_eq!(preserved.steps, vec![existing]);

    let action = StoredStackStepAction::CreateChangeRequest {
        branch_name: "topic-1".to_string(),
        target_branch: "main".to_string(),
        account_id: "account-1".to_string(),
        repository: ProviderRepositoryKey {
            provider: ProviderKind::GitHub,
            remote_repository_id: "owner/repo".to_string(),
        },
    };
    let mut created = step(action, "topic-1");
    created.ordinal = 1;
    store::append_stack_operation_steps(
        &mut connection,
        &journal.id,
        STACK_REPOSITORY_IDENTITY,
        std::slice::from_ref(&created),
        1,
    )
    .expect("change request step stored");

    let loaded =
        store::find_stack_operation(&mut connection, &journal.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation read")
            .expect("operation retained");
    assert_eq!(loaded.steps.len(), 2);
    assert_eq!(loaded.steps[1], created);
    use store::sql_schema::stack_operation_step::dsl;
    let versions = dsl::stack_operation_step
        .filter(dsl::operation_id.eq(&journal.id))
        .order(dsl::ordinal.asc())
        .select(dsl::action_version)
        .load::<i32>(&mut connection)
        .expect("action versions read");
    assert_eq!(
        versions,
        vec![LEGACY_STACK_STEP_ACTION_VERSION, CHANGE_REQUEST_STACK_STEP_ACTION_VERSION]
    );

    connection
        .revert_last_migration(store::MIGRATIONS)
        .expect_err("version-three row prevents downgrade");
    let retained =
        store::find_stack_operation(&mut connection, &journal.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation read after rejected downgrade")
            .expect("operation retained after rejected downgrade");
    assert_eq!(retained.steps, loaded.steps);
}

#[test]
fn a_submission_payload_tagged_as_legacy_is_refused_without_reinterpretation() {
    let directory = scratch();
    let mut connection = crate::sql_support::open_in(directory.path());
    let actions = submission_actions();
    assert_eq!(actions.len(), ACTION_COUNT, "the fixture must cover every submission action");
    let operation = operation(
        StoredStackOperationKind::Submit,
        vec![StackOperationStepRecord {
            ordinal: 0,
            branch_name: "topic-1".to_string(),
            action: actions[0].clone(),
            state: StoredStackStepState::Pending,
            resolution: None,
            resolution_detail: None,
        }],
    );
    store::begin_stack_operation(&mut connection, &operation).expect("submission operation stored");

    use store::sql_schema::stack_operation_step::dsl;
    diesel::update(dsl::stack_operation_step.filter(dsl::operation_id.eq(&operation.id)))
        .set(dsl::action_version.eq(LEGACY_STACK_STEP_ACTION_VERSION))
        .execute(&mut connection)
        .expect("corrupt action version written");

    assert!(
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .is_err(),
        "a version-one row must not decode a version-two submission payload"
    );
}

#[test]
fn an_appended_submission_payload_tagged_as_legacy_is_refused_without_reinterpretation() {
    let directory = scratch();
    let mut connection = crate::sql_support::open_in(directory.path());
    let journal = operation(StoredStackOperationKind::Submit, Vec::new());
    store::begin_stack_operation(&mut connection, &journal).expect("empty submit operation stored");
    let mut actions = submission_actions();
    assert_eq!(actions.len(), ACTION_COUNT, "the fixture must cover every submission action");
    let action = actions.remove(0);
    store::append_stack_operation_steps(
        &mut connection,
        &journal.id,
        STACK_REPOSITORY_IDENTITY,
        &[step(action, "topic-1")],
        1,
    )
    .expect("submission action appended");

    use store::sql_schema::stack_operation_step::dsl;
    diesel::update(dsl::stack_operation_step.filter(dsl::operation_id.eq(&journal.id)))
        .set(dsl::action_version.eq(LEGACY_STACK_STEP_ACTION_VERSION))
        .execute(&mut connection)
        .expect("corrupt appended action version written");
    assert!(
        store::find_stack_operation(&mut connection, &journal.id, STACK_REPOSITORY_IDENTITY)
            .is_err()
    );
}

#[test]
fn every_submission_action_rejects_non_submit_kinds_at_begin_and_append() {
    let actions = submission_actions();
    assert_eq!(actions.len(), ACTION_COUNT, "the fixture must cover every submission action");
    for action in actions {
        for kind in [StoredStackOperationKind::Restack, StoredStackOperationKind::Import] {
            let directory = scratch();
            let mut connection = crate::sql_support::open_in(directory.path());
            let rejected = operation(kind, vec![step(action.clone(), "topic-1")]);
            assert!(store::begin_stack_operation(&mut connection, &rejected).is_err());
            assert!(
                store::find_stack_operation(
                    &mut connection,
                    &rejected.id,
                    STACK_REPOSITORY_IDENTITY,
                )
                .expect("rejected operation lookup")
                .is_none()
            );

            let journal = operation(kind, Vec::new());
            store::begin_stack_operation(&mut connection, &journal)
                .expect("empty operation stored for append rejection");
            assert!(
                store::append_stack_operation_steps(
                    &mut connection,
                    &journal.id,
                    STACK_REPOSITORY_IDENTITY,
                    &[step(action.clone(), "topic-1")],
                    1,
                )
                .is_err()
            );
            let retained = store::find_stack_operation(
                &mut connection,
                &journal.id,
                STACK_REPOSITORY_IDENTITY,
            )
            .expect("operation read after rejected append")
            .expect("operation retained after rejected append");
            assert!(retained.steps.is_empty());
        }
    }
}

#[test]
fn legacy_actions_accept_only_their_existing_operation_kinds_at_begin_and_append() {
    let actions = legacy_actions();
    assert_eq!(actions.len(), LEGACY_ACTION_COUNT);
    for (expected_kind, action) in actions {
        let directory = scratch();
        let mut connection = crate::sql_support::open_in(directory.path());
        let mut appended = step(action.clone(), "topic-1");
        appended.ordinal = 1;
        let accepted = operation(expected_kind, vec![step(action.clone(), "topic-1")]);
        store::begin_stack_operation(&mut connection, &accepted)
            .expect("legacy action accepted at begin");
        store::append_stack_operation_steps(
            &mut connection,
            &accepted.id,
            STACK_REPOSITORY_IDENTITY,
            &[appended],
            1,
        )
        .expect("legacy action accepted at append");

        for rejected_kind in [
            StoredStackOperationKind::Restack,
            StoredStackOperationKind::Submit,
            StoredStackOperationKind::Import,
        ]
        .into_iter()
        .filter(|kind| *kind != expected_kind)
        {
            let directory = scratch();
            let mut connection = crate::sql_support::open_in(directory.path());
            let rejected = operation(rejected_kind, vec![step(action.clone(), "topic-1")]);
            assert!(store::begin_stack_operation(&mut connection, &rejected).is_err());

            let journal = operation(rejected_kind, Vec::new());
            store::begin_stack_operation(&mut connection, &journal)
                .expect("empty operation stored for legacy append rejection");
            assert!(
                store::append_stack_operation_steps(
                    &mut connection,
                    &journal.id,
                    STACK_REPOSITORY_IDENTITY,
                    &[step(action.clone(), "topic-1")],
                    1,
                )
                .is_err()
            );
        }
    }
}

#[test]
fn every_submission_action_rejects_a_divergent_outer_branch_at_begin_and_append() {
    let actions = submission_actions();
    assert_eq!(actions.len(), ACTION_COUNT, "the fixture must cover every submission action");
    for action in actions {
        let directory = scratch();
        let mut connection = crate::sql_support::open_in(directory.path());
        let rejected = operation(
            StoredStackOperationKind::Submit,
            vec![step(action.clone(), "unrelated-branch")],
        );
        assert!(store::begin_stack_operation(&mut connection, &rejected).is_err());

        let journal = operation(StoredStackOperationKind::Submit, Vec::new());
        store::begin_stack_operation(&mut connection, &journal)
            .expect("empty submit operation stored for append rejection");
        assert!(
            store::append_stack_operation_steps(
                &mut connection,
                &journal.id,
                STACK_REPOSITORY_IDENTITY,
                &[step(action, "unrelated-branch")],
                1,
            )
            .is_err()
        );
        let retained =
            store::find_stack_operation(&mut connection, &journal.id, STACK_REPOSITORY_IDENTITY)
                .expect("operation read after rejected append")
                .expect("operation retained after rejected append");
        assert!(retained.steps.is_empty());
    }
}

#[test]
fn submission_retarget_rejects_conflicting_payload_branches_at_begin_and_append() {
    let action = StoredStackStepAction::SubmissionRetargetBase {
        branch_name: "topic-1".to_string(),
        binding: binding(1),
        projected_base: StackProjectedBase {
            branch_name: "topic-2".to_string(),
            target_branch: "main".to_string(),
        },
    };
    let directory = scratch();
    let mut connection = crate::sql_support::open_in(directory.path());
    let rejected =
        operation(StoredStackOperationKind::Submit, vec![step(action.clone(), "topic-1")]);
    assert!(store::begin_stack_operation(&mut connection, &rejected).is_err());

    let journal = operation(StoredStackOperationKind::Submit, Vec::new());
    store::begin_stack_operation(&mut connection, &journal)
        .expect("empty submit operation stored for append rejection");
    assert!(
        store::append_stack_operation_steps(
            &mut connection,
            &journal.id,
            STACK_REPOSITORY_IDENTITY,
            &[step(action, "topic-1")],
            1,
        )
        .is_err()
    );
}

#[test]
fn native_stack_creation_uses_the_projected_chain_bottom_as_its_step_branch() {
    let action = StoredStackStepAction::CreateNativeStack {
        projected_chain: chain(),
        bindings: vec![binding(1), binding(2)],
    };
    let directory = scratch();
    let mut connection = crate::sql_support::open_in(directory.path());
    let rejected =
        operation(StoredStackOperationKind::Submit, vec![step(action.clone(), "topic-2")]);
    assert!(store::begin_stack_operation(&mut connection, &rejected).is_err());

    let journal = operation(StoredStackOperationKind::Submit, Vec::new());
    store::begin_stack_operation(&mut connection, &journal)
        .expect("empty submit operation stored for append rejection");
    assert!(
        store::append_stack_operation_steps(
            &mut connection,
            &journal.id,
            STACK_REPOSITORY_IDENTITY,
            &[step(action, "topic-2")],
            1,
        )
        .is_err()
    );
}

#[test]
fn legacy_and_unknown_action_versions_are_refused_without_reinterpretation() {
    let directory = scratch();
    let mut connection = crate::sql_support::open_in(directory.path());
    let legacy = operation(
        StoredStackOperationKind::Submit,
        vec![step(
            StoredStackStepAction::Push {
                remote_name: "origin".to_string(),
                expected_remote_oid: None,
                new_oid: "b".repeat(40),
            },
            "topic-1",
        )],
    );
    store::begin_stack_operation(&mut connection, &legacy).expect("legacy action stored");

    use store::sql_schema::stack_operation_step::dsl;
    diesel::update(dsl::stack_operation_step.filter(dsl::operation_id.eq(&legacy.id)))
        .set(dsl::action_version.eq(SUBMISSION_STACK_STEP_ACTION_VERSION))
        .execute(&mut connection)
        .expect("mismatched action version written");
    assert!(
        store::find_stack_operation(&mut connection, &legacy.id, STACK_REPOSITORY_IDENTITY)
            .is_err()
    );

    diesel::sql_query("PRAGMA ignore_check_constraints = ON")
        .execute(&mut connection)
        .expect("check constraints disabled for corrupt-row fixture");
    diesel::update(dsl::stack_operation_step.filter(dsl::operation_id.eq(&legacy.id)))
        .set(dsl::action_version.eq(CHANGE_REQUEST_STACK_STEP_ACTION_VERSION + 1))
        .execute(&mut connection)
        .expect("unknown action version written");
    assert!(
        store::find_stack_operation(&mut connection, &legacy.id, STACK_REPOSITORY_IDENTITY)
            .is_err()
    );
}

#[test]
fn refusing_the_irreversible_downgrade_preserves_marker_column_and_rows() {
    use diesel_migrations::MigrationHarness;

    let directory = scratch();
    let mut connection = crate::sql_support::open_in(directory.path());
    revert_after(&mut connection, SUBMISSION_ACTIONS_VERSION);
    let journal = operation(StoredStackOperationKind::Submit, submission_steps());
    store::begin_stack_operation(&mut connection, &journal).expect("submission journal stored");

    use store::sql_schema::stack_operation_step::dsl;
    let before = dsl::stack_operation_step
        .filter(dsl::operation_id.eq(&journal.id))
        .select((
            dsl::ordinal,
            dsl::branch_name,
            dsl::action_json,
            dsl::action_version,
            dsl::state,
            dsl::resolution,
        ))
        .order(dsl::ordinal.asc())
        .load::<(i32, String, String, i32, String, Option<String>)>(&mut connection)
        .expect("submission rows before downgrade refusal");
    assert_eq!(before.len(), ACTION_COUNT);
    assert!(
        applied_migration_versions(&mut connection)
            .iter()
            .any(|version| version == SUBMISSION_ACTIONS_VERSION)
    );

    connection
        .revert_last_migration(store::MIGRATIONS)
        .expect_err("irreversible submission migration must refuse downgrade");

    assert!(action_version_column_present(&mut connection));
    assert!(
        applied_migration_versions(&mut connection)
            .iter()
            .any(|version| version == SUBMISSION_ACTIONS_VERSION)
    );
    let after = dsl::stack_operation_step
        .filter(dsl::operation_id.eq(&journal.id))
        .select((
            dsl::ordinal,
            dsl::branch_name,
            dsl::action_json,
            dsl::action_version,
            dsl::state,
            dsl::resolution,
        ))
        .order(dsl::ordinal.asc())
        .load::<(i32, String, String, i32, String, Option<String>)>(&mut connection)
        .expect("submission rows after downgrade refusal");
    assert_eq!(after.len(), ACTION_COUNT);
    assert_eq!(after, before);
}
