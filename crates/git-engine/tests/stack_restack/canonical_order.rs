use super::*;

#[test]
fn reconciliation_exposes_restack_step_order_for_siblings_recorded_c_before_b() {
    let mut scenario =
        scenario("restack-canonical-sibling-order", &LINEAR_BRANCHES, |repo, base| {
            let a = branch_commit(repo, BRANCH_A, base);
            branch_commit(repo, BRANCH_C, a);
            branch_commit(repo, BRANCH_B, a);
        });
    let mut stack = scenario.validated.stack().clone();
    stack.nodes.sort_by(|left, right| right.branch_name.cmp(&left.branch_name));
    stack.edges.sort_by(|left, right| right.child_branch.cmp(&left.child_branch));
    assert_eq!(
        stack.nodes.iter().map(|node| node.branch_name.as_str()).collect::<Vec<_>>(),
        vec![BRANCH_C, BRANCH_B, BRANCH_A]
    );
    assert_eq!(
        stack.edges.iter().map(|edge| edge.child_branch.as_str()).collect::<Vec<_>>(),
        vec![BRANCH_C, BRANCH_B, BRANCH_A]
    );
    let repository =
        StackRepository::open(scenario.repo_path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();
    scenario.validated = validate_stack(&stack, &repository).unwrap();
    let reconciled = repository.reconcile(&scenario.validated).unwrap();
    let canonical = reconciled.iter().map(|row| row.branch_name.as_str()).collect::<Vec<_>>();
    assert_eq!(canonical, vec![BRANCH_A, BRANCH_B, BRANCH_C]);
    let preview = scenario.preview();
    let root = scenario.pause_root();
    let mut journal = RecordingJournal::default();
    let operation = apply_restack(
        context(scenario.repo_path(), &root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert_eq!(
        operation.steps.iter().map(|step| step.branch_name.as_str()).collect::<Vec<_>>(),
        canonical
    );
}
