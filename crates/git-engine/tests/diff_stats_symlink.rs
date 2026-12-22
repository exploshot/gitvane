#![cfg(unix)]

use crate::common;

use std::cell::Cell;
use std::os::unix::fs::symlink;
use std::path::Path;

use common::{commit_all, write_file};
use git2::Repository;
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffTarget};

const FIFO_PERMISSIONS: libc::mode_t = 0o600;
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
fn whole_range_stats_reject_symlinked_ancestor_swapped_after_diff() {
    let (directory, repo) = modified_nested_repo();
    let outside = tempfile::tempdir().expect("outside directory");
    write_file(outside.path(), OUTSIDE_FILE_PATH, OUTSIDE_BODY);
    assert_ne!(OUTSIDE_BODY.len(), UPDATED_BODY.len());
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert!(diff.deltas().next().is_some());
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
            if next == 3 {
                std::fs::rename(directory.path().join("nested"), directory.path().join("moved"))
                    .expect("move original directory");
                symlink(outside.path(), directory.path().join("nested"))
                    .expect("replace ancestor with symlink");
            }
            Ok(())
        },
    );
    assert_eq!(checkpoints.get(), 4);
    assert_unavailable(result, FILE_PATH);
}

#[test]
fn whole_range_stats_reject_fifo_replacement_without_blocking() {
    let (directory, repo) = modified_nested_repo();
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert!(diff.deltas().next().is_some());
    let checkpoints = Cell::new(0usize);
    let result = git_engine::get_diff_file_stats_with_checkpoint(
        directory.path().to_str().expect("UTF-8 path"),
        &DiffTarget::WorkdirToIndex,
        &[],
        false,
        &|| {
            let next = checkpoints.get() + 1;
            checkpoints.set(next);
            if next == 3 {
                std::fs::remove_file(directory.path().join(FILE_PATH))
                    .expect("remove checked file");
                make_fifo(&directory.path().join(FILE_PATH));
            }
            Ok(())
        },
    );
    assert_eq!(checkpoints.get(), 4);
    assert_unavailable(result, FILE_PATH);
}

#[test]
fn whole_range_stats_do_not_follow_final_symlink_swapped_after_diff() {
    let (directory, repo) = modified_nested_repo();
    let outside = tempfile::tempdir().expect("outside directory");
    let target = outside.path().join(OUTSIDE_FILE_PATH);
    let outside_body = "symlink target content must never be read or counted\n";
    write_file(outside.path(), OUTSIDE_FILE_PATH, outside_body);
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert!(diff.deltas().next().is_some());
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
    );
    assert_eq!(checkpoints.get(), 2);
    assert_unavailable(result, FILE_PATH);
    let relinked = std::fs::read_link(directory.path().join(FILE_PATH))
        .expect("symlink still in place, never resolved");
    assert_eq!(relinked, target);
}

fn assert_unavailable(result: Result<Vec<DiffFileStats>, Error>, expected_path: &str) {
    let stats = result.expect("a replaced entry is reported per file, not as a failure");
    assert_eq!(stats.len(), 1);
    assert!(matches!(
        stats.as_slice(),
        [DiffFileStats::Unavailable { path, .. }] if path == expected_path
    ));
}

fn make_fifo(path: &std::path::Path) {
    let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()))
        .expect("fifo path");
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), FIFO_PERMISSIONS) }, 0);
}
