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
const SYMLINK_PATH: &str = "linked.txt";
const SYMLINK_TARGET: &str = "before-target";
const SYMLINK_MODIFIED_BODY: &str = "after-target-modified";
const CORE_SYMLINKS_KEY: &str = "core.symlinks";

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
    assert!(!whole_range.is_empty());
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
    assert!(!selected.is_empty());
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
    assert_eq!(checkpoints.get(), 3);
    assert!(matches!(result, Err(Error::Validation { .. })));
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
    assert_eq!(checkpoints.get(), 3);
    assert!(matches!(result, Err(Error::WorkdirFileReplaced { path }) if path == FILE_PATH));
}

#[test]
fn whole_range_stats_honour_core_symlinks_true_for_modified_tracked_symlink() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    symlink(SYMLINK_TARGET, directory.path().join(SYMLINK_PATH)).expect("create tracked symlink");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(SYMLINK_PATH)).expect("stage symlink");
    index.write().expect("write index");
    commit_all(&repo, "add symlink", None);
    let mut config = repo.config().expect("repository config");
    config.set_bool(CORE_SYMLINKS_KEY, true).expect("enable core.symlinks");
    std::fs::remove_file(directory.path().join(SYMLINK_PATH)).expect("remove tracked symlink");
    symlink(SYMLINK_MODIFIED_BODY, directory.path().join(SYMLINK_PATH))
        .expect("create modified symlink");
    let stats = git_engine::get_diff_file_stats(
        directory.path().to_str().expect("UTF-8 path"),
        &DiffTarget::WorkdirToIndex,
        &[],
    )
    .expect("modified symlink stats");
    assert!(!stats.is_empty());
    assert!(matches!(
        stats.as_slice(),
        [DiffFileStats::Ready { path, additions: 1, deletions: 1, binary: false, new_bytes, .. }]
            if path == SYMLINK_PATH && *new_bytes == SYMLINK_MODIFIED_BODY.len() as u64
    ));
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
    match result {
        Err(Error::WorkdirFileReplaced { path }) => assert_eq!(path, FILE_PATH),
        other => panic!("expected a typed workdir-file-replaced refusal, got {other:?}"),
    }
    let relinked = std::fs::read_link(directory.path().join(FILE_PATH))
        .expect("symlink still in place, never resolved");
    assert_eq!(relinked, target);
}

#[test]
fn whole_range_stats_honour_core_symlinks_false_for_modified_tracked_symlink() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    symlink(SYMLINK_TARGET, directory.path().join(SYMLINK_PATH)).expect("create tracked symlink");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(SYMLINK_PATH)).expect("stage symlink");
    index.write().expect("write index");
    commit_all(&repo, "add symlink", None);
    let mut config = repo.config().expect("repository config");
    config.set_bool(CORE_SYMLINKS_KEY, false).expect("disable core.symlinks");
    std::fs::remove_file(directory.path().join(SYMLINK_PATH)).expect("remove tracked symlink");
    write_file(directory.path(), SYMLINK_PATH, SYMLINK_MODIFIED_BODY);
    let repo_path = directory.path().to_str().expect("UTF-8 path");
    let stats = git_engine::get_diff_file_stats(repo_path, &DiffTarget::WorkdirToIndex, &[])
        .expect("core.symlinks=false must not misreport a modified tracked symlink as replaced");
    assert!(!stats.is_empty());
    assert_eq!(stats.len(), 1);
    match stats.as_slice() {
        [DiffFileStats::Ready { path, additions, deletions, binary, .. }] => {
            assert_eq!(path.as_str(), SYMLINK_PATH);
            assert_eq!(*additions, 1);
            assert_eq!(*deletions, 1);
            assert!(!binary);
        }
        other => {
            panic!(
                "expected a single ready entry for the modified symlink placeholder, got {other:?}"
            )
        }
    }
}

#[test]
fn whole_range_stats_reject_real_symlink_on_disk_when_core_symlinks_disabled() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    symlink(SYMLINK_TARGET, directory.path().join(SYMLINK_PATH)).expect("create tracked symlink");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(SYMLINK_PATH)).expect("stage symlink");
    index.write().expect("write index");
    commit_all(&repo, "add symlink", None);
    let mut config = repo.config().expect("repository config");
    config.set_bool(CORE_SYMLINKS_KEY, false).expect("disable core.symlinks");
    std::fs::remove_file(directory.path().join(SYMLINK_PATH)).expect("remove tracked symlink");
    symlink(SYMLINK_MODIFIED_BODY, directory.path().join(SYMLINK_PATH))
        .expect("replace with a real on-disk symlink while core.symlinks is disabled");
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert!(diff.deltas().next().is_some());
    let repo_path = directory.path().to_str().expect("UTF-8 path");
    let result = git_engine::get_diff_file_stats(repo_path, &DiffTarget::WorkdirToIndex, &[]);
    match result {
        Err(Error::WorkdirFileReplaced { path }) => assert_eq!(path, SYMLINK_PATH),
        other => panic!("expected a typed workdir-file-replaced refusal, got {other:?}"),
    }
}

#[test]
fn whole_range_stats_detect_symlink_swap_between_size_check_and_open() {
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
            if next == 3 {
                std::fs::remove_file(directory.path().join(FILE_PATH))
                    .expect("remove checked file");
                symlink(&target, directory.path().join(FILE_PATH))
                    .expect("swap checked file for a symlink after the check");
            }
            Ok(())
        },
    );
    assert_eq!(checkpoints.get(), 3);
    match result {
        Err(Error::WorkdirFileReplaced { path }) => assert_eq!(path, FILE_PATH),
        other => panic!("expected a typed workdir-file-replaced refusal, got {other:?}"),
    }
}

fn make_fifo(path: &std::path::Path) {
    let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()))
        .expect("fifo path");
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), FIFO_PERMISSIONS) }, 0);
}
