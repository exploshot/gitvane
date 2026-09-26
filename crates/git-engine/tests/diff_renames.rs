use std::path::Path;

use git2::{Oid, Repository, Signature};
use shared_types::{DiffFileStatus, DiffLineOrigin, DiffTarget};

const OLD_PATH: &str = "a.txt";
const NEW_PATH: &str = "a_renamed.txt";
const ORIGINAL: &str = "line1\nline2\nline3\nextra line\n";
const EDITED: &str = "line1\nline2\nline3\nextra line\nfeature line\n";
const EXPECTED_RENAME_FILES: usize = 1;
const EXPECTED_UNDETECTED_FILES: usize = 2;
const EXPECTED_ADDITIONS: usize = 1;

fn stage(repo: &Repository, path: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

fn commit(repo: &Repository, parent: Option<Oid>) -> Oid {
    let mut index = repo.index().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Diff rename test", "rename@example.invalid").unwrap();
    let parent_commit = parent.map(|oid| repo.find_commit(oid).unwrap());
    let parents: Vec<_> = parent_commit.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parents).unwrap()
}

fn rename(repo: &Repository, path: &Path) {
    std::fs::rename(path.join(OLD_PATH), path.join(NEW_PATH)).unwrap();
    std::fs::write(path.join(NEW_PATH), EDITED).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(OLD_PATH)).unwrap();
    index.add_path(Path::new(NEW_PATH)).unwrap();
    index.write().unwrap();
}

fn rename_without_edit(repo: &Repository, path: &Path) {
    std::fs::rename(path.join(OLD_PATH), path.join(NEW_PATH)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(OLD_PATH)).unwrap();
    index.add_path(Path::new(NEW_PATH)).unwrap();
    index.write().unwrap();
}

fn assert_rename(files: &[shared_types::DiffFile]) {
    assert_eq!(files.len(), EXPECTED_RENAME_FILES);
    let file = &files[0];
    assert_eq!(file.status, DiffFileStatus::Renamed);
    assert_eq!(file.old_path.as_deref(), Some(OLD_PATH));
    assert_eq!(file.new_path.as_deref(), Some(NEW_PATH));
    let lines: Vec<_> = file.hunks.iter().flat_map(|hunk| &hunk.lines).collect();
    assert!(lines.len() >= EXPECTED_ADDITIONS);
    assert_eq!(
        lines.iter().filter(|line| line.origin == DiffLineOrigin::Addition).count(),
        EXPECTED_ADDITIONS
    );
    assert_eq!(lines.iter().filter(|line| line.origin == DiffLineOrigin::Deletion).count(), 0);
}

#[test]
fn range_rename_flows_through_full_list_and_stats() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let new = commit(&repo, Some(old));
    let path = temp.path().to_str().unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };

    let files = git_engine::get_diff(path, &target).unwrap();
    assert_rename(&files);
    let listed = git_engine::list_diff_files(path, &target).unwrap();
    assert_eq!(listed.len(), EXPECTED_RENAME_FILES);
    assert_eq!(listed[0].status, DiffFileStatus::Renamed);
    assert_eq!(listed[0].old_path.as_deref(), Some(OLD_PATH));
    assert_eq!(listed[0].new_path.as_deref(), Some(NEW_PATH));
    let stats = git_engine::get_diff_file_stats(path, &target, &[], true).unwrap();
    assert_eq!(stats.len(), EXPECTED_RENAME_FILES);
    assert!(matches!(
        stats[0],
        shared_types::DiffFileStats::Ready { additions: 1, deletions: 0, .. }
    ));
}

#[test]
fn pure_range_rename_has_no_content_hunks() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename_without_edit(&repo, temp.path());
    let new = commit(&repo, Some(old));
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let files = git_engine::get_diff(temp.path().to_str().unwrap(), &target).unwrap();

    assert_eq!(files.len(), EXPECTED_RENAME_FILES);
    assert_eq!(files[0].status, DiffFileStatus::Renamed);
    assert_eq!(files[0].old_path.as_deref(), Some(OLD_PATH));
    assert_eq!(files[0].new_path.as_deref(), Some(NEW_PATH));
    assert!(files[0].hunks.is_empty());
}

#[test]
fn staged_and_workdir_rename_use_the_same_detection() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let path = temp.path().to_str().unwrap();

    assert_rename(&git_engine::get_diff(path, &DiffTarget::IndexToHead).unwrap());
    assert_rename(
        &git_engine::get_diff(path, &DiffTarget::TreeToWorkdir { sha: old.to_string() }).unwrap(),
    );
}

#[test]
fn rename_detection_honors_diff_renames_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let new = commit(&repo, Some(old));
    repo.config().unwrap().set_bool("diff.renames", false).unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let files = git_engine::get_diff(temp.path().to_str().unwrap(), &target).unwrap();

    assert_eq!(files.len(), EXPECTED_UNDETECTED_FILES);
    assert_eq!(files.iter().filter(|file| file.status == DiffFileStatus::Added).count(), 1);
    assert_eq!(files.iter().filter(|file| file.status == DiffFileStatus::Deleted).count(), 1);
}
