use super::{
    across_filesystem_enabled, observed_ref_target, repository_directories,
    subprocess_git_directory, with_repository_binding,
};
use shared_errors::Error;

const DIRECT_REF: &str = "refs/heads/direct";
const SYMBOLIC_REF: &str = "refs/heads/symbolic";
const MISSING_REF: &str = "refs/heads/missing";
const OPERATION: &str = "test_observe_ref";
const EXPECTED_BOUND_WORKTREE_COUNT: usize = 2;

#[test]
fn discovery_across_filesystem_accepts_git_boolean_values() {
    for value in ["1", "true", "yes", "on", "TRUE", "Yes", "ON"] {
        assert!(across_filesystem_enabled(value), "{value}");
    }
    for value in ["0", "false", "no", "off", "unknown"] {
        assert!(!across_filesystem_enabled(value), "{value}");
    }
}

#[test]
fn observed_ref_target_preserves_direct_symbolic_missing_and_error_results() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let oid = repository.blob(b"target").expect("blob");
    repository.reference(DIRECT_REF, oid, false, "test").expect("direct reference");
    repository
        .reference_symbolic(SYMBOLIC_REF, DIRECT_REF, false, "test")
        .expect("symbolic reference");

    assert_eq!(
        observed_ref_target(&repository, DIRECT_REF, OPERATION).expect("direct"),
        Some(oid.to_string())
    );
    assert_eq!(observed_ref_target(&repository, SYMBOLIC_REF, OPERATION).expect("symbolic"), None);
    assert_eq!(observed_ref_target(&repository, MISSING_REF, OPERATION).expect("missing"), None);
    let error =
        observed_ref_target(&repository, "invalid ref", OPERATION).expect_err("invalid reference");
    assert!(matches!(error, Error::Git { operation, .. } if operation == OPERATION));
}

#[cfg(unix)]
#[test]
fn bound_subprocess_refuses_replaced_git_directory_at_same_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let old_gitdir = root.path().join("old.git");
    std::fs::rename(checkout.join(".git"), &old_gitdir).expect("move admitted gitdir");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).expect("replacement repository");
    std::fs::rename(replacement.join(".git"), checkout.join(".git"))
        .expect("replace gitdir at same path");
    assert_eq!(admitted.gitdir(), checkout.join(".git").canonicalize().unwrap());
    let result =
        with_repository_binding(&checkout, &admitted, || subprocess_git_directory(&original));
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn bound_repository_refuses_resolved_path_mismatch() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let displaced = root.path().join("displaced");
    let foreign = root.path().join("foreign");
    git2::Repository::init(&foreign).expect("foreign repository");
    std::fs::rename(&checkout, &displaced).expect("move admitted checkout");
    std::os::unix::fs::symlink(&foreign, &checkout).expect("swap checkout path");
    let result = with_repository_binding(&checkout, &admitted, || {
        super::open_repository(checkout.to_str().expect("checkout path"))
    });
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn bound_repository_admits_registered_linked_worktree() {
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
    let admitted = repository_directories(&repository).expect("admitted metadata");
    let opened = with_repository_binding(&checkout, &admitted, || {
        super::open_admitted_linked_worktree(&linked, OPERATION)
    })
    .expect("registered worktree");
    assert_eq!(opened.workdir(), Some(linked.as_path()));
    let linked_handle = repository.find_worktree("linked").expect("linked handle");
    let reopened = with_repository_binding(&checkout, &admitted, || {
        super::open_repository_from_worktree(&linked_handle, OPERATION)
    })
    .expect("registered worktree handle");
    assert_eq!(reopened.workdir(), Some(linked.as_path()));
    let listed = with_repository_binding(&checkout, &admitted, || {
        crate::worktrees::list_worktrees(checkout.to_str().expect("checkout path"))
    })
    .expect("bound worktree listing");
    assert_eq!(listed.len(), EXPECTED_BOUND_WORKTREE_COUNT);
    assert!(listed.iter().all(|record| record.unavailable_reason.is_none()));
    let state = with_repository_binding(&checkout, &admitted, || {
        crate::worktrees::get_worktree_state(
            checkout.to_str().expect("checkout path"),
            linked.to_str().expect("linked path"),
        )
    })
    .expect("bound linked worktree state");
    assert!(state.worktree.unavailable_reason.is_none());
    let linked_repo = git2::Repository::open(&linked).expect("linked repository");
    let linked_metadata = repository_directories(&linked_repo).expect("linked metadata");
    let listed_from_linked = with_repository_binding(&linked, &linked_metadata, || {
        crate::worktrees::list_worktrees(linked.to_str().expect("linked path"))
    })
    .expect("bound listing from linked worktree");
    assert_eq!(listed_from_linked.len(), EXPECTED_BOUND_WORKTREE_COUNT);
    assert!(listed_from_linked.iter().all(|record| record.unavailable_reason.is_none()));
    let main_state = with_repository_binding(&linked, &linked_metadata, || {
        crate::worktrees::get_worktree_state(
            linked.to_str().expect("linked path"),
            checkout.to_str().expect("checkout path"),
        )
    })
    .expect("bound main worktree state");
    assert!(main_state.worktree.unavailable_reason.is_none());
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&linked, &alias).expect("worktree alias");
    let mismatch = with_repository_binding(&checkout, &admitted, || {
        super::open_admitted_linked_worktree(&alias, OPERATION)
    });
    assert!(matches!(mismatch, Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn bound_repository_open_admits_registered_checkouts_and_refuses_other_paths() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = root.path().join("main");
    let repository = git2::Repository::init(&main).expect("main repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let linked = root.path().join("linked");
    repository.worktree("linked", &linked, None).expect("linked worktree");
    let main_metadata = repository_directories(&repository).expect("main metadata");
    let linked_repository = git2::Repository::open(&linked).expect("linked repository");
    let linked_metadata = repository_directories(&linked_repository).expect("linked metadata");

    let opened_linked = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(linked.to_str().expect("linked path"))
    })
    .expect("registered linked checkout");
    assert_eq!(opened_linked.workdir(), Some(linked.as_path()));
    let opened_main = with_repository_binding(&linked, &linked_metadata, || {
        super::open_repository(main.to_str().expect("main path"))
    })
    .expect("registered main checkout");
    assert_eq!(opened_main.workdir(), Some(main.as_path()));

    let alias = root.path().join("linked-alias");
    std::os::unix::fs::symlink(&linked, &alias).expect("linked alias");
    let alias_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(alias.to_str().expect("alias path"))
    });
    assert!(matches!(alias_result, Err(Error::Validation { .. })));

    let main_alias = root.path().join("main-alias");
    std::os::unix::fs::symlink(&main, &main_alias).expect("main alias");
    let main_alias_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(main_alias.to_str().expect("main alias path"))
    });
    assert!(matches!(main_alias_result, Err(Error::Validation { .. })));

    let foreign = root.path().join("foreign");
    git2::Repository::init(&foreign).expect("foreign repository");
    let foreign_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(foreign.to_str().expect("foreign path"))
    });
    assert!(matches!(foreign_result, Err(Error::Validation { .. })));
}
