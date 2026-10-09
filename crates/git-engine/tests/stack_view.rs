use crate::common::{
    bare_remote::{BareRemoteFixture, MAIN_BRANCH, MAIN_REF},
    test_signature,
};
use git_engine::read_stack_branch_summaries;
use shared_types::{Stack, StackBranchUnavailable, StackEdge, StackId, StackNode, StackProvenance};

const BRANCH: &str = "feature/stack-view";
const REF: &str = "refs/heads/feature/stack-view";
const SUBJECT: &str = "Add stack view details";
const FILE: &str = "stack-view.txt";
const FILE_MODE: i32 = 0o100644;

fn fixture() -> (BareRemoteFixture, Stack) {
    let fixture = BareRemoteFixture::new("stack-view");
    let (parent_oid, tip) = commit_stack_tip(&fixture.local);
    let stack = Stack {
        id: StackId::new("stack-view-test".to_string()),
        repository_identity: "fixture".to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: BRANCH.to_string(),
            tip_oid: tip.to_string(),
            provider_binding: None,
        }],
        edges: vec![StackEdge {
            child_branch: BRANCH.to_string(),
            parent_branch: MAIN_BRANCH.to_string(),
            fork_oid: parent_oid.to_string(),
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    (fixture, stack)
}

fn commit_stack_tip(repository: &git2::Repository) -> (git2::Oid, git2::Oid) {
    let parent_oid = repository.refname_to_id(MAIN_REF).unwrap();
    let parent = repository.find_commit(parent_oid).unwrap();
    let parent_tree = parent.tree().unwrap();
    let blob = repository.blob(b"stack details\n").unwrap();
    let mut builder = repository.treebuilder(Some(&parent_tree)).unwrap();
    builder.insert(FILE, blob, FILE_MODE).unwrap();
    let tree = repository.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    let tip = repository.commit(None, &signature, &signature, SUBJECT, &tree, &[&parent]).unwrap();
    repository.reference(REF, tip, true, SUBJECT).unwrap();
    (parent_oid, tip)
}

#[test]
fn stack_view_reads_own_commits_and_parent_diff_in_one_batch() {
    let (fixture, stack) = fixture();
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let rows = read_stack_branch_summaries(path, &stack).unwrap();
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), stack.nodes.len());
    let row = &rows[0];
    assert_eq!(row.ahead, 1);
    assert_eq!(row.base_oid.as_deref(), Some(stack.edges[0].fork_oid.as_str()));
    assert_eq!(row.behind, 0);
    assert_eq!(row.files_changed, 1);
    assert_eq!(row.additions, 1);
    assert_eq!(row.deletions, 0);
    assert_eq!(row.commits.len(), 1);
    assert_eq!(row.commits[0].subject, SUBJECT);
    assert!(!row.checked_out);
    assert!(row.unavailable.is_none());
    let repository = &fixture.local;
    let trunk = repository.find_commit(repository.refname_to_id(MAIN_REF).unwrap()).unwrap();
    let trunk_tree = trunk.tree().unwrap();
    let parent_blob = repository.blob(b"parent advanced\n").unwrap();
    let mut builder = repository.treebuilder(Some(&trunk_tree)).unwrap();
    builder.insert("parent.txt", parent_blob, FILE_MODE).unwrap();
    let advanced_tree = repository.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repository
        .commit(Some(MAIN_REF), &signature, &signature, "Advance parent", &advanced_tree, &[&trunk])
        .unwrap();
    let moved_parent_rows = read_stack_branch_summaries(path, &stack).unwrap();
    assert!(!moved_parent_rows.is_empty());
    assert_eq!(moved_parent_rows.len(), stack.nodes.len());
    assert_eq!(moved_parent_rows[0].ahead, 1);
    assert_eq!(moved_parent_rows[0].base_oid.as_deref(), Some(stack.edges[0].fork_oid.as_str()));
    assert_eq!(moved_parent_rows[0].behind, 1);
    assert_eq!(moved_parent_rows[0].files_changed, 1);
    assert_eq!(moved_parent_rows[0].additions, 1);
    assert_eq!(moved_parent_rows[0].deletions, 0);
    assert_eq!(moved_parent_rows[0].commits.len(), 1);
    assert_eq!(moved_parent_rows[0].commits[0].subject, SUBJECT);
}

#[test]
fn stack_view_keeps_other_rows_when_one_branch_is_missing() {
    let (fixture, mut stack) = fixture();
    stack.nodes.push(StackNode {
        branch_name: "feature/missing".to_string(),
        tip_oid: stack.nodes[0].tip_oid.clone(),
        provider_binding: None,
    });
    stack.edges.push(StackEdge {
        child_branch: "feature/missing".to_string(),
        parent_branch: MAIN_BRANCH.to_string(),
        fork_oid: stack.edges[0].fork_oid.clone(),
        primary: true,
    });
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let rows = read_stack_branch_summaries(path, &stack).unwrap();
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), stack.nodes.len());
    assert!(rows[0].unavailable.is_none());
    assert_eq!(rows[1].unavailable, Some(StackBranchUnavailable::MissingBranch));
    assert!(rows[1].tip_oid.is_none());
}

#[test]
fn stack_view_adoption_requires_a_fast_forwarded_tip() {
    let (fixture, stack) = fixture();
    let repository = &fixture.local;
    let recorded = repository.find_commit(repository.refname_to_id(REF).unwrap()).unwrap();
    let recorded_tree = recorded.tree().unwrap();
    let added_blob = repository.blob(b"another commit\n").unwrap();
    let mut builder = repository.treebuilder(Some(&recorded_tree)).unwrap();
    builder.insert("second.txt", added_blob, FILE_MODE).unwrap();
    let added_tree = repository.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    let advanced = repository
        .commit(None, &signature, &signature, "Advance tip", &added_tree, &[&recorded])
        .unwrap();
    repository.reference(REF, advanced, true, SUBJECT).unwrap();
    let path = repository.workdir().unwrap().to_str().unwrap();
    let advanced_rows = read_stack_branch_summaries(path, &stack).unwrap();
    assert!(!advanced_rows.is_empty());
    assert_eq!(advanced_rows.len(), stack.nodes.len());
    assert!(advanced_rows[0].can_adopt_tip);
    let trunk = repository.find_commit(repository.refname_to_id(MAIN_REF).unwrap()).unwrap();
    let rewritten = repository
        .commit(None, &signature, &signature, "Rewrite tip", &added_tree, &[&trunk])
        .unwrap();
    repository.reference(REF, rewritten, true, SUBJECT).unwrap();
    let rewritten_rows = read_stack_branch_summaries(path, &stack).unwrap();
    assert!(!rewritten_rows.is_empty());
    assert_eq!(rewritten_rows.len(), stack.nodes.len());
    assert!(!rewritten_rows[0].can_adopt_tip);
}

#[test]
fn stack_view_keeps_a_commit_without_a_subject() {
    let (fixture, stack) = fixture();
    let repository = &fixture.local;
    let recorded = repository.find_commit(repository.refname_to_id(REF).unwrap()).unwrap();
    let tree = recorded.tree().unwrap();
    let signature = test_signature();
    repository.commit(Some(REF), &signature, &signature, "", &tree, &[&recorded]).unwrap();

    let path = repository.workdir().unwrap().to_str().unwrap();
    let rows = read_stack_branch_summaries(path, &stack).unwrap();
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), stack.nodes.len());
    assert!(!rows[0].commits.is_empty());
    assert_eq!(rows[0].commits[0].subject, "");
    assert!(rows[0].unavailable.is_none());
}

#[test]
fn stack_view_keeps_a_row_when_its_checked_out_parent_disappears() {
    let (fixture, stack) = fixture();
    let repository = &fixture.local;
    repository.find_reference(MAIN_REF).unwrap().delete().unwrap();

    let path = repository.workdir().unwrap().to_str().unwrap();
    let rows = read_stack_branch_summaries(path, &stack).unwrap();
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), stack.nodes.len());
    assert_eq!(rows[0].unavailable, Some(StackBranchUnavailable::MissingParent));
    assert!(rows[0].base_oid.is_none());
    assert!(rows[0].parent_tip_oid.is_none());
    assert!(!rows[0].checked_out);
}

#[test]
fn stack_view_keeps_a_row_when_parent_history_is_unrelated() {
    let (fixture, stack) = fixture();
    let repository = &fixture.local;
    let tree = repository
        .find_commit(repository.refname_to_id(MAIN_REF).unwrap())
        .unwrap()
        .tree()
        .unwrap();
    let signature = test_signature();
    let unrelated =
        repository.commit(None, &signature, &signature, "Unrelated parent", &tree, &[]).unwrap();
    repository.find_reference(MAIN_REF).unwrap().set_target(unrelated, "Unrelated parent").unwrap();

    let path = repository.workdir().unwrap().to_str().unwrap();
    let rows = read_stack_branch_summaries(path, &stack).unwrap();
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), stack.nodes.len());
    assert_eq!(rows[0].unavailable, Some(StackBranchUnavailable::NoCommonAncestor));
    assert!(rows[0].base_oid.is_none());
    assert!(!rows[0].checked_out);
}
