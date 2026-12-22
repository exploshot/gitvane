use crate::common;

use common::{commit_all, write_file};
use git2::Repository;
use shared_types::{DiffFileStats, DiffFileStatus, DiffTarget};
use std::cell::Cell;

const INITIAL_CONTENT: &str = "before\n";
const CHANGED_CONTENT: &str = "after\n";
const VANISHING_FILE: &str = "vanishing.txt";
const SURVIVING_FILE: &str = "surviving.txt";
const OUTSIDE_FILE: &str = "outside.txt";

#[test]
fn summary_identity_changes_when_workdir_content_changes_at_the_same_path() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "same.txt", "base\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("same.txt")).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    write_file(directory.path(), "same.txt", "first\n");
    let path = directory.path().to_str().expect("UTF-8 path");
    let before =
        git_engine::list_diff_files(path, &DiffTarget::WorkdirToIndex).expect("first list");
    assert_eq!(before.len(), 1);
    write_file(directory.path(), "same.txt", "second\n");
    let after =
        git_engine::list_diff_files(path, &DiffTarget::WorkdirToIndex).expect("second list");
    assert_eq!(after.len(), 1);
    assert_eq!(before[0].new_path, after[0].new_path);
    assert!(before[0].identity.is_some());
    assert!(after[0].identity.is_some());
    assert_ne!(before[0].identity, after[0].identity);
}

#[test]
fn file_replaced_by_outside_symlink_after_diff_creation_does_not_reject_other_changed_files() {
    let directory = tempfile::tempdir().expect("temporary repository directory");
    let outside = tempfile::tempdir().expect("temporary outside directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        write_file(directory.path(), path, INITIAL_CONTENT);
    }
    let mut index = repo.index().expect("index");
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        index.add_path(std::path::Path::new(path)).expect("stage original file");
    }
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        write_file(directory.path(), path, CHANGED_CONTENT);
    }
    let outside_file = outside.path().join(OUTSIDE_FILE);
    std::fs::write(&outside_file, CHANGED_CONTENT).expect("outside file");

    let repo_path = directory.path().to_str().expect("UTF-8 repository path");
    let before = git_engine::list_diff_files(repo_path, &DiffTarget::WorkdirToIndex)
        .expect("list files before replacement");
    assert_eq!(before.len(), 2);
    let checkpoints = Cell::new(0usize);
    let files = git_engine::list_diff_files_filtered_with_checkpoint(
        repo_path,
        &DiffTarget::WorkdirToIndex,
        false,
        &|| {
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 1 {
                let replaced = directory.path().join(VANISHING_FILE);
                std::fs::remove_file(&replaced).expect("remove changed file");
                std::os::unix::fs::symlink(&outside_file, &replaced)
                    .expect("replace file with outside symlink");
            }
            Ok(())
        },
    )
    .expect("list both changed files after replacement");
    assert_eq!(files.len(), 2);
    let replaced_before = before
        .iter()
        .find(|file| file.new_path.as_deref() == Some(VANISHING_FILE))
        .expect("changed file before replacement");
    let replaced_after = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some(VANISHING_FILE))
        .expect("changed file after replacement");
    assert!(replaced_after.identity.is_some());
    assert_ne!(replaced_before.identity, replaced_after.identity);
    assert!(files
        .iter()
        .any(|file| file.new_path.as_deref() == Some(SURVIVING_FILE) && file.identity.is_some()));
    assert_eq!(checkpoints.get(), files.len() + 1);
}

#[test]
fn lazy_staged_and_historical_files_preserve_binary_deletion_and_context() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "deleted.txt", "original\n");
    write_file(directory.path(), "text.txt", "before\n");
    let mut initial_index = repo.index().expect("initial index");
    initial_index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("stage initial files");
    initial_index.write().expect("write initial index");
    let initial = commit_all(&repo, "initial", None);
    std::fs::remove_file(directory.path().join("deleted.txt")).expect("remove tracked file");
    write_file(directory.path(), "text.txt", "after\n");
    std::fs::write(directory.path().join("binary.dat"), b"\0binary\xff").expect("binary file");
    let mut index = repo.index().expect("index");
    index.remove_path(std::path::Path::new("deleted.txt")).expect("stage deletion");
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("stage changes");
    index.write().expect("write index");
    let path = directory.path().to_str().expect("UTF-8 path");
    let staged = git_engine::list_diff_files(path, &DiffTarget::IndexToHead).expect("staged list");
    assert_eq!(staged.len(), 3);
    let counts = git_engine::get_diff_file_stats(
        path,
        &DiffTarget::IndexToHead,
        &["binary.dat".into(), "deleted.txt".into(), "text.txt".into(), "missing.txt".into()],
    )
    .expect("mixed count batch");
    assert_eq!(counts.len(), 4);
    assert!(matches!(
        counts[0],
        DiffFileStats::Ready { additions: 0, deletions: 0, binary: true, .. }
    ));
    assert!(matches!(
        counts[1],
        DiffFileStats::Ready { additions: 0, deletions: 1, binary: false, .. }
    ));
    assert!(matches!(
        counts[2],
        DiffFileStats::Ready { additions: 1, deletions: 1, binary: false, .. }
    ));
    assert!(matches!(counts[3], DiffFileStats::Unavailable { .. }));
    let binary = git_engine::get_diff_file(path, &DiffTarget::IndexToHead, "binary.dat")
        .expect("binary body");
    assert!(binary.binary);
    assert!(binary.hunks.is_empty());
    let deleted = git_engine::get_diff_file(path, &DiffTarget::IndexToHead, "deleted.txt")
        .expect("deleted body");
    assert_eq!(deleted.status, DiffFileStatus::Deleted);
    assert!(!deleted.hunks.is_empty());
    let next = commit_all(&repo, "next", Some(initial));
    let historical =
        DiffTarget::TreeToTree { old_sha: initial.to_string(), new_sha: next.to_string() };
    assert_eq!(git_engine::list_diff_files(path, &historical).expect("historical list").len(), 3);
    let text = git_engine::get_diff_file(path, &historical, "text.txt").expect("historical body");
    assert_eq!(text.new_path.as_deref(), Some("text.txt"));
    assert!(text.context.is_some());
    assert!(!text.hunks.is_empty());
    assert!(text.hunks.iter().all(|hunk| hunk.selection.is_none()));
}

#[test]
fn whole_range_stats_stop_before_loading_a_blob_over_the_byte_budget() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let signature = git2::Signature::now("Test", "test@example.invalid").unwrap();
    let empty_tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let old = repo.commit(Some("HEAD"), &signature, &signature, "old", &empty_tree, &[]).unwrap();
    let body = vec![b'x'; git_engine::MAX_REVIEW_DIFF_PATCH_BYTES + 1];
    let blob = repo.blob(&body).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("large.txt", blob, 0o100644).unwrap();
    let new_tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let parent = repo.find_commit(old).unwrap();
    let new =
        repo.commit(Some("HEAD"), &signature, &signature, "new", &new_tree, &[&parent]).unwrap();
    let expected =
        repo.diff_tree_to_tree(Some(&empty_tree), Some(&new_tree), None).unwrap().deltas().len();
    assert_eq!(expected, 1);
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let stats =
        git_engine::get_diff_file_stats(directory.path().to_str().unwrap(), &target, &[]).unwrap();
    assert!(matches!(stats.as_slice(), [DiffFileStats::Truncated { shown: 0, total: 1 }]));
}
