#![cfg(unix)]

use std::os::unix::fs::symlink;
use workspace_runtime::lease_gate::missing_worktree_identity;

const ABSENT_WORKTREE: &str = "absent-worktree";
const REAL_ROOT: &str = "real-root";
const LINKED_ROOT: &str = "linked-root";
const ABSENT_PARENT: &str = "absent-parent";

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
