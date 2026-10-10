// see NGG-593

use store::{StackOperationStateRecord, StackRecord, StackRestackCompletion, StoredStackStepState};

use crate::sql_support::{
    BASE_TIMESTAMP, STACK_REPOSITORY_IDENTITY, open_in, scratch, seeded_oid, stack, stack_edge,
    stack_node, stack_operation, stack_step,
};

const STACK_ID: &str = "stack-restack-completion";
const FOREIGN_STACK_ID: &str = "stack-restack-foreign";
const RESTACKED_FORK_SEED: &str = "40";
const RESTACKED_TIP_SEED: &str = "41";

fn seeded_stack(id: &str) -> StackRecord {
    stack(
        id,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    )
}

fn restacked(original: &StackRecord) -> StackRecord {
    let mut record = original.clone();
    record.nodes[1].tip_oid = seeded_oid(RESTACKED_TIP_SEED);
    record.edges[0].fork_oid = seeded_oid(RESTACKED_FORK_SEED);
    record
}

fn begin_running(connection: &mut diesel::SqliteConnection) -> store::StackOperationRecord {
    let operation = stack_operation(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        StackOperationStateRecord::Planned,
        vec![stack_step(0, "feature", StoredStackStepState::Applied)],
    );
    store::begin_stack_operation(connection, &operation).expect("operation begun");
    store::transition_stack_operation_state(
        connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        &StackOperationStateRecord::Running,
        BASE_TIMESTAMP + 1,
    )
    .expect("operation running");
    operation
}

#[test]
fn beginning_a_restack_snapshots_the_pre_operation_edges_and_completion_keeps_them() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let original = seeded_stack(STACK_ID);
    store::write_stack(&mut connection, &original).expect("stack seeded");
    let operation = begin_running(&mut connection);

    let snapshot = store::load_stack_operation_restore_edges(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
    )
    .expect("snapshot read");
    assert_eq!(snapshot.len(), original.edges.len());
    assert_eq!(snapshot, original.edges);

    let restacked_stack = restacked(&original);
    let completed = store::complete_stack_restack(
        &mut connection,
        &StackRestackCompletion {
            operation_id: operation.id.clone(),
            repository_identity: STACK_REPOSITORY_IDENTITY.to_string(),
            updated_at_unix_ms: BASE_TIMESTAMP + 2,
            stack: restacked_stack.clone(),
            import: None,
        },
    )
    .expect("restack completed");
    assert_eq!(completed.state, StackOperationStateRecord::Completed);

    let stored = store::load_stack(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("stack read")
        .expect("stack present");
    assert_eq!(stored.nodes, restacked_stack.nodes);
    assert_eq!(stored.edges, restacked_stack.edges);
    let kept = store::load_stack_operation_restore_edges(
        &mut connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
    )
    .expect("snapshot reread");
    assert_eq!(kept, original.edges);
}

#[test]
fn a_rejected_completion_leaves_the_operation_incomplete_and_the_stack_unchanged() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let original = seeded_stack(STACK_ID);
    store::write_stack(&mut connection, &original).expect("stack seeded");
    let mut foreign = seeded_stack(FOREIGN_STACK_ID);
    foreign.nodes[0].branch_name = "foreign-base".to_owned();
    foreign.nodes[1].branch_name = "foreign-feature".to_owned();
    foreign.edges[0].parent_branch = "foreign-base".to_owned();
    foreign.edges[0].child_branch = "foreign-feature".to_owned();
    store::write_stack(&mut connection, &foreign).expect("foreign stack seeded");
    let operation = begin_running(&mut connection);

    let rejected = store::complete_stack_restack(
        &mut connection,
        &StackRestackCompletion {
            operation_id: operation.id.clone(),
            repository_identity: STACK_REPOSITORY_IDENTITY.to_string(),
            updated_at_unix_ms: BASE_TIMESTAMP + 2,
            stack: restacked(&foreign),
            import: None,
        },
    );
    assert!(rejected.is_err());

    let reloaded =
        store::find_stack_operation(&mut connection, &operation.id, STACK_REPOSITORY_IDENTITY)
            .expect("operation read")
            .expect("operation present");
    assert_eq!(reloaded.state, StackOperationStateRecord::Running);
    let incomplete =
        store::list_incomplete_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY)
            .expect("incomplete listing");
    assert_eq!(incomplete.len(), 1);
    for (id, expected) in [(STACK_ID, &original), (FOREIGN_STACK_ID, &foreign)] {
        let stored = store::load_stack(&mut connection, id, STACK_REPOSITORY_IDENTITY)
            .expect("stack read")
            .expect("stack present");
        assert_eq!(stored.nodes, expected.nodes);
        assert_eq!(stored.edges, expected.edges);
    }
}
