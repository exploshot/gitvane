use std::path::Path;

use git2::Repository;

const FILE: &str = "tracked.txt";
const BASE: &str = "one\ntwo\nthree\n";
const EDITED: &str = "one\nchanged\nthree\n";
const RENAMED: &str = "renamed.txt";
const RANGE_GAP: &str = "unchanged\nunchanged\nunchanged\nunchanged\nunchanged\nunchanged\nunchanged\nunchanged\nunchanged\nunchanged\n";
const INSERTED: &str = "new\none\ntwo\nthree\n";

fn stage(repo: &Repository, path: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

#[test]
fn committed_and_uncommitted_lines_are_unioned_in_base_coordinates() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    crate::common::write_file(directory.path(), FILE, BASE);
    stage(&repo, FILE);
    let base = crate::common::commit_all(&repo, "base", None);
    crate::common::write_file(directory.path(), FILE, EDITED);
    stage(&repo, FILE);
    crate::common::commit_all(&repo, "commit", Some(base));
    crate::common::write_file(directory.path(), "untracked.txt", "new\n");
    let result =
        git_engine::changed_ranges(directory.path().to_str().unwrap(), &base.to_string()).unwrap();
    assert!(!result.files.is_empty());
    assert_eq!(result.files.len(), 2);
    let tracked = result.files.iter().find(|file| file.path == FILE).unwrap();
    assert!(!tracked.ranges.is_empty());
    assert_eq!(tracked.ranges[0].start, 2);
    assert_eq!(tracked.ranges[0].end, 3);
    assert!(result.files.iter().any(|file| file.path == "untracked.txt"));
}

#[test]
fn ranges_exclude_context_and_anchor_pure_insertions() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    crate::common::write_file(directory.path(), FILE, BASE);
    stage(&repo, FILE);
    crate::common::commit_all(&repo, "base", None);
    crate::common::write_file(directory.path(), FILE, EDITED);
    let edited = git_engine::changed_ranges(directory.path().to_str().unwrap(), "HEAD").unwrap();
    assert_eq!(edited.files.len(), 1);
    assert_eq!(edited.files[0].ranges.len(), 2);
    assert_eq!((edited.files[0].ranges[0].start, edited.files[0].ranges[0].end), (2, 3));
    assert_eq!((edited.files[0].ranges[1].start, edited.files[0].ranges[1].end), (2, 2));
    crate::common::write_file(directory.path(), FILE, INSERTED);
    let inserted = git_engine::changed_ranges(directory.path().to_str().unwrap(), "HEAD").unwrap();
    assert_eq!(inserted.files.len(), 1);
    assert_eq!(inserted.files[0].ranges.len(), 1);
    assert_eq!((inserted.files[0].ranges[0].start, inserted.files[0].ranges[0].end), (0, 0));
}

#[test]
fn file_bound_sets_a_typed_truncation_marker() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    crate::common::write_file(directory.path(), FILE, BASE);
    stage(&repo, FILE);
    crate::common::commit_all(&repo, "base", None);
    for index in 0..=git_engine::MAX_OVERLAP_FILES {
        crate::common::write_file(directory.path(), &format!("added-{index}.txt"), "new\n");
    }
    let result = git_engine::changed_ranges(directory.path().to_str().unwrap(), "HEAD").unwrap();
    assert!(!result.files.is_empty());
    assert_eq!(result.files.len(), git_engine::MAX_OVERLAP_FILES);
    assert!(result.files_truncated);
}

#[test]
fn deleted_and_binary_files_cover_the_whole_file() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    crate::common::write_file(directory.path(), FILE, BASE);
    std::fs::write(directory.path().join("binary.dat"), b"original\0bytes").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    index.add_path(Path::new("binary.dat")).unwrap();
    index.write().unwrap();
    crate::common::commit_all(&repo, "base", None);
    std::fs::remove_file(directory.path().join(FILE)).unwrap();
    std::fs::write(directory.path().join("binary.dat"), b"changed\0bytes").unwrap();
    let result = git_engine::changed_ranges(directory.path().to_str().unwrap(), "HEAD").unwrap();
    assert_eq!(result.files.len(), 2);
    assert!(result.files.iter().all(|file| file.whole_file));
}

#[test]
fn rename_covers_both_old_and_new_paths() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    crate::common::write_file(directory.path(), FILE, BASE);
    stage(&repo, FILE);
    crate::common::commit_all(&repo, "base", None);
    std::fs::rename(directory.path().join(FILE), directory.path().join(RENAMED)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(FILE)).unwrap();
    index.add_path(Path::new(RENAMED)).unwrap();
    index.write().unwrap();
    let result = git_engine::changed_ranges(directory.path().to_str().unwrap(), "HEAD").unwrap();
    assert_eq!(result.files.len(), 2);
    assert!(result.files.iter().any(|file| file.path == FILE && file.whole_file));
    assert!(result.files.iter().any(|file| file.path == RENAMED && file.whole_file));
}

#[test]
fn range_limit_marks_truncation_during_hunk_traversal() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let mut base = String::new();
    let mut edited = String::new();
    for _ in 0..=git_engine::MAX_OVERLAP_RANGES_PER_FILE {
        base.push_str("before\n");
        edited.push_str("after\n");
        base.push_str(RANGE_GAP);
        edited.push_str(RANGE_GAP);
    }
    crate::common::write_file(directory.path(), FILE, &base);
    stage(&repo, FILE);
    crate::common::commit_all(&repo, "base", None);
    crate::common::write_file(directory.path(), FILE, &edited);
    let result = git_engine::changed_ranges(directory.path().to_str().unwrap(), "HEAD").unwrap();
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].ranges.len(), git_engine::MAX_OVERLAP_RANGES_PER_FILE);
    assert!(result.files[0].ranges_truncated);
}
