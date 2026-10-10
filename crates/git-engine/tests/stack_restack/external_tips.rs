use super::*;

const LINEAR_NODE_COUNT: usize = 3;
const TREE_NODE_COUNT: usize = 4;

fn externally_advanced_parent(name: &str, forked: bool) -> Scenario {
    let mut scenario = if forked {
        let scenario = forked_scenario(name);
        let base = parent_of(scenario.repo(), scenario.original(BRANCH_A));
        scenario.repo().reference(MAIN_REF, base, true, REF_LOG).unwrap();
        scenario
    } else {
        up_to_date_linear_scenario(name)
    };
    let expected_nodes = if forked { TREE_NODE_COUNT } else { LINEAR_NODE_COUNT };
    assert_eq!(scenario.validated.ordered_nodes().len(), expected_nodes);
    let advanced = branch_file_commit(
        scenario.repo(),
        BRANCH_A,
        scenario.original(BRANCH_A),
        USER_FILE,
        USER_CONTENT,
    );
    let original = scenario.originals.iter_mut().find(|(name, _)| name == BRANCH_A).unwrap();
    original.1 = advanced;
    scenario
}

pub(super) fn assert_refresh_required(error: Error, branch_name: &str) {
    match stack_rejection(error) {
        StackRejection::ExpectedTipMismatch {
            branch_name: observed_branch,
            expected_oid,
            observed_oid,
        } => {
            assert_eq!(observed_branch, branch_name);
            assert!(!expected_oid.is_empty());
            assert!(!observed_oid.is_empty());
            assert_ne!(expected_oid, observed_oid);
        }
        other => panic!("expected a stack refresh diagnostic: {other:?}"),
    }
}

fn refuses_external_parent_preview(name: &str, forked: bool) {
    let scenario = externally_advanced_parent(name, forked);
    let refs_before = all_ref_names(scenario.repo());
    let error = preview_restack(
        scenario.repo_path(),
        &scenario.validated,
        STACK_RESTACK_MAX_REPLAY_COMMITS,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert_refresh_required(error, BRANCH_A);
    scenario.assert_refs_at_originals();
    assert_eq!(all_ref_names(scenario.repo()), refs_before);
}

#[test]
fn linear_preview_requires_refresh_after_an_external_parent_commit() {
    refuses_external_parent_preview("restack-external-linear-preview", false);
}

#[test]
fn tree_preview_requires_refresh_after_an_external_parent_commit() {
    refuses_external_parent_preview("restack-external-tree-preview", true);
}

#[test]
fn apply_requires_refresh_when_parent_moves_after_an_unchanged_preview() {
    let scenario = up_to_date_linear_scenario("restack-external-parent-apply");
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), LINEAR_NODE_COUNT);
    assert!(preview.affected_refs.is_empty());
    let advanced = branch_file_commit(
        scenario.repo(),
        BRANCH_A,
        scenario.original(BRANCH_A),
        USER_FILE,
        USER_CONTENT,
    );
    let refs_before = all_ref_names(scenario.repo());
    let mut journal = RecordingJournal::default();
    let root = scenario.pause_root();
    let error = apply_restack(
        context(scenario.repo_path(), &root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap_err();
    assert_refresh_required(error, BRANCH_A);
    assert!(journal.operation.is_none());
    assert_eq!(tip(scenario.repo(), BRANCH_A), advanced);
    for branch in [BRANCH_B, BRANCH_C] {
        assert_eq!(tip(scenario.repo(), branch), scenario.original(branch));
    }
    assert_eq!(all_ref_names(scenario.repo()), refs_before);
}
