use super::{
    across_filesystem_enabled, observed_ref_target, repository_directories,
    subprocess_git_directory, with_repository_binding,
};
use shared_errors::Error;

const DIRECT_REF: &str = "refs/heads/direct";
const SYMBOLIC_REF: &str = "refs/heads/symbolic";
const MISSING_REF: &str = "refs/heads/missing";
const OPERATION: &str = "test_observe_ref";
#[cfg(unix)]
const OBJECT_SWAP_FILE: &str = "object-swap.txt";
#[cfg(unix)]
const OBJECT_SWAP_ORIGINAL: &[u8] = b"original content\n";
#[cfg(unix)]
const OBJECT_SWAP_REPLACEMENT: &[u8] = b"replacement content\n";
#[cfg(unix)]
const OBJECT_ID_DIRECTORY_HEX_LENGTH: usize = 2;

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
}

#[cfg(unix)]
#[test]
fn pinned_object_database_ignores_replaced_objects_directory_during_blob_write() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    std::fs::write(checkout.join(OBJECT_SWAP_FILE), OBJECT_SWAP_ORIGINAL).expect("fixture file");
    let mut index = repository.index().expect("index");
    index.add_path(std::path::Path::new(OBJECT_SWAP_FILE)).expect("stage fixture");
    index.write().expect("write fixture index");

    let guard = super::LinkedWorktreeWriteGuard::new(&repository).expect("guard");
    guard.attach_object_database(&repository).expect("pin object database");
    guard.attach_index(&repository).expect("pin index");
    let mut index = repository.index().expect("pinned index");
    let entry =
        index.get_path(std::path::Path::new(OBJECT_SWAP_FILE), 0).expect("staged fixture entry");
    guard.verify().expect("identity before swap");

    let objects = repository.commondir().join(super::OBJECTS_DIRECTORY_NAME);
    let admitted = root.path().join("admitted-objects");
    std::fs::rename(&objects, &admitted).expect("move admitted object database");
    std::fs::create_dir(&objects).expect("replacement object database");
    index
        .add_frombuffer(&entry, OBJECT_SWAP_REPLACEMENT)
        .expect("write through pinned object database");

    let staged =
        index.get_path(std::path::Path::new(OBJECT_SWAP_FILE), 0).expect("replacement index entry");
    let oid = staged.id.to_string();
    let suffix = oid.split_at(OBJECT_ID_DIRECTORY_HEX_LENGTH);
    assert!(admitted.join(suffix.0).join(suffix.1).is_file());
    assert!(!objects.join(suffix.0).join(suffix.1).exists());
    assert!(matches!(guard.verify(), Err(Error::Validation { .. })));
}
