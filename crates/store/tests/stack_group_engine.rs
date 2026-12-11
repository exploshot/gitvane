use sha2::{Digest, Sha256};
use shared_errors::{Error, StackRejection};
use shared_types::NewDroppedEntityChange;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::{
    RecordId, STACK_OPERATION_RETENTION_LIMIT, StackGroup, StackOperationRecord,
    StackOperationStateRecord, StackRecord, StackRestackCompletion, StoredStackOperationKind,
    StoredStackStepState,
};

use crate::sql_support::{
    BASE_TIMESTAMP, STACK_OTHER_REPOSITORY_IDENTITY, STACK_REPOSITORY_IDENTITY, scratch, seeded_id,
    seeded_oid, stack, stack_edge, stack_node, stack_operation, stack_operation_id, stack_step,
};

const ENGINE_FILE: &str = "stack-group.redb";
const STACK_ID: &str = "stack-engine";
const FOREIGN_STACK_ID: &str = "stack-engine-foreign";
const RESTACKED_FORK_SEED: &str = "40";
const RESTACKED_TIP_SEED: &str = "41";
const EXTRA_TERMINAL_OPERATIONS: usize = 3;
const OPERATION_NAME: &str = "restack-engine";
const TRUNK: &str = "1111111111111111111111111111111111111111";
const RESOLVED: &str = "2222222222222222222222222222222222222222";
const DROPPED_TEXT: &str = "fn example() { upstream(); }";
const REVIEWED_AT: i64 = 1_700_000_000_999;
const FIRST_GENERATED_ID_SEED: usize = 0x50;

fn open(directory: &tempfile::TempDir) -> Engine {
    Engine::open(&directory.path().join(ENGINE_FILE), DEFAULT_COMMIT_LIMITS).expect("engine opened")
}

fn seeded_stack(id: &str) -> StackRecord {
    stack(
        id,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    )
}

fn foreign_stack() -> StackRecord {
    let mut foreign = seeded_stack(FOREIGN_STACK_ID);
    foreign.nodes[0].branch_name = "foreign-base".to_owned();
    foreign.nodes[1].branch_name = "foreign-feature".to_owned();
    foreign.edges[0].parent_branch = "foreign-base".to_owned();
    foreign.edges[0].child_branch = "foreign-feature".to_owned();
    foreign
}

fn restacked(original: &StackRecord) -> StackRecord {
    let mut record = original.clone();
    record.nodes[1].tip_oid = seeded_oid(RESTACKED_TIP_SEED);
    record.edges[0].fork_oid = seeded_oid(RESTACKED_FORK_SEED);
    record
}

fn running_operation(group: &StackGroup) -> StackOperationRecord {
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![stack_step(0, "feature", StoredStackStepState::Applied)],
    );
    group.begin_stack_operation(&operation).expect("operation begun");
    group
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Running,
            BASE_TIMESTAMP + 1,
        )
        .expect("operation running");
    operation
}

fn operation_with_id(id: RecordId, state: StackOperationStateRecord) -> StackOperationRecord {
    StackOperationRecord {
        id,
        stack_id: STACK_ID.to_owned(),
        repository_identity: STACK_REPOSITORY_IDENTITY.to_owned(),
        kind: StoredStackOperationKind::Restack,
        state,
        steps: Vec::new(),
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: BASE_TIMESTAMP,
        updated_at_unix_ms: BASE_TIMESTAMP,
    }
}

fn dropped_change(
    operation_id: &str,
    qualified_name: &str,
    recorded_at: i64,
) -> NewDroppedEntityChange {
    NewDroppedEntityChange {
        repository_identity: STACK_REPOSITORY_IDENTITY.to_owned(),
        stack_id: STACK_ID.to_owned(),
        operation_id: operation_id.to_owned(),
        branch_name: "feature".to_owned(),
        entity_kind: "function_item".to_owned(),
        qualified_name: qualified_name.to_owned(),
        file_path: "src/lib.rs".to_owned(),
        trunk_commit_oid: TRUNK.to_owned(),
        resolved_commit_oid: RESOLVED.to_owned(),
        content_sha256: format!("{:x}", Sha256::digest(DROPPED_TEXT.as_bytes())),
        dropped_text: DROPPED_TEXT.to_owned(),
        recorded_at_unix_ms: recorded_at,
    }
}

fn stack_rejection(error: Error) -> StackRejection {
    match error {
        Error::Stack { reason } => reason,
        other => panic!("expected a stack rejection, got {other:?}"),
    }
}

#[test]
fn completing_a_restack_commits_the_stack_and_keeps_the_pre_operation_edges() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    let original = seeded_stack(STACK_ID);
    group.write_stack(&original).expect("stack seeded");
    let operation = running_operation(&group);

    let snapshot = group
        .stack_operation_restore_edges(&operation.id, STACK_REPOSITORY_IDENTITY)
        .expect("snapshot read");
    assert_eq!(snapshot, original.edges);

    let restacked_stack = restacked(&original);
    let completed = group
        .complete_stack_restack(&StackRestackCompletion {
            operation_id: operation.id.clone(),
            repository_identity: STACK_REPOSITORY_IDENTITY.to_owned(),
            updated_at_unix_ms: BASE_TIMESTAMP + 2,
            stack: restacked_stack.clone(),
            import: None,
        })
        .expect("restack completed");
    assert_eq!(completed.state, StackOperationStateRecord::Completed);
    assert!(
        group
            .list_incomplete_stack_operations(STACK_REPOSITORY_IDENTITY)
            .expect("incomplete listing")
            .is_empty()
    );
    let stored = group
        .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("stack read")
        .expect("stack present");
    assert_eq!(stored.nodes, restacked_stack.nodes);
    assert_eq!(stored.edges, restacked_stack.edges);
    let kept = group
        .stack_operation_restore_edges(&operation.id, STACK_REPOSITORY_IDENTITY)
        .expect("snapshot reread");
    assert_eq!(kept, original.edges);
}

#[test]
fn a_rejected_completion_leaves_the_operation_incomplete_and_every_stack_unchanged() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    let original = seeded_stack(STACK_ID);
    let foreign = foreign_stack();
    group.write_stack(&original).expect("stack seeded");
    group.write_stack(&foreign).expect("foreign stack seeded");
    let operation = running_operation(&group);

    let rejected = group.complete_stack_restack(&StackRestackCompletion {
        operation_id: operation.id.clone(),
        repository_identity: STACK_REPOSITORY_IDENTITY.to_owned(),
        updated_at_unix_ms: BASE_TIMESTAMP + 2,
        stack: restacked(&foreign),
        import: None,
    });
    assert!(rejected.is_err());

    let reloaded = group
        .find_stack_operation(&operation.id, STACK_REPOSITORY_IDENTITY)
        .expect("operation read")
        .expect("operation present");
    assert_eq!(reloaded.state, StackOperationStateRecord::Running);
    assert_eq!(
        group
            .list_incomplete_stack_operations(STACK_REPOSITORY_IDENTITY)
            .expect("incomplete listing")
            .len(),
        1
    );
    for (id, expected) in [(STACK_ID, &original), (FOREIGN_STACK_ID, &foreign)] {
        let stored = group
            .load_stack(id, STACK_REPOSITORY_IDENTITY)
            .expect("stack read")
            .expect("stack present");
        assert_eq!(stored.nodes, expected.nodes);
        assert_eq!(stored.edges, expected.edges);
    }
}

#[test]
fn a_stack_write_is_blocked_while_an_operation_is_incomplete() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    let original = seeded_stack(STACK_ID);
    group.write_stack(&original).expect("stack seeded");
    running_operation(&group);

    let blocked = group.write_stack(&restacked(&original)).expect_err("write blocked");
    assert!(matches!(
        stack_rejection(blocked),
        StackRejection::IncompleteOperationsBlockWrite { .. }
    ));
    let deletion =
        group.delete_stack(STACK_ID, STACK_REPOSITORY_IDENTITY).expect_err("delete blocked");
    assert!(matches!(
        stack_rejection(deletion),
        StackRejection::IncompleteOperationsBlockDelete { .. }
    ));
}

#[test]
fn a_branch_may_belong_to_one_stack_per_repository_only() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    group.write_stack(&seeded_stack(STACK_ID)).expect("stack seeded");

    let clash = group.write_stack(&seeded_stack(FOREIGN_STACK_ID)).expect_err("branch clash");
    assert!(matches!(stack_rejection(clash), StackRejection::BranchInTwoStacks { .. }));

    let other_repository = stack(
        FOREIGN_STACK_ID,
        STACK_OTHER_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    );
    group.write_stack(&other_repository).expect("same branches in another repository");
}

#[test]
fn deleting_a_stack_releases_its_branches() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    group.write_stack(&seeded_stack(STACK_ID)).expect("stack seeded");

    assert!(group.delete_stack(STACK_ID, STACK_REPOSITORY_IDENTITY).expect("stack deleted"));
    assert!(!group.delete_stack(STACK_ID, STACK_REPOSITORY_IDENTITY).expect("second delete"));
    group.write_stack(&seeded_stack(FOREIGN_STACK_ID)).expect("branches released");
}

#[test]
fn a_write_at_a_stale_revision_is_rejected_and_a_current_one_advances_it() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    let original = seeded_stack(STACK_ID);
    group.write_stack(&original).expect("stack seeded");
    let revision = group.stack_revision(STACK_REPOSITORY_IDENTITY).expect("revision read");

    let stale = group
        .write_stack_at_revision(&restacked(&original), None, revision - 1)
        .expect_err("stale revision");
    assert!(matches!(
        stale,
        Error::Stack { reason: StackRejection::StackRecoveryPreviewStale { .. } }
    ));
    group.write_stack_at_revision(&restacked(&original), None, revision).expect("current revision");
    assert!(group.stack_revision(STACK_REPOSITORY_IDENTITY).expect("revision reread") > revision);
}

#[test]
fn a_terminal_operation_rejects_a_further_transition_and_step_update() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    group.write_stack(&seeded_stack(STACK_ID)).expect("stack seeded");
    let operation = running_operation(&group);

    group
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Completed,
            BASE_TIMESTAMP + 2,
        )
        .expect("operation completed");
    assert!(
        group
            .transition_stack_operation_state(
                &operation.id,
                STACK_REPOSITORY_IDENTITY,
                &StackOperationStateRecord::Running,
                BASE_TIMESTAMP + 3,
            )
            .is_err()
    );
    assert!(
        group
            .set_stack_operation_step_state(
                &operation.id,
                STACK_REPOSITORY_IDENTITY,
                0,
                StoredStackStepState::RolledBack,
                BASE_TIMESTAMP + 3,
            )
            .is_err()
    );
}

#[test]
fn a_failed_operation_rolls_steps_back_and_can_be_aborted() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    group.write_stack(&seeded_stack(STACK_ID)).expect("stack seeded");
    let operation = running_operation(&group);

    group
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Failed { detail: "boom".to_owned() },
            BASE_TIMESTAMP + 2,
        )
        .expect("operation failed");
    assert_eq!(
        group
            .list_recoverable_stack_operations(STACK_REPOSITORY_IDENTITY)
            .expect("recoverable listing")
            .len(),
        1
    );
    group
        .set_stack_operation_step_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            0,
            StoredStackStepState::RolledBack,
            BASE_TIMESTAMP + 3,
        )
        .expect("step rolled back");
    assert!(
        group
            .set_stack_operation_step_state(
                &operation.id,
                STACK_REPOSITORY_IDENTITY,
                0,
                StoredStackStepState::Applied,
                BASE_TIMESTAMP + 4,
            )
            .is_err()
    );
    let aborted = group
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Aborted,
            BASE_TIMESTAMP + 5,
        )
        .expect("operation aborted");
    assert_eq!(aborted.steps[0].state, StoredStackStepState::RolledBack);
}

#[test]
fn recoverable_listing_requires_the_stack_to_exist() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    group.write_stack(&seeded_stack(STACK_ID)).expect("stack seeded");
    let operation = running_operation(&group);
    group
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Aborted,
            BASE_TIMESTAMP + 2,
        )
        .expect("operation aborted");
    assert_eq!(
        group
            .list_recoverable_stack_operations(STACK_REPOSITORY_IDENTITY)
            .expect("recoverable listing")
            .len(),
        1
    );

    assert!(group.delete_stack(STACK_ID, STACK_REPOSITORY_IDENTITY).expect("stack deleted"));
    assert!(
        group
            .list_recoverable_stack_operations(STACK_REPOSITORY_IDENTITY)
            .expect("recoverable listing after delete")
            .is_empty()
    );
}

#[test]
fn an_operation_is_invisible_from_a_different_repository_identity() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    group.write_stack(&seeded_stack(STACK_ID)).expect("stack seeded");
    let operation = running_operation(&group);

    assert!(
        group
            .find_stack_operation(&operation.id, STACK_OTHER_REPOSITORY_IDENTITY)
            .expect("foreign read")
            .is_none()
    );
    assert!(
        group
            .set_stack_operation_step_state(
                &operation.id,
                STACK_OTHER_REPOSITORY_IDENTITY,
                0,
                StoredStackStepState::Applied,
                BASE_TIMESTAMP + 2,
            )
            .is_err()
    );
}

#[test]
fn retention_pruning_keeps_the_newest_terminal_operations_and_never_touches_incomplete_ones() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    group.write_stack(&seeded_stack(STACK_ID)).expect("stack seeded");

    let retained_terminal = usize::try_from(STACK_OPERATION_RETENTION_LIMIT).expect("limit fits");
    let mut ids = Vec::new();
    for offset in 0..retained_terminal + EXTRA_TERMINAL_OPERATIONS {
        let id = seeded_id(&format!("{:02x}", FIRST_GENERATED_ID_SEED + offset));
        let timestamp = BASE_TIMESTAMP + i64::try_from(offset).expect("offset fits");
        let mut operation = operation_with_id(id.clone(), StackOperationStateRecord::Completed);
        operation.created_at_unix_ms = timestamp;
        operation.updated_at_unix_ms = timestamp;
        group.begin_stack_operation(&operation).expect("terminal operation begun");
        ids.push(id);
    }
    let incomplete_id = stack_operation_id();
    group
        .begin_stack_operation(&operation_with_id(
            incomplete_id.clone(),
            StackOperationStateRecord::Running,
        ))
        .expect("incomplete operation begun");

    let incomplete = group
        .list_incomplete_stack_operations(STACK_REPOSITORY_IDENTITY)
        .expect("incomplete listing");
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].id, incomplete_id);
    for pruned in &ids[..EXTRA_TERMINAL_OPERATIONS] {
        assert!(
            group
                .find_stack_operation(pruned, STACK_REPOSITORY_IDENTITY)
                .expect("pruned read")
                .is_none()
        );
    }
    for kept in &ids[EXTRA_TERMINAL_OPERATIONS..] {
        assert!(
            group
                .find_stack_operation(kept, STACK_REPOSITORY_IDENTITY)
                .expect("kept read")
                .is_some()
        );
    }
}

#[test]
fn dropped_changes_are_hidden_until_committed_and_while_their_operation_is_incomplete() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    group.write_stack(&seeded_stack(STACK_ID)).expect("stack seeded");
    let operation = running_operation(&group);
    let operation_name = operation.id.as_str();
    group
        .insert_dropped_entity_changes(&[dropped_change(operation_name, "module::first", 10)])
        .expect("pending inserted");
    group
        .insert_dropped_entity_changes(&[dropped_change(operation_name, "module::first", 10)])
        .expect("duplicate ignored");
    assert!(
        group
            .list_dropped_entity_changes(STACK_REPOSITORY_IDENTITY, STACK_ID)
            .expect("pending listing")
            .is_empty()
    );

    group
        .commit_dropped_entity_changes(STACK_REPOSITORY_IDENTITY, operation_name)
        .expect("committed");
    assert!(
        group
            .list_dropped_entity_changes(STACK_REPOSITORY_IDENTITY, STACK_ID)
            .expect("incomplete operation listing")
            .is_empty()
    );

    group
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Completed,
            BASE_TIMESTAMP + 2,
        )
        .expect("operation completed");
    let visible = group
        .list_dropped_entity_changes(STACK_REPOSITORY_IDENTITY, STACK_ID)
        .expect("visible listing");
    assert_eq!(visible.len(), 1);
    assert!(
        group
            .mark_dropped_entity_change_reviewed(
                STACK_REPOSITORY_IDENTITY,
                STACK_ID,
                visible[0].id,
                REVIEWED_AT,
            )
            .expect("reviewed")
    );
    assert!(
        !group
            .mark_dropped_entity_change_reviewed(
                STACK_REPOSITORY_IDENTITY,
                STACK_ID,
                visible[0].id,
                REVIEWED_AT,
            )
            .expect("second review")
    );
}

#[test]
fn deleting_pending_dropped_changes_by_branch_keeps_the_others() {
    let directory = scratch();
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    let mut other_branch = dropped_change(OPERATION_NAME, "module::second", 11);
    other_branch.branch_name = "base".to_owned();
    group
        .insert_dropped_entity_changes(&[
            dropped_change(OPERATION_NAME, "module::first", 10),
            other_branch,
        ])
        .expect("pending inserted");

    group
        .delete_pending_dropped_entity_changes(
            STACK_REPOSITORY_IDENTITY,
            OPERATION_NAME,
            Some("feature"),
        )
        .expect("branch pending deleted");
    group
        .commit_dropped_entity_changes(STACK_REPOSITORY_IDENTITY, OPERATION_NAME)
        .expect("committed");
    let listed =
        group.list_dropped_entity_changes(STACK_REPOSITORY_IDENTITY, STACK_ID).expect("listing");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].branch_name, "base");
}

#[test]
fn stack_group_state_survives_reopening_the_engine() {
    let directory = scratch();
    let original = seeded_stack(STACK_ID);
    {
        let engine = open(&directory);
        let group = StackGroup::new(&engine);
        group.write_stack(&original).expect("stack seeded");
        running_operation(&group);
    }
    let engine = open(&directory);
    let group = StackGroup::new(&engine);
    let stored = group
        .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("stack read")
        .expect("stack present");
    assert_eq!(stored.nodes, original.nodes);
    assert_eq!(
        group
            .list_incomplete_stack_operations(STACK_REPOSITORY_IDENTITY)
            .expect("incomplete listing")
            .len(),
        1
    );
}
