#![cfg(unix)]
use shared_errors::Error;
use std::os::unix::fs::symlink;
use std::path::Path;
use workspace_runtime::lease_gate::missing_worktree_identity;

const ABSENT_WORKTREE: &str = "absent-worktree";
const REAL_ROOT: &str = "real-root";
const LINKED_ROOT: &str = "linked-root";
const ABSENT_PARENT: &str = "absent-parent";
const LOOP_LINK: &str = "loop-link";
const FILE_PARENT: &str = "file-parent";
const BENEATH_FILE: &str = "beneath-file";
const FILE_CONTENT: &str = "file";
const FILESYSTEM_ROOT: &str = "/";

#[test]
fn symlinked_root_resolves_to_the_canonical_parent() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join(REAL_ROOT);
    std::fs::create_dir(&real).unwrap();
    let linked = temp.path().join(LINKED_ROOT);
    symlink(&real, &linked).unwrap();
    let via_link = linked.join(ABSENT_WORKTREE);
    let canonical = real.canonicalize().unwrap().join(ABSENT_WORKTREE);
    assert_ne!(via_link, canonical);
    assert!(!via_link.exists());
    let identity = missing_worktree_identity(&via_link).unwrap();
    assert_eq!(identity, canonical);
    assert_eq!(identity, missing_worktree_identity(&canonical).unwrap());
}

#[test]
fn absent_parent_resolves_through_the_canonical_ancestor() {
    let temp = tempfile::tempdir().unwrap();
    let recorded = temp.path().join(ABSENT_PARENT).join(ABSENT_WORKTREE);
    assert!(!recorded.parent().unwrap().exists());
    let expected = temp.path().canonicalize().unwrap().join(ABSENT_PARENT).join(ABSENT_WORKTREE);
    assert_eq!(missing_worktree_identity(&recorded).unwrap(), expected);
}

#[test]
fn other_canonicalization_errors_are_unavailable_state() {
    let temp = tempfile::tempdir().unwrap();
    let looped = temp.path().join(LOOP_LINK);
    symlink(&looped, &looped).unwrap();
    let file_parent = temp.path().join(FILE_PARENT);
    std::fs::write(&file_parent, FILE_CONTENT).unwrap();
    let failing =
        [looped.join(ABSENT_WORKTREE), file_parent.join(BENEATH_FILE).join(ABSENT_WORKTREE)];
    assert!(failing.iter().all(|path| path.parent().unwrap().canonicalize().is_err()));
    for path in &failing {
        assert!(matches!(
            missing_worktree_identity(path),
            Err(Error::RepositoryLeaseStateUnavailable)
        ));
    }
}

#[test]
fn path_without_parent_or_name_is_returned_unchanged() {
    let root = Path::new(FILESYSTEM_ROOT);
    assert_eq!(missing_worktree_identity(root).unwrap(), root);
}
