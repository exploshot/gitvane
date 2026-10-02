// see NGG-369

use diesel::prelude::*;
use store::{
    RecordId, STACK_INCOMPLETE_OPERATION_LIST_LIMIT, STACK_OPERATION_RETENTION_LIMIT,
    StackOperationRecord, StackOperationStateRecord, StoredStackOperationKind,
    StoredStackResolutionTier, StoredStackStepState,
};

use crate::sql_support::{
    BASE_TIMESTAMP, STACK_OTHER_REPOSITORY_IDENTITY, STACK_REPOSITORY_IDENTITY, open_in, scratch,
    stack, stack_edge, stack_node, stack_operation, stack_operation_id, stack_step,
    stack_step_resolved,
};

const STACK_ID: &str = "stack-journal";

fn seed_stack(connection: &mut diesel::SqliteConnection) {
    let record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    );
    store::write_stack(connection, &record).expect("stack seeded");
}

fn operation_with_id(id: RecordId, state: StackOperationStateRecord) -> StackOperationRecord {
    StackOperationRecord {
        id,
        stack_id: STACK_ID.to_string(),
        repository_identity: STACK_REPOSITORY_IDENTITY.to_string(),
        kind: StoredStackOperationKind::Restack,
        state,
        steps: Vec::new(),
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: BASE_TIMESTAMP,
        updated_at_unix_ms: BASE_TIMESTAMP,
    }
}

#[test]
fn incomplete_operation_listing_reports_overflow_before_recovery_can_miss_a_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);
    let expected_rows = STACK_INCOMPLETE_OPERATION_LIST_LIMIT + 1;
    for offset in 0..expected_rows {
        let id = RecordId::generate().expect("operation id");
        let mut operation = operation_with_id(id, StackOperationStateRecord::Running);
        operation.created_at_unix_ms += offset;
        operation.updated_at_unix_ms += offset;
        store::begin_stack_operation(&mut connection, &operation).expect("operation begun");
    }

    use store::sql_schema::stack_operation::dsl as operation_dsl;
    let population: i64 = operation_dsl::stack_operation
        .filter(operation_dsl::repository_identity.eq(STACK_REPOSITORY_IDENTITY))
        .filter(operation_dsl::state.eq("running"))
        .count()
        .get_result(&mut connection)
        .expect("operation population");
    assert_eq!(population, expected_rows);
    assert!(population > STACK_INCOMPLETE_OPERATION_LIST_LIMIT);

    let result =
        store::list_incomplete_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY);
    assert!(matches!(
        result,
        Err(shared_errors::Error::Store { operation: "stack_operation_list_incomplete", detail, .. })
            if detail.contains("list exceeds")
    ));
}

#[test]
fn beginning_an_operation_journals_its_steps_and_surfaces_it_as_incomplete() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let steps = vec![
        stack_step(0, "feature", StoredStackStepState::Pending),
        stack_step(1, "base", StoredStackStepState::Pending),
    ];
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        steps,
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");

    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation read")
            .expect("operation present");
    assert_eq!(loaded.steps.len(), 2);
    assert_eq!(loaded.steps[0].ordinal, 0);
    assert_eq!(loaded.steps[1].ordinal, 1);

    let incomplete =
        store::list_incomplete_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY)
            .expect("incomplete listing");
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].id, operation.id);
}

// see NGG-403: a resolution tier is provenance, so the journal must return the
// tier it was given and leave an unrecorded one absent.
#[test]
fn a_journalled_resolution_tier_survives_the_reload_that_resumes_the_operation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let steps = vec![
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
        stack_step(2, "feature", StoredStackStepState::Skipped),
    ];
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        steps,
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");

    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation read")
            .expect("operation present");
    assert_eq!(
        loaded.steps.len(),
        operation.steps.len(),
        "the reload must return every journalled step to assert a tier over"
    );
    let tiers: Vec<Option<StoredStackResolutionTier>> =
        loaded.steps.iter().map(|step| step.resolution).collect();
    assert_eq!(
        tiers,
        vec![
            Some(StoredStackResolutionTier::SyntheticAnchor),
            Some(StoredStackResolutionTier::CherryPick),
            None,
        ]
    );
}

#[test]
fn resuming_after_a_simulated_crash_sees_step_progress_and_can_advance_past_a_pause() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let steps = vec![
        stack_step(0, "feature", StoredStackStepState::Pending),
        stack_step(1, "base", StoredStackStepState::Pending),
    ];
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        steps,
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");
    store::transition_stack_operation_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &StackOperationStateRecord::Running,
        BASE_TIMESTAMP + 1,
    )
    .expect("transition to running");
    store::set_stack_operation_step_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        0,
        StoredStackStepState::Applied,
        BASE_TIMESTAMP + 1,
    )
    .expect("first step applied before the crash");

    drop(connection);
    let mut connection = open_in(directory.path());

    let resumed_candidates =
        store::list_incomplete_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY)
            .expect("resume scan");
    assert_eq!(resumed_candidates.len(), 1);
    let resumed = &resumed_candidates[0];
    assert_eq!(resumed.steps[0].state, StoredStackStepState::Applied);
    assert_eq!(resumed.steps[1].state, StoredStackStepState::Pending);

    let pause = store::StoredStackPause {
        branch_name: "base".to_string(),
        worktree_path: "/workspace/ngg".to_string(),
        conflicted_paths: vec!["src/lib.rs".to_string()],
        diverged_paths: Vec::new(),
        blocked_descendants: Vec::new(),
        reason: store::StoredStackPauseReason::Conflict,
    };
    let paused = store::transition_stack_operation_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &StackOperationStateRecord::Paused { pauses: vec![pause] },
        BASE_TIMESTAMP + 2,
    )
    .expect("transition to paused");
    match paused.state {
        StackOperationStateRecord::Paused { pauses } => assert_eq!(pauses.len(), 1),
        other => panic!("expected paused state, got {other:?}"),
    }

    store::transition_stack_operation_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &StackOperationStateRecord::Running,
        BASE_TIMESTAMP + 3,
    )
    .expect("transition back to running past the pause");
    store::set_stack_operation_step_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        1,
        StoredStackStepState::Applied,
        BASE_TIMESTAMP + 3,
    )
    .expect("second step applied after resume");
    let completed = store::transition_stack_operation_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &StackOperationStateRecord::Completed,
        BASE_TIMESTAMP + 3,
    )
    .expect("transition to completed");
    assert_eq!(completed.state, StackOperationStateRecord::Completed);
    assert!(
        store::list_incomplete_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY)
            .expect("resume scan after completion")
            .is_empty()
    );
}

#[test]
fn a_terminal_operation_rejects_a_further_transition_and_a_step_state_update_on_a_real_step() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let steps = vec![stack_step(0, "feature", StoredStackStepState::Applied)];
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Completed,
        steps,
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");

    assert!(
        store::transition_stack_operation_state(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Running,
            BASE_TIMESTAMP + 1,
        )
        .is_err()
    );
    assert!(
        store::set_stack_operation_step_state(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            0,
            StoredStackStepState::Pending,
            BASE_TIMESTAMP + 1,
        )
        .is_err()
    );
}

#[test]
fn a_failed_operation_can_roll_back_steps_and_transition_to_aborted() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![stack_step(0, "feature", StoredStackStepState::Applied)],
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");
    for state in [
        StackOperationStateRecord::Running,
        StackOperationStateRecord::Failed { detail: "replay failed".to_string() },
    ] {
        store::transition_stack_operation_state(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &state,
            BASE_TIMESTAMP + 1,
        )
        .expect("operation reaches failed");
    }
    store::set_stack_operation_step_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        0,
        StoredStackStepState::RolledBack,
        BASE_TIMESTAMP + 2,
    )
    .expect("failed operation step rolled back");
    let aborted = store::transition_stack_operation_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &StackOperationStateRecord::Aborted,
        BASE_TIMESTAMP + 3,
    )
    .expect("failed operation aborted");
    assert_eq!(aborted.state, StackOperationStateRecord::Aborted);
    assert_eq!(aborted.steps.len(), 1);
    assert_eq!(aborted.steps[0].state, StoredStackStepState::RolledBack);
}

#[test]
fn a_failed_operation_can_record_recovered_completion() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![stack_step(0, "feature", StoredStackStepState::Applied)],
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");
    for state in [
        StackOperationStateRecord::Running,
        StackOperationStateRecord::Failed { detail: "completion write failed".to_string() },
        StackOperationStateRecord::Completed,
    ] {
        store::transition_stack_operation_state(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &state,
            BASE_TIMESTAMP + 1,
        )
        .expect("recovered completion transition");
    }
    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation read")
            .expect("operation present");
    assert_eq!(loaded.state, StackOperationStateRecord::Completed);
    assert!(!loaded.steps.is_empty());
    assert_eq!(loaded.steps.len(), operation.steps.len());
}

#[test]
fn an_unknown_step_ordinal_on_a_non_terminal_operation_is_rejected() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let steps = vec![stack_step(0, "feature", StoredStackStepState::Pending)];
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        steps,
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");

    assert!(
        store::set_stack_operation_step_state(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            7,
            StoredStackStepState::Applied,
            BASE_TIMESTAMP + 1,
        )
        .is_err()
    );
}

#[test]
fn set_step_state_rejects_a_cross_repository_identity_attempt() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let steps = vec![stack_step(0, "feature", StoredStackStepState::Pending)];
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        steps,
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");

    assert!(
        store::set_stack_operation_step_state(
            &mut connection,
            &operation.id,
            STACK_OTHER_REPOSITORY_IDENTITY,
            0,
            StoredStackStepState::Applied,
            BASE_TIMESTAMP + 1,
        )
        .is_err()
    );

    let untouched =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("owner read")
            .expect("operation present");
    assert_eq!(untouched.steps[0].state, StoredStackStepState::Pending);
}

#[test]
fn an_operation_is_invisible_from_a_different_repository_identity() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        Vec::new(),
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation begun");
    assert!(
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("owner scoped read")
            .is_some()
    );
    assert_eq!(
        store::list_incomplete_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY)
            .expect("owner scoped listing")
            .len(),
        1
    );

    assert!(
        store::find_stack_operation(
            &mut connection,
            &operation.id,
            STACK_OTHER_REPOSITORY_IDENTITY
        )
        .expect("scoped read")
        .is_none()
    );
    assert!(
        store::list_incomplete_stack_operations(&mut connection, STACK_OTHER_REPOSITORY_IDENTITY)
            .expect("scoped listing")
            .is_empty()
    );
}

#[test]
fn retention_pruning_keeps_only_the_newest_terminal_operations_and_never_touches_incomplete_ones() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let extra_terminal = usize::try_from(STACK_OPERATION_RETENTION_LIMIT).expect("limit fits") + 3;
    for offset in 0..extra_terminal {
        let id = RecordId::generate().expect("generated operation id");
        let mut operation = operation_with_id(id, StackOperationStateRecord::Completed);
        operation.created_at_unix_ms = BASE_TIMESTAMP + offset as i64;
        operation.updated_at_unix_ms = BASE_TIMESTAMP + offset as i64;
        store::begin_stack_operation(&mut connection, &operation).expect("terminal op begun");
    }
    let incomplete_id = stack_operation_id();
    let incomplete = operation_with_id(incomplete_id.clone(), StackOperationStateRecord::Running);
    store::begin_stack_operation(&mut connection, &incomplete).expect("incomplete op begun");

    let retained =
        store::list_incomplete_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY)
            .expect("incomplete listing after pruning");
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, incomplete_id);

    use store::sql_schema::stack_operation::dsl as operation_dsl;
    let terminal_count: i64 = operation_dsl::stack_operation
        .filter(operation_dsl::repository_identity.eq(STACK_REPOSITORY_IDENTITY))
        .filter(operation_dsl::state.eq("completed"))
        .count()
        .get_result(&mut connection)
        .expect("terminal count after automatic pruning");
    assert_eq!(terminal_count, STACK_OPERATION_RETENTION_LIMIT);

    let pruned = store::prune_stack_operation_retention(&mut connection, STACK_REPOSITORY_IDENTITY)
        .expect("idempotent prune call");
    assert_eq!(pruned, 0);
}

#[test]
fn transitioning_an_operation_to_a_terminal_state_prunes_retention_without_a_new_begin_call() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let extra_terminal = usize::try_from(STACK_OPERATION_RETENTION_LIMIT).expect("limit fits") + 3;
    let mut running_ids = Vec::with_capacity(extra_terminal);
    for offset in 0..extra_terminal {
        let id = RecordId::generate().expect("generated operation id");
        let mut operation = operation_with_id(id.clone(), StackOperationStateRecord::Running);
        operation.created_at_unix_ms = BASE_TIMESTAMP + offset as i64;
        operation.updated_at_unix_ms = BASE_TIMESTAMP + offset as i64;
        store::begin_stack_operation(&mut connection, &operation).expect("running op begun");
        running_ids.push(id);
    }
    let survivor_id = stack_operation_id();
    let survivor = operation_with_id(survivor_id.clone(), StackOperationStateRecord::Running);
    store::begin_stack_operation(&mut connection, &survivor).expect("survivor op begun");

    use store::sql_schema::stack_operation::dsl as operation_dsl;
    let seeded_running_count: i64 = operation_dsl::stack_operation
        .filter(operation_dsl::repository_identity.eq(STACK_REPOSITORY_IDENTITY))
        .filter(operation_dsl::state.eq("running"))
        .count()
        .get_result(&mut connection)
        .expect("running count before any transition");
    assert_eq!(seeded_running_count, running_ids.len() as i64 + 1);

    for (offset, id) in running_ids.into_iter().enumerate() {
        store::transition_stack_operation_state(
            &mut connection,
            &id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Completed,
            BASE_TIMESTAMP + offset as i64 + 1_000,
        )
        .expect("transition to completed prunes retention");
    }

    let terminal_count: i64 = operation_dsl::stack_operation
        .filter(operation_dsl::repository_identity.eq(STACK_REPOSITORY_IDENTITY))
        .filter(operation_dsl::state.eq("completed"))
        .count()
        .get_result(&mut connection)
        .expect("terminal count after transition-time pruning");
    assert_eq!(terminal_count, STACK_OPERATION_RETENTION_LIMIT);

    let still_running =
        store::list_incomplete_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY)
            .expect("incomplete listing after transition-time pruning");
    assert_eq!(still_running.len(), 1);
    assert_eq!(still_running[0].id, survivor_id);
}

// see NGG-593: migration 38's FK is ON DELETE CASCADE, so retention pruning
// an operation must also remove its restore-edge snapshot, not just its row.
#[test]
fn retention_pruning_cascades_the_pruned_operations_restore_edge_snapshots() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);

    let retention_limit = usize::try_from(STACK_OPERATION_RETENTION_LIMIT).expect("limit fits");
    let extra_terminal = retention_limit + 3;
    let mut ids = Vec::with_capacity(extra_terminal);
    for offset in 0..extra_terminal {
        let id = RecordId::generate().expect("generated operation id");
        let mut operation = operation_with_id(id.clone(), StackOperationStateRecord::Completed);
        operation.created_at_unix_ms = BASE_TIMESTAMP + offset as i64;
        operation.updated_at_unix_ms = BASE_TIMESTAMP + offset as i64;
        store::begin_stack_operation(&mut connection, &operation).expect("terminal op begun");
        ids.push(id);
    }
    let pruned_ids = &ids[..extra_terminal - retention_limit];
    let kept_ids = &ids[extra_terminal - retention_limit..];
    assert!(!pruned_ids.is_empty());
    assert_eq!(kept_ids.len(), retention_limit);

    use store::sql_schema::stack_operation_restore_edge::dsl as restore_edge_dsl;

    for id in pruned_ids {
        assert_eq!(
            store::find_stack_operation(&mut connection, id, STACK_REPOSITORY_IDENTITY)
                .expect("pruned operation lookup"),
            None
        );
        let remaining_edges: i64 = restore_edge_dsl::stack_operation_restore_edge
            .filter(restore_edge_dsl::operation_id.eq(id))
            .count()
            .get_result(&mut connection)
            .expect("pruned operation restore-edge count");
        assert_eq!(remaining_edges, 0);
    }

    for id in kept_ids {
        assert!(
            store::find_stack_operation(&mut connection, id, STACK_REPOSITORY_IDENTITY)
                .expect("kept operation lookup")
                .is_some()
        );
        let snapshot = store::load_stack_operation_restore_edges(
            &mut connection,
            id,
            STACK_REPOSITORY_IDENTITY,
        )
        .expect("kept operation restore-edge snapshot");
        assert_eq!(snapshot.len(), 1);
    }
}

fn paused_state() -> StackOperationStateRecord {
    StackOperationStateRecord::Paused {
        pauses: vec![store::StoredStackPause {
            branch_name: "feature".to_string(),
            worktree_path: "/workspace/ngg-pause".to_string(),
            conflicted_paths: vec!["src/lib.rs".to_string()],
            diverged_paths: Vec::new(),
            blocked_descendants: Vec::new(),
            reason: store::StoredStackPauseReason::Conflict,
        }],
    }
}

fn begin_paused_operation(connection: &mut diesel::SqliteConnection) -> StackOperationRecord {
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![stack_step(0, "base", StoredStackStepState::Pending)],
    );
    store::begin_stack_operation(connection, &operation).expect("operation begun");
    for (offset, state) in [StackOperationStateRecord::Running, paused_state()].iter().enumerate() {
        store::transition_stack_operation_state(
            connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            state,
            BASE_TIMESTAMP + 1 + offset as i64,
        )
        .expect("operation reaches paused");
    }
    operation
}

#[test]
fn appending_steps_to_a_paused_operation_extends_the_journal_and_completion_passes_running() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);
    let operation = begin_paused_operation(&mut connection);
    let appended = vec![
        stack_step(1, "feature", StoredStackStepState::Skipped),
        stack_step(2, "base", StoredStackStepState::Pending),
    ];

    store::append_stack_operation_steps(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &appended,
        BASE_TIMESTAMP + 5,
    )
    .expect("steps appended while paused");

    let loaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation read")
            .expect("operation present");
    assert_eq!(loaded.steps.len(), operation.steps.len() + appended.len());
    let ordinals: Vec<i32> = loaded.steps.iter().map(|step| step.ordinal).collect();
    let expected: Vec<i32> = (0..).take(loaded.steps.len()).collect();
    assert_eq!(ordinals, expected);
    assert_eq!(&loaded.steps[operation.steps.len()..], appended.as_slice());
    assert_eq!(loaded.updated_at_unix_ms, BASE_TIMESTAMP + 5);
    assert_eq!(loaded.state, paused_state());

    assert!(
        store::transition_stack_operation_state(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Completed,
            BASE_TIMESTAMP + 6,
        )
        .is_err()
    );
    for state in [StackOperationStateRecord::Running, StackOperationStateRecord::Completed] {
        store::transition_stack_operation_state(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &state,
            BASE_TIMESTAMP + 6,
        )
        .expect("completion passes through running");
    }
    assert!(
        store::append_stack_operation_steps(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &[stack_step(3, "feature", StoredStackStepState::Pending)],
            BASE_TIMESTAMP + 7,
        )
        .is_err()
    );
}

#[test]
fn appending_steps_rejects_ordinal_gaps_foreign_scopes_and_unknown_operations_without_writing() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);
    let operation = begin_paused_operation(&mut connection);
    let valid = [stack_step(1, "feature", StoredStackStepState::Pending)];

    let gap = [stack_step(2, "feature", StoredStackStepState::Pending)];
    assert!(
        store::append_stack_operation_steps(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &gap,
            BASE_TIMESTAMP + 5,
        )
        .is_err()
    );
    let restart = [stack_step(0, "feature", StoredStackStepState::Pending)];
    assert!(
        store::append_stack_operation_steps(
            &mut connection,
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &restart,
            BASE_TIMESTAMP + 5,
        )
        .is_err()
    );
    assert!(
        store::append_stack_operation_steps(
            &mut connection,
            &operation.id,
            STACK_OTHER_REPOSITORY_IDENTITY,
            &valid,
            BASE_TIMESTAMP + 5,
        )
        .is_err()
    );
    assert!(
        store::append_stack_operation_steps(
            &mut connection,
            &RecordId::generate().expect("generated operation id"),
            STACK_REPOSITORY_IDENTITY,
            &valid,
            BASE_TIMESTAMP + 5,
        )
        .is_err()
    );

    let untouched =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("owner read")
            .expect("operation present");
    assert_eq!(untouched.steps, operation.steps);
    assert!(!untouched.steps.is_empty());
}

const LEGACY_PAUSED_JSON: &str = r#"[{"branch_name":"feature","worktree_path":"/workspace/ngg-pause","conflicted_paths":["src/lib.rs"],"blocked_descendants":[]}]"#;
const REWRITE_PAUSED_JSON: &str =
    "UPDATE stack_operation SET paused_json = ? WHERE id = ? AND repository_identity = ?";
const SINGLE_ROW: usize = 1;
const LEGACY_PAUSE_COUNT: usize = 1;

fn pauses_of(state: &StackOperationStateRecord) -> &[store::StoredStackPause] {
    match state {
        StackOperationStateRecord::Paused { pauses } => pauses,
        other => panic!("expected a paused operation: {other:?}"),
    }
}

#[test]
fn a_journalled_pause_reason_round_trips_and_a_legacy_pause_without_one_decodes_as_a_conflict() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_stack(&mut connection);
    let operation = begin_paused_operation(&mut connection);
    store::transition_stack_operation_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &StackOperationStateRecord::Running,
        BASE_TIMESTAMP + 8,
    )
    .expect("operation resumes before the cancelled pause");
    store::transition_stack_operation_state(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &StackOperationStateRecord::Paused {
            pauses: vec![store::StoredStackPause {
                branch_name: "feature".to_string(),
                worktree_path: "/workspace/ngg-pause".to_string(),
                conflicted_paths: Vec::new(),
                diverged_paths: Vec::new(),
                blocked_descendants: vec!["base".to_string()],
                reason: store::StoredStackPauseReason::Cancelled,
            }],
        },
        BASE_TIMESTAMP + 9,
    )
    .expect("cancelled pause journalled");

    let cancelled =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("cancelled read")
            .expect("operation present");
    let stored = pauses_of(&cancelled.state);
    assert_eq!(stored.len(), LEGACY_PAUSE_COUNT);
    assert_eq!(stored[0].reason, store::StoredStackPauseReason::Cancelled);
    assert_eq!(stored[0].blocked_descendants, vec!["base".to_string()]);

    let rewritten = diesel::sql_query(REWRITE_PAUSED_JSON)
        .bind::<diesel::sql_types::Text, _>(LEGACY_PAUSED_JSON)
        .bind::<diesel::sql_types::Text, _>(operation.id.as_str())
        .bind::<diesel::sql_types::Text, _>(STACK_REPOSITORY_IDENTITY)
        .execute(&mut connection)
        .expect("legacy pause payload written");
    assert_eq!(rewritten, SINGLE_ROW);

    let legacy =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("legacy read")
            .expect("operation present");
    let decoded = pauses_of(&legacy.state);
    assert_eq!(decoded.len(), LEGACY_PAUSE_COUNT);
    assert_eq!(decoded[0].reason, store::StoredStackPauseReason::Conflict);
    assert_eq!(decoded[0].branch_name, "feature");
    assert_eq!(decoded[0].conflicted_paths, vec!["src/lib.rs".to_string()]);
}
