#![cfg(unix)]

pub mod common;

use std::cell::Cell;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::Path;

use common::{commit_all, write_file};
use git2::Repository;
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffTarget};

const FILE_PATH: &str = "nested/deep/tracked.txt";
const OUTSIDE_FILE_PATH: &str = "deep/tracked.txt";
const ORIGINAL_BODY: &str = "before\n";
const UPDATED_BODY: &str = "after\n";
const OUTSIDE_BODY: &str = "outside metadata must not be read\n";

fn modified_nested_repo() -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), FILE_PATH, ORIGINAL_BODY);
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(FILE_PATH)).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    write_file(directory.path(), FILE_PATH, UPDATED_BODY);
    (directory, repo)
}

#[test]
fn nested_workdir_stats_report_file_size() {
    let (directory, _repo) = modified_nested_repo();
    let repo_path = directory.path().to_str().expect("UTF-8 path");
    let expected_bytes = u64::try_from(UPDATED_BODY.len()).expect("body length");
    let whole_range = git_engine::get_diff_file_stats(repo_path, &DiffTarget::WorkdirToIndex, &[])
        .expect("whole range stats");
    assert_eq!(whole_range.len(), 1);
    assert!(matches!(
        whole_range.as_slice(),
        [DiffFileStats::Ready { path, new_bytes, .. }]
            if path.as_str() == FILE_PATH && *new_bytes == expected_bytes
    ));
    let selected = git_engine::get_diff_file_stats(
        repo_path,
        &DiffTarget::WorkdirToIndex,
        &[FILE_PATH.to_string()],
    )
    .expect("selected file stats");
    assert_eq!(selected.len(), 1);
    assert!(matches!(
        selected.as_slice(),
        [DiffFileStats::Ready { path, new_bytes, .. }]
            if path.as_str() == FILE_PATH && *new_bytes == expected_bytes
    ));
}

#[test]
fn whole_range_stats_reject_symlinked_ancestor_swapped_after_diff() {
    let (directory, repo) = modified_nested_repo();
    let outside = tempfile::tempdir().expect("outside directory");
    write_file(outside.path(), OUTSIDE_FILE_PATH, OUTSIDE_BODY);
    assert_ne!(OUTSIDE_BODY.len(), UPDATED_BODY.len());
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert_eq!(diff.deltas().len(), 1);
    let checkpoints = Cell::new(0usize);
    let result = git_engine::get_diff_file_stats_with_checkpoint(
        directory.path().to_str().expect("UTF-8 path"),
        &DiffTarget::WorkdirToIndex,
        &[],
        false,
        &|| {
            let next = checkpoints.get() + 1;
            checkpoints.set(next);
            if next == 2 {
                std::fs::rename(directory.path().join("nested"), directory.path().join("moved"))
                    .expect("move original directory");
                symlink(outside.path(), directory.path().join("nested"))
                    .expect("replace ancestor with symlink");
            }
            Ok(())
        },
    );
    assert_eq!(checkpoints.get(), 2);
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn whole_range_stats_do_not_follow_final_symlink_swapped_after_diff() {
    let (directory, repo) = modified_nested_repo();
    let outside = tempfile::tempdir().expect("outside directory");
    let target = outside.path().join(OUTSIDE_FILE_PATH);
    let link_bytes = target.as_os_str().as_bytes().len();
    let expected_bytes = u64::try_from(link_bytes).expect("link length");
    let outside_body = "x".repeat(link_bytes + 1);
    write_file(outside.path(), OUTSIDE_FILE_PATH, &outside_body);
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert_eq!(diff.deltas().len(), 1);
    let checkpoints = Cell::new(0usize);
    let result = git_engine::get_diff_file_stats_with_checkpoint(
        directory.path().to_str().expect("UTF-8 path"),
        &DiffTarget::WorkdirToIndex,
        &[],
        false,
        &|| {
            let next = checkpoints.get() + 1;
            checkpoints.set(next);
            if next == 2 {
                std::fs::remove_file(directory.path().join(FILE_PATH))
                    .expect("remove original file");
                symlink(&target, directory.path().join(FILE_PATH))
                    .expect("replace final file with symlink");
            }
            Ok(())
        },
    )
    .expect("whole range stats");
    assert_eq!(checkpoints.get(), 3);
    assert_eq!(result.len(), 1);
    assert!(matches!(
        result.as_slice(),
        [DiffFileStats::Ready { path, new_bytes, .. }]
            if path.as_str() == FILE_PATH && *new_bytes == expected_bytes
    ));
}
