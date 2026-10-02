#![cfg(unix)]

use git_engine::create_local_check_worktree;
use git2::{Repository, Signature};

const AUTHOR: &str = "GitVane";
const EMAIL: &str = "checks@gitvane.invalid";
const MESSAGE: &str = "fixture";

#[test]
fn local_check_worktree_detaches_at_requested_head_and_removes_temporary_branch() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    let tree_oid = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_oid).expect("tree");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let head_oid = repository
        .commit(Some("HEAD"), &signature, &signature, MESSAGE, &tree, &[])
        .expect("fixture commit");
    let path = directory.path().to_str().expect("fixture path");

    let worktree = create_local_check_worktree(path, &head_oid.to_string()).expect("worktree");
    let isolated = Repository::open(worktree.path()).expect("isolated repository");
    assert!(isolated.head_detached().expect("head state"));
    assert_eq!(isolated.head().expect("head").target(), Some(head_oid));

    let references = repository
        .references()
        .expect("list references")
        .map(|reference| reference.expect("reference").name().expect("reference name").to_owned())
        .collect::<Vec<_>>();
    assert!(!references.is_empty(), "source reference population");
    let temporary_references = references
        .iter()
        .filter(|name| name.starts_with("refs/heads/gitvane/") || name.starts_with("refs/gitvane/"))
        .collect::<Vec<_>>();
    assert_eq!(temporary_references.len(), 0, "temporary reference population");

    drop(isolated);
    let worktree_path = worktree.path().to_path_buf();
    let common_repository_path = worktree.common_repository_path().to_path_buf();
    worktree.remove().expect("remove worktree");
    assert!(!worktree_path.exists(), "worktree directory remains");
    let common_repository = Repository::open(common_repository_path).expect("common repository");
    assert_eq!(common_repository.worktrees().expect("list worktrees").len(), 0);
}
