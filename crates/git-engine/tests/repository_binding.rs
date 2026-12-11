#![cfg(unix)]

use git_engine::{
    get_worktree_state, list_worktrees, repository_identity, repository_metadata,
    with_repository_binding,
};
use shared_errors::Error;

const EXPECTED_BOUND_WORKTREE_COUNT: usize = 2;
const CORRUPT_INDEX_BYTE_COUNT: usize = 64;
const CORRUPT_INDEX_BYTE: u8 = 0xab;

#[test]
fn bound_repository_refuses_replaced_git_directory_at_same_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("original repository");
    let admitted =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");
    let old_gitdir = root.path().join("old.git");
    std::fs::rename(checkout.join(".git"), &old_gitdir).expect("move admitted gitdir");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).expect("replacement repository");
    std::fs::rename(replacement.join(".git"), checkout.join(".git"))
        .expect("replace gitdir at same path");

    let result = with_repository_binding(&checkout, &admitted, || {
        repository_identity(checkout.to_str().expect("checkout path"))
    });

    assert!(matches!(
        result,
        Err(Error::RepositoryMetadataChanged { role: "common directory", path })
            if path == checkout.join(".git")
    ));
}

#[test]
fn cached_read_repository_reopens_after_replacement_at_same_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("original repository");
    let path = checkout.to_str().expect("checkout path");
    let admitted = repository_metadata(path).expect("original metadata");
    with_repository_binding(&checkout, &admitted, || git_engine::get_repository_status(path))
        .expect("cached original status");

    std::fs::rename(checkout.join(".git"), root.path().join("old.git"))
        .expect("move original gitdir");
    let replacement = root.path().join("replacement");
    let new_repository = git2::Repository::init(&replacement).expect("replacement repository");
    let tree_id = new_repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = new_repository.find_tree(tree_id).expect("tree lookup");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let head = new_repository
        .commit(Some("HEAD"), &signature, &signature, "replacement", &tree, &[])
        .expect("replacement commit");
    std::fs::rename(replacement.join(".git"), checkout.join(".git"))
        .expect("replace gitdir at same path");

    let admitted = repository_metadata(path).expect("replacement metadata");
    let status =
        with_repository_binding(&checkout, &admitted, || git_engine::get_repository_status(path))
            .expect("reopened replacement status");
    assert_eq!(status.head_sha, Some(head.to_string()));
}

#[test]
fn cached_read_repository_reports_unavailable_after_gitdir_disappears() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("repository");
    let path = checkout.to_str().expect("checkout path");
    let admitted = repository_metadata(path).expect("repository metadata");
    with_repository_binding(&checkout, &admitted, || git_engine::get_repository_status(path))
        .expect("cached status");
    std::fs::rename(checkout.join(".git"), root.path().join("removed.git")).expect("remove gitdir");
    let result =
        with_repository_binding(&checkout, &admitted, || git_engine::get_repository_status(path));
    assert!(matches!(
        result,
        Err(Error::RepositoryNotFound { .. } | Error::RepositoryPathUnavailable { .. })
    ));
}

#[test]
fn bound_repository_refuses_resolved_path_mismatch() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("original repository");
    let admitted =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");
    let displaced = root.path().join("displaced");
    let foreign = root.path().join("foreign");
    git2::Repository::init(&foreign).expect("foreign repository");
    std::fs::rename(&checkout, &displaced).expect("move admitted checkout");
    std::os::unix::fs::symlink(&foreign, &checkout).expect("swap checkout path");

    let result = with_repository_binding(&checkout, &admitted, || {
        repository_identity(checkout.to_str().expect("checkout path"))
    });

    assert!(matches!(
        result,
        Err(Error::RepositoryMetadataChanged { role: "worktree", path }) if path == checkout
    ));
}

#[test]
fn bound_repository_admits_registered_linked_worktree_and_refuses_alias() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let commit = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("commit");
    let commit = repository.find_commit(commit).expect("commit lookup");
    let branch = repository.branch("linked", &commit, false).expect("branch");
    let linked = root.path().join("linked");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repository.worktree("linked", &linked, Some(&options)).expect("linked worktree");
    let admitted =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");

    let listed = with_repository_binding(&checkout, &admitted, || {
        list_worktrees(checkout.to_str().expect("checkout path"))
    })
    .expect("bound worktree listing");
    assert_eq!(listed.len(), EXPECTED_BOUND_WORKTREE_COUNT);
    assert!(listed.iter().all(|record| record.unavailable_reason.is_none()));
    let state = with_repository_binding(&checkout, &admitted, || {
        get_worktree_state(
            checkout.to_str().expect("checkout path"),
            linked.to_str().expect("linked path"),
        )
    })
    .expect("bound linked worktree state");
    assert!(state.worktree.unavailable_reason.is_none());
    let linked_metadata =
        repository_metadata(linked.to_str().expect("linked path")).expect("linked metadata");
    let main_identity = with_repository_binding(&linked, &linked_metadata, || {
        repository_identity(checkout.to_str().expect("checkout path"))
    })
    .expect("bound main worktree");
    assert_eq!(main_identity.as_path(), admitted.common());

    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&linked, &alias).expect("worktree alias");
    let mismatch = with_repository_binding(&checkout, &admitted, || {
        repository_identity(alias.to_str().expect("alias path"))
    });
    assert!(matches!(
        mismatch,
        Err(Error::RepositoryMetadataChanged { role: "worktree", path }) if path == alias
    ));
}

#[test]
fn cached_read_repository_surfaces_a_corrupted_index_written_out_of_band() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    repository.index().expect("index").write().expect("index file");
    let path = checkout.to_str().expect("checkout path");
    let admitted = repository_metadata(path).expect("repository metadata");
    with_repository_binding(&checkout, &admitted, || git_engine::get_repository_status(path))
        .expect("cached status");

    std::fs::write(
        checkout.join(".git").join("index"),
        [CORRUPT_INDEX_BYTE; CORRUPT_INDEX_BYTE_COUNT],
    )
    .expect("corrupt index");
    let result =
        with_repository_binding(&checkout, &admitted, || git_engine::get_repository_status(path));
    assert!(matches!(result, Err(Error::Git { .. })));
}
