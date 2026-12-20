use crate::common;

use std::path::Path;

use common::commit_all;
use git2::{DiffOptions, Patch, Repository};
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffTarget};

const FILE_PATH: &str = "tracked.txt";
const ATTRIBUTES_PATH: &str = ".gitattributes";
const ORIGINAL_TEXT: &[u8] = b"same\nbefore\n";
const WORKDIR_TEXT: &[u8] = b"same\r\nafter\r\n";
const ORIGINAL_BINARY: &[u8] = b"same\0before\n";
const WORKDIR_BINARY: &[u8] = b"same\0after\n";

fn tracked_repo(original: &[u8], attributes: Option<&[u8]>) -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    std::fs::write(directory.path().join(FILE_PATH), original).expect("original file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(FILE_PATH)).expect("stage file");
    if let Some(attributes) = attributes {
        std::fs::write(directory.path().join(ATTRIBUTES_PATH), attributes).expect("attributes");
        index.add_path(Path::new(ATTRIBUTES_PATH)).expect("stage attributes");
    }
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    (directory, repo)
}

fn assert_workdir_matches_libgit2(repo: &Repository, expected: (usize, usize)) {
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert!(diff.deltas().next().is_some());
    assert_eq!(diff.deltas().len(), 1);
    let patch = Patch::from_diff(&diff, 0).expect("libgit2 patch").expect("text patch");
    let (_, additions, deletions) = patch.line_stats().expect("libgit2 line counts");
    assert_eq!((additions, deletions), expected);
    let repo_path = repo.workdir().expect("workdir").to_str().expect("UTF-8 path");
    for paths in [Vec::new(), vec![FILE_PATH.to_string()]] {
        let stats = git_engine::get_diff_file_stats(repo_path, &DiffTarget::WorkdirToIndex, &paths)
            .expect("file stats");
        assert!(!stats.is_empty());
        assert_eq!(stats.len(), 1);
        assert!(matches!(
            stats.as_slice(),
            [DiffFileStats::Ready { path, additions: actual_additions, deletions: actual_deletions, binary: false, .. }]
                if path == FILE_PATH
                    && *actual_additions as usize == additions
                    && *actual_deletions as usize == deletions
        ));
    }
}

#[test]
fn changed_binary_workdir_file_is_binary() {
    let (directory, repo) = tracked_repo(ORIGINAL_BINARY, None);
    std::fs::write(directory.path().join(FILE_PATH), WORKDIR_BINARY).expect("changed binary");
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert!(diff.deltas().next().is_some());
    assert_eq!(diff.deltas().len(), 1);
    let repo_path = directory.path().to_str().expect("UTF-8 path");
    for paths in [Vec::new(), vec![FILE_PATH.to_string()]] {
        let stats = git_engine::get_diff_file_stats(repo_path, &DiffTarget::WorkdirToIndex, &paths)
            .expect("binary stats");
        assert!(!stats.is_empty());
        assert!(matches!(
            stats.as_slice(),
            [DiffFileStats::Ready { path, additions: 0, deletions: 0, binary: true, .. }]
                if path == FILE_PATH
        ));
    }
}

#[test]
fn core_autocrlf_clean_filter_matches_libgit2_patch() {
    let (directory, repo) = tracked_repo(ORIGINAL_TEXT, None);
    repo.config().expect("config").set_bool("core.autocrlf", true).expect("autocrlf");
    std::fs::write(directory.path().join(FILE_PATH), WORKDIR_TEXT).expect("CRLF workdir file");
    assert_workdir_matches_libgit2(&repo, (1, 1));
}

#[test]
fn attributes_eol_clean_filter_matches_libgit2_patch() {
    let (directory, repo) = tracked_repo(ORIGINAL_TEXT, Some(b"tracked.txt text eol=lf\n"));
    std::fs::write(directory.path().join(FILE_PATH), WORKDIR_TEXT).expect("CRLF workdir file");
    assert_workdir_matches_libgit2(&repo, (1, 1));
}

fn assert_attribute_patch_matches_libgit2(
    attributes: Option<&[u8]>,
    binary_setting: Option<bool>,
    expected_binary: bool,
) {
    let (directory, repo) = tracked_repo(ORIGINAL_TEXT, attributes);
    if let Some(binary) = binary_setting {
        repo.config()
            .expect("config")
            .set_bool("diff.custom.binary", binary)
            .expect("driver binary setting");
    }
    std::fs::write(directory.path().join(FILE_PATH), b"same\nafter\n").expect("changed text");
    let diff = repo.diff_index_to_workdir(None, None).expect("workdir diff");
    assert!(diff.deltas().next().is_some());
    assert_eq!(diff.deltas().len(), 1);
    let patch = Patch::from_diff(&diff, 0).expect("libgit2 patch").expect("patch");
    let (_, additions, deletions) = patch.line_stats().expect("libgit2 line counts");
    let delta = patch.delta();
    let binary = delta.old_file().is_binary() || delta.new_file().is_binary();
    assert_eq!(binary, expected_binary);
    let repo_path = directory.path().to_str().expect("UTF-8 path");
    for paths in [Vec::new(), vec![FILE_PATH.to_string()]] {
        let stats = git_engine::get_diff_file_stats(repo_path, &DiffTarget::WorkdirToIndex, &paths)
            .expect("file stats");
        assert!(!stats.is_empty());
        assert_eq!(stats.len(), 1);
        assert!(matches!(
            stats.as_slice(),
            [DiffFileStats::Ready { path, additions: actual_additions, deletions: actual_deletions, binary: actual_binary, .. }]
                if path == FILE_PATH
                    && *actual_additions as usize == additions
                    && *actual_deletions as usize == deletions
                    && *actual_binary == binary
        ));
    }
}

#[test]
fn unset_diff_attribute_matches_libgit2_patch() {
    assert_attribute_patch_matches_libgit2(Some(b"tracked.txt -diff\n"), None, true);
}

#[test]
fn binary_macro_matches_libgit2_patch() {
    assert_attribute_patch_matches_libgit2(Some(b"tracked.txt binary\n"), None, true);
}

#[test]
fn binary_diff_driver_matches_libgit2_patch() {
    assert_attribute_patch_matches_libgit2(Some(b"tracked.txt diff=custom\n"), Some(true), true);
}

#[test]
fn text_diff_driver_matches_libgit2_patch() {
    assert_attribute_patch_matches_libgit2(Some(b"tracked.txt diff=custom\n"), Some(false), false);
}

#[test]
fn invalid_diff_driver_binary_config_reports_error() {
    let (directory, repo) = tracked_repo(ORIGINAL_TEXT, Some(b"tracked.txt diff=custom\n"));
    repo.config()
        .expect("config")
        .set_str("diff.custom.binary", "not-a-boolean")
        .expect("invalid driver binary setting");
    std::fs::write(directory.path().join(FILE_PATH), b"same\nafter\n").expect("changed text");
    let repo_path = directory.path().to_str().expect("UTF-8 path");
    let error = git_engine::get_diff_file_stats(repo_path, &DiffTarget::WorkdirToIndex, &[])
        .expect_err("invalid driver binary setting must fail diff stats");
    assert!(matches!(error, Error::Git { operation: "statuses", .. }), "{error:?}");

    let stats = git_engine::get_diff_file_stats(
        repo_path,
        &DiffTarget::WorkdirToIndex,
        &[FILE_PATH.to_string()],
    )
    .expect("selected file result");
    assert_eq!(stats.len(), 1);
    assert!(matches!(
        stats.as_slice(),
        [DiffFileStats::Unavailable { path, reason }]
            if path == FILE_PATH && reason.contains("statuses")
    ));
}

#[test]
fn text_without_diff_attribute_matches_libgit2_patch() {
    assert_attribute_patch_matches_libgit2(None, None, false);
}

fn assert_conflicting_attributes_match_libgit2(
    staged_attributes: &[u8],
    workdir_attributes: &[u8],
    expected_binary: bool,
) {
    let (directory, repo) = tracked_repo(ORIGINAL_TEXT, Some(staged_attributes));
    std::fs::write(directory.path().join(ATTRIBUTES_PATH), workdir_attributes)
        .expect("workdir attributes");
    std::fs::write(directory.path().join(FILE_PATH), b"same\nafter\n").expect("changed text");
    let head = repo.head().expect("HEAD").target().expect("HEAD commit");
    let tree = repo.find_commit(head).expect("HEAD commit").tree().expect("HEAD tree");
    let repo_path = directory.path().to_str().expect("UTF-8 path");
    for target in [DiffTarget::WorkdirToIndex, DiffTarget::TreeToWorkdir { sha: head.to_string() }]
    {
        let mut options = DiffOptions::new();
        options.pathspec(FILE_PATH).unwrap();
        let diff = match &target {
            DiffTarget::WorkdirToIndex => {
                repo.diff_index_to_workdir(None, Some(&mut options)).expect("workdir diff")
            }
            DiffTarget::TreeToWorkdir { .. } => repo
                .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut options))
                .expect("tree to workdir diff"),
            _ => unreachable!(),
        };
        assert!(diff.deltas().next().is_some());
        assert_eq!(diff.deltas().len(), 1);
        let patch = Patch::from_diff(&diff, 0).expect("libgit2 patch").expect("patch");
        let (_, additions, deletions) = patch.line_stats().expect("libgit2 line counts");
        let delta = patch.delta();
        let binary = delta.old_file().is_binary() || delta.new_file().is_binary();
        assert_eq!(binary, expected_binary);
        let stats = git_engine::get_diff_file_stats(repo_path, &target, &[FILE_PATH.to_string()])
            .expect("file stats");
        assert!(!stats.is_empty());
        assert_eq!(stats.len(), 1);
        assert!(matches!(
            stats.as_slice(),
            [DiffFileStats::Ready { path, additions: actual_additions, deletions: actual_deletions, binary: actual_binary, .. }]
                if path == FILE_PATH
                    && *actual_additions as usize == additions
                    && *actual_deletions as usize == deletions
                    && *actual_binary == binary
        ));
    }
}

#[test]
fn staged_binary_workdir_text_attribute_matches_libgit2_patch() {
    assert_conflicting_attributes_match_libgit2(
        b"tracked.txt -diff\n",
        b"tracked.txt diff\n",
        false,
    );
}

#[test]
fn staged_text_workdir_binary_attribute_matches_libgit2_patch() {
    assert_conflicting_attributes_match_libgit2(
        b"tracked.txt diff\n",
        b"tracked.txt -diff\n",
        true,
    );
}
