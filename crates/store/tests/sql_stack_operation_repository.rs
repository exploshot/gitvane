// see NGG-369

use store::engine::Engine;
use store::{
    RecordId, STACK_OPERATION_RETENTION_LIMIT, StackGroup, StackOperationRecord,
    StackOperationStateRecord, StoredStackOperationKind, StoredStackResolutionTier,
    StoredStackStepState,
};

use crate::sql_support::{
    BASE_TIMESTAMP, STACK_OTHER_REPOSITORY_IDENTITY, STACK_REPOSITORY_IDENTITY, open_stack_engine,
    scratch, stack, stack_edge, stack_node, stack_operation, stack_operation_id, stack_step,
    stack_step_resolved,
};

const STACK_ID: &str = "stack-journal";

fn seed_stack(connection: &Engine) {
    let record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    );
    StackGroup::new(connection).write_stack(&record).expect("stack seeded");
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

// see NGG-403: a resolution tier is provenance, so the journal must return the
// tier it was given and leave an unrecorded one absent.
#[test]
fn a_journalled_resolution_tier_survives_the_reload_that_resumes_the_operation() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    seed_stack(&connection);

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
    StackGroup::new(&connection).begin_stack_operation(&operation).expect("operation begun");

    let loaded = StackGroup::new(&connection)
        .find_stack_operation(&operation.id, STACK_REPOSITORY_IDENTITY)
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
    let connection = open_stack_engine(directory.path());
    seed_stack(&connection);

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
    StackGroup::new(&connection).begin_stack_operation(&operation).expect("operation begun");
    StackGroup::new(&connection)
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Running,
            BASE_TIMESTAMP + 1,
        )
        .expect("transition to running");
    StackGroup::new(&connection)
        .set_stack_operation_step_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            0,
            StoredStackStepState::Applied,
            BASE_TIMESTAMP + 1,
        )
        .expect("first step applied before the crash");

    drop(connection);
    let connection = open_stack_engine(directory.path());

    let resumed_candidates = StackGroup::new(&connection)
        .list_incomplete_stack_operations(STACK_REPOSITORY_IDENTITY)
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
    let paused = StackGroup::new(&connection)
        .transition_stack_operation_state(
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

    StackGroup::new(&connection)
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Running,
            BASE_TIMESTAMP + 3,
        )
        .expect("transition back to running past the pause");
    StackGroup::new(&connection)
        .set_stack_operation_step_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            1,
            StoredStackStepState::Applied,
            BASE_TIMESTAMP + 3,
        )
        .expect("second step applied after resume");
    let completed = StackGroup::new(&connection)
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Completed,
            BASE_TIMESTAMP + 3,
        )
        .expect("transition to completed");
    assert_eq!(completed.state, StackOperationStateRecord::Completed);
    assert!(
        StackGroup::new(&connection)
            .list_incomplete_stack_operations(STACK_REPOSITORY_IDENTITY)
            .expect("resume scan after completion")
            .is_empty()
    );
}

#[test]
fn a_terminal_operation_rejects_a_further_transition_and_a_step_state_update_on_a_real_step() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    seed_stack(&connection);

    let steps = vec![stack_step(0, "feature", StoredStackStepState::Applied)];
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Completed,
        steps,
    );
    StackGroup::new(&connection).begin_stack_operation(&operation).expect("operation begun");

    assert!(
        StackGroup::new(&connection)
            .transition_stack_operation_state(
                &operation.id,
                STACK_REPOSITORY_IDENTITY,
                &StackOperationStateRecord::Running,
                BASE_TIMESTAMP + 1,
            )
            .is_err()
    );
    assert!(
        StackGroup::new(&connection)
            .set_stack_operation_step_state(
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
    let connection = open_stack_engine(directory.path());
    seed_stack(&connection);
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![stack_step(0, "feature", StoredStackStepState::Applied)],
    );
    StackGroup::new(&connection).begin_stack_operation(&operation).expect("operation begun");
    for state in [
        StackOperationStateRecord::Running,
        StackOperationStateRecord::Failed { detail: "replay failed".to_string() },
    ] {
        StackGroup::new(&connection)
            .transition_stack_operation_state(
                &operation.id,
                STACK_REPOSITORY_IDENTITY,
                &state,
                BASE_TIMESTAMP + 1,
            )
            .expect("operation reaches failed");
    }
    StackGroup::new(&connection)
        .set_stack_operation_step_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            0,
            StoredStackStepState::RolledBack,
            BASE_TIMESTAMP + 2,
        )
        .expect("failed operation step rolled back");
    let aborted = StackGroup::new(&connection)
        .transition_stack_operation_state(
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
fn an_operation_is_invisible_from_a_different_repository_identity() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    seed_stack(&connection);

    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        Vec::new(),
    );
    StackGroup::new(&connection).begin_stack_operation(&operation).expect("operation begun");
    assert!(
        StackGroup::new(&connection)
            .find_stack_operation(&operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("owner scoped read")
            .is_some()
    );
    assert_eq!(
        StackGroup::new(&connection)
            .list_incomplete_stack_operations(STACK_REPOSITORY_IDENTITY)
            .expect("owner scoped listing")
            .len(),
        1
    );

    assert!(
        StackGroup::new(&connection)
            .find_stack_operation(&operation.id, STACK_OTHER_REPOSITORY_IDENTITY)
            .expect("scoped read")
            .is_none()
    );
    assert!(
        StackGroup::new(&connection)
            .list_incomplete_stack_operations(STACK_OTHER_REPOSITORY_IDENTITY)
            .expect("scoped listing")
            .is_empty()
    );
}

#[test]
fn retention_pruning_keeps_only_the_newest_terminal_operations_and_never_touches_incomplete_ones() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    seed_stack(&connection);

    let extra_terminal = usize::try_from(STACK_OPERATION_RETENTION_LIMIT).expect("limit fits") + 3;
    let mut terminal_ids = Vec::with_capacity(extra_terminal);
    for offset in 0..extra_terminal {
        let id = RecordId::generate().expect("generated operation id");
        let mut operation = operation_with_id(id.clone(), StackOperationStateRecord::Completed);
        operation.created_at_unix_ms = BASE_TIMESTAMP + offset as i64;
        operation.updated_at_unix_ms = BASE_TIMESTAMP + offset as i64;
        StackGroup::new(&connection).begin_stack_operation(&operation).expect("terminal op begun");
        terminal_ids.push(id);
    }
    let incomplete_id = stack_operation_id();
    let incomplete = operation_with_id(incomplete_id.clone(), StackOperationStateRecord::Running);
    StackGroup::new(&connection).begin_stack_operation(&incomplete).expect("incomplete op begun");

    let retained = StackGroup::new(&connection)
        .list_incomplete_stack_operations(STACK_REPOSITORY_IDENTITY)
        .expect("incomplete listing after pruning");
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, incomplete_id);

    let terminal_count = surviving_count(&connection, &terminal_ids);
    assert_eq!(terminal_count, STACK_OPERATION_RETENTION_LIMIT);

    let pruned = StackGroup::new(&connection)
        .prune_stack_operation_retention(STACK_REPOSITORY_IDENTITY)
        .expect("idempotent prune call");
    assert_eq!(pruned, 0);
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

fn begin_paused_operation(connection: &Engine) -> StackOperationRecord {
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![stack_step(0, "base", StoredStackStepState::Pending)],
    );
    StackGroup::new(connection).begin_stack_operation(&operation).expect("operation begun");
    for (offset, state) in [StackOperationStateRecord::Running, paused_state()].iter().enumerate() {
        StackGroup::new(connection)
            .transition_stack_operation_state(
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
    let connection = open_stack_engine(directory.path());
    seed_stack(&connection);
    let operation = begin_paused_operation(&connection);
    let appended = vec![
        stack_step(1, "feature", StoredStackStepState::Skipped),
        stack_step(2, "base", StoredStackStepState::Pending),
    ];

    StackGroup::new(&connection)
        .append_stack_operation_steps(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &appended,
            BASE_TIMESTAMP + 5,
        )
        .expect("steps appended while paused");

    let loaded = StackGroup::new(&connection)
        .find_stack_operation(&operation.id, STACK_REPOSITORY_IDENTITY)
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
        StackGroup::new(&connection)
            .transition_stack_operation_state(
                &operation.id,
                STACK_REPOSITORY_IDENTITY,
                &StackOperationStateRecord::Completed,
                BASE_TIMESTAMP + 6,
            )
            .is_err()
    );
    for state in [StackOperationStateRecord::Running, StackOperationStateRecord::Completed] {
        StackGroup::new(&connection)
            .transition_stack_operation_state(
                &operation.id,
                STACK_REPOSITORY_IDENTITY,
                &state,
                BASE_TIMESTAMP + 6,
            )
            .expect("completion passes through running");
    }
    assert!(
        StackGroup::new(&connection)
            .append_stack_operation_steps(
                &operation.id,
                STACK_REPOSITORY_IDENTITY,
                &[stack_step(3, "feature", StoredStackStepState::Pending)],
                BASE_TIMESTAMP + 7,
            )
            .is_err()
    );
}

fn surviving_count(connection: &Engine, ids: &[RecordId]) -> i64 {
    ids.iter()
        .filter(|id| {
            StackGroup::new(connection)
                .find_stack_operation(id, STACK_REPOSITORY_IDENTITY)
                .expect("operation lookup")
                .is_some()
        })
        .count() as i64
}
