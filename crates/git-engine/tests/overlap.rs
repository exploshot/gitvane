use std::path::Path;

use git2::Repository;

const FILE: &str = "tracked.txt";
const BASE: &str = "one\ntwo\nthree\n";
const EDITED: &str = "one\nchanged\nthree\n";

fn stage(repo: &Repository, path: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

#[test]
fn committed_and_uncommitted_lines_are_unioned_in_new_file_coordinates() {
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
