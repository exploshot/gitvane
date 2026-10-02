use workspace_runtime::mutations::MutationOperation;

#[test]
fn add_worktree_serializes_user_chosen_placement_for_remote_mutation() {
    let operation = MutationOperation::AddWorktree {
        name: "topic".to_owned(),
        worktree_path: "/tmp/topic".to_owned(),
        branch_name: "topic".to_owned(),
        placement: git_engine::WorktreePlacement::UserChosenPath,
    };
    let encoded = serde_json::to_value(operation).unwrap();
    assert_eq!(encoded["parameters"]["placement"], "userChosenPath");
}
