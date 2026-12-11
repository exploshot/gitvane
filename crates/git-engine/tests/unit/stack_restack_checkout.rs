#![cfg(all(test, target_os = "macos"))]

use std::os::unix::fs::PermissionsExt;

use git2::{Repository, Signature, WorktreeAddOptions};
use shared_errors::Error;

use super::force_checkout_head_with_step;
use crate::repository::LinkedWorktreeWriteGuard;

const TRACKED_FILE: &str = "tracked.txt";
const ORIGINAL_CONTENT: &str = "committed content\n";
const UPDATED_CONTENT: &str = "updated content\n";
const REPLACEMENT_CONTENT: &str = "replacement content\n";
const LINKED_WORKTREE_NAME: &str = "linked";
const LINKED_BRANCH_NAME: &str = "linked-branch";
const LINKED_BRANCH_REF: &str = "refs/heads/linked-branch";
const COMMIT_MESSAGE: &str = "initial commit";
const TEST_AUTHOR_NAME: &str = "GitVane Test";
const TEST_AUTHOR_EMAIL: &str = "test@example.com";
const FILE_MODE: i32 = 0o100644;
const EXPECTED_REPLACEMENT_ENTRY_COUNT: usize = 1;
const UNWRITABLE_PARENT_MODE: u32 = 0o500;
const REPLACED_DIRECTORY: &str = "replacement";
const OLD_DIRECTORY_FILE: &str = "replacement/old.txt";
const IGNORED_DIRECTORY_FILE: &str = "replacement/ignored.txt";
const IGNORED_EXCLUDE: &str = "replacement/ignored.txt\n";
const IGNORED_CONTENT: &str = "ignored content\n";

fn linked_checkout() -> (tempfile::TempDir, Repository) {
    linked_checkout_at(TRACKED_FILE)
}

fn linked_checkout_at(initial_path: &str) -> (tempfile::TempDir, Repository) {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = Repository::init(root.path().join("main")).expect("main repository");
    let file = main.workdir().expect("main workdir").join(initial_path);
    std::fs::create_dir_all(file.parent().expect("file parent")).expect("tracked directory");
    std::fs::write(&file, ORIGINAL_CONTENT).expect("tracked file");
    let mut index = main.index().expect("index");
    index.add_path(std::path::Path::new(initial_path)).expect("stage file");
    let tree_id = index.write_tree().expect("write tree");
    index.write().expect("write index");
    let tree = main.find_tree(tree_id).expect("tree");
    let author = Signature::now(TEST_AUTHOR_NAME, TEST_AUTHOR_EMAIL).expect("signature");
    let oid =
        main.commit(Some("HEAD"), &author, &author, COMMIT_MESSAGE, &tree, &[]).expect("commit");
    let commit = main.find_commit(oid).expect("commit object");
    let branch = main.branch(LINKED_BRANCH_NAME, &commit, false).expect("branch");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let worktree = main
        .worktree(LINKED_WORKTREE_NAME, &root.path().join(LINKED_WORKTREE_NAME), Some(&options))
        .expect("linked worktree");
    let linked = Repository::open_from_worktree(&worktree).expect("linked repository");
    (root, linked)
}

fn advance_linked_branch(root: &tempfile::TempDir, content: Option<&str>) {
    advance_linked_branch_paths(root, TRACKED_FILE, content.map(|value| (TRACKED_FILE, value)));
}

fn advance_linked_branch_paths(
    root: &tempfile::TempDir,
    removed_path: &str,
    replacement: Option<(&str, &str)>,
) {
    let main = Repository::open(root.path().join("main")).expect("main repository");
    let parent = main
        .find_reference(LINKED_BRANCH_REF)
        .expect("linked branch")
        .peel_to_commit()
        .expect("branch tip");
    let parent_tree = parent.tree().expect("parent tree");
    let mut builder = main.treebuilder(Some(&parent_tree)).expect("tree builder");
    builder.remove(removed_path).expect("remove tracked path");
    if let Some((path, content)) = replacement {
        let blob = main.blob(content.as_bytes()).expect("new blob");
        builder.insert(path, blob, FILE_MODE).expect("replace tracked path");
    }
    let tree = main.find_tree(builder.write().expect("new tree id")).expect("new tree");
    let author = Signature::now(TEST_AUTHOR_NAME, TEST_AUTHOR_EMAIL).expect("signature");
    let oid =
        main.commit(None, &author, &author, COMMIT_MESSAGE, &tree, &[&parent]).expect("new commit");
    main.reference(LINKED_BRANCH_REF, oid, true, COMMIT_MESSAGE).expect("move linked branch");
}

#[test]
fn writable_linked_worktree_refreshes_with_unwritable_parent() {
    let (root, linked) = linked_checkout();
    advance_linked_branch(&root, Some(UPDATED_CONTENT));
    let guard = LinkedWorktreeWriteGuard::new(&linked).expect("guard");
    let original_permissions =
        std::fs::metadata(root.path()).expect("parent metadata").permissions();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(UNWRITABLE_PARENT_MODE))
        .expect("unwritable parent");

    let result = force_checkout_head_with_step(&linked, &guard, || {});
    std::fs::set_permissions(root.path(), original_permissions)
        .expect("restore parent permissions");
    result.expect("checkout");

    assert_eq!(
        std::fs::read_to_string(linked.workdir().expect("workdir").join(TRACKED_FILE))
            .expect("refreshed file"),
        UPDATED_CONTENT
    );
}

#[test]
fn ignored_directory_entry_blocks_replacement_before_tracked_file_removal() {
    let (root, linked) = linked_checkout_at(OLD_DIRECTORY_FILE);
    let workdir = linked.workdir().expect("workdir");
    std::fs::create_dir_all(linked.commondir().join("info")).expect("exclude directory");
    std::fs::write(linked.commondir().join("info/exclude"), IGNORED_EXCLUDE).expect("exclude rule");
    std::fs::write(workdir.join(IGNORED_DIRECTORY_FILE), IGNORED_CONTENT).expect("ignored file");
    advance_linked_branch_paths(
        &root,
        REPLACED_DIRECTORY,
        Some((REPLACED_DIRECTORY, UPDATED_CONTENT)),
    );
    let guard = LinkedWorktreeWriteGuard::new(&linked).expect("guard");

    let error = force_checkout_head_with_step(&linked, &guard, || {})
        .expect_err("ignored directory entry blocks checkout");

    assert!(matches!(error, Error::Validation { .. }));
    assert_eq!(
        std::fs::read_to_string(workdir.join(OLD_DIRECTORY_FILE)).expect("tracked file"),
        ORIGINAL_CONTENT
    );
    assert_eq!(
        std::fs::read_to_string(workdir.join(IGNORED_DIRECTORY_FILE)).expect("ignored file"),
        IGNORED_CONTENT
    );
}

#[test]
fn tracked_directory_replaced_by_file_refreshes() {
    let (root, linked) = linked_checkout_at(OLD_DIRECTORY_FILE);
    advance_linked_branch_paths(
        &root,
        REPLACED_DIRECTORY,
        Some((REPLACED_DIRECTORY, UPDATED_CONTENT)),
    );
    let guard = LinkedWorktreeWriteGuard::new(&linked).expect("guard");

    force_checkout_head_with_step(&linked, &guard, || {}).expect("checkout");

    assert_eq!(
        std::fs::read_to_string(linked.workdir().expect("workdir").join(REPLACED_DIRECTORY))
            .expect("replacement file"),
        UPDATED_CONTENT
    );
}

#[test]
fn clean_linked_checkout_refreshes_through_pinned_directory() {
    let (root, linked) = linked_checkout();
    advance_linked_branch(&root, Some(UPDATED_CONTENT));
    let guard = LinkedWorktreeWriteGuard::new(&linked).expect("guard");

    force_checkout_head_with_step(&linked, &guard, || {}).expect("checkout");

    assert_eq!(
        std::fs::read_to_string(linked.workdir().expect("workdir").join(TRACKED_FILE))
            .expect("refreshed file"),
        UPDATED_CONTENT
    );
    assert!(linked.statuses(None).expect("clean status").is_empty());
    guard.verify().expect("guard still valid");
}

#[test]
fn clean_linked_checkout_removes_tracked_path_missing_from_new_head() {
    let (root, linked) = linked_checkout();
    advance_linked_branch(&root, None);
    let guard = LinkedWorktreeWriteGuard::new(&linked).expect("guard");

    force_checkout_head_with_step(&linked, &guard, || {}).expect("checkout");

    assert!(!linked.workdir().expect("workdir").join(TRACKED_FILE).exists());
    assert!(linked.statuses(None).expect("clean status").is_empty());
}

#[test]
fn worktree_swap_during_checkout_never_writes_replacement() {
    let (root, linked) = linked_checkout();
    let guard = LinkedWorktreeWriteGuard::new(&linked).expect("guard");
    let workdir = linked.workdir().expect("workdir").to_path_buf();
    let displaced = root.path().join("displaced");

    let error = force_checkout_head_with_step(&linked, &guard, || {
        std::fs::rename(&workdir, &displaced).expect("move admitted worktree");
        std::fs::create_dir(&workdir).expect("replacement worktree");
        std::fs::write(workdir.join(TRACKED_FILE), REPLACEMENT_CONTENT)
            .expect("replacement marker");
    })
    .expect_err("replaced worktree must fail");

    assert!(matches!(
        &error,
        Error::RepositoryMetadataChanged { role: "worktree", path } if path == &workdir
    ));
    assert_eq!(
        std::fs::read_to_string(workdir.join(TRACKED_FILE)).expect("replacement marker"),
        REPLACEMENT_CONTENT
    );
    assert_eq!(
        std::fs::read_dir(&workdir).expect("replacement entries").count(),
        EXPECTED_REPLACEMENT_ENTRY_COUNT
    );
}
