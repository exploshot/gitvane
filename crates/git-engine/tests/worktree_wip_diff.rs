use crate::common;

use std::cell::RefCell;
use std::path::Path;

use common::{commit_all, test_signature, write_file};
use git2::{Repository, WorktreeAddOptions};
use shared_errors::Error;
use shared_types::DiffLineOrigin;

const COMMITTED_ONLY: &str = "committed.txt";
const UNCOMMITTED_ONLY: &str = "uncommitted.txt";
const OVERLAP: &str = "overlap.txt";
const STAGED_ONLY: &str = "staged.txt";
const EXPECTED_FILES: usize = 4;
const EXPECTED_PROGRESS_UNITS: u32 = 8;

fn stage(repository: &Repository, paths: &[&str]) {
    let mut index = repository.index().unwrap();
    for path in paths {
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
}

#[test]
fn worktree_wip_diff_unions_commits_staged_unstaged_and_untracked_with_one_final_overlap() {
    let directory = tempfile::tempdir().unwrap();
    let main_path = directory.path().join("main");
    let worktree_path = directory.path().join("wip");
    let main = Repository::init(&main_path).unwrap();
    write_file(&main_path, OVERLAP, "base\n");
    stage(&main, &[OVERLAP]);
    let base = commit_all(&main, "base", None);
    let base_commit = main.find_commit(base).unwrap();
    let branch = main.branch("wip", &base_commit, false).unwrap();
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    main.worktree("wip", &worktree_path, Some(&options)).unwrap();
    let worktree = Repository::open(&worktree_path).unwrap();
    write_file(&worktree_path, COMMITTED_ONLY, "committed\n");
    write_file(&worktree_path, OVERLAP, "committed overlap\n");
    stage(&worktree, &[COMMITTED_ONLY, OVERLAP]);
    let wip = commit_all(&worktree, "wip", Some(base));
    write_file(&worktree_path, UNCOMMITTED_ONLY, "untracked\n");
    write_file(&worktree_path, OVERLAP, "final overlap\n");
    write_file(&worktree_path, STAGED_ONLY, "staged\n");
    stage(&worktree, &[STAGED_ONLY]);
    write_file(&main_path, "target.txt", "target only\n");
    stage(&main, &["target.txt"]);
    let target = commit_all(&main, "target", Some(base));
    main.reference("refs/heads/target", target, false, "target").unwrap();
    let target_commit = main.find_commit(target).unwrap();
    main.tag_lightweight("target-tag", target_commit.as_object(), false).unwrap();
    assert_ne!(wip, target);
    assert_eq!(main.merge_base(wip, target).unwrap(), base);

    let path = worktree_path.to_str().unwrap();
    let reported = RefCell::new(Vec::new());
    let files = git_engine::get_worktree_wip_diff_with_progress(
        path,
        "refs/heads/target",
        &|| Ok(()),
        &|completed, total| {
            reported.borrow_mut().push((completed, total));
            Ok(())
        },
    )
    .unwrap();
    assert!(!files.is_empty());
    assert_eq!(files.len(), EXPECTED_FILES);
    let reported = reported.into_inner();
    assert_eq!(reported.len(), EXPECTED_PROGRESS_UNITS as usize + 1);
    assert_eq!(reported.first(), Some(&(0, EXPECTED_PROGRESS_UNITS)));
    assert_eq!(reported.last(), Some(&(EXPECTED_PROGRESS_UNITS, EXPECTED_PROGRESS_UNITS)));
    assert!(reported.windows(2).all(|pair| pair[1].0 == pair[0].0 + 1));
    for expected in [COMMITTED_ONLY, UNCOMMITTED_ONLY, OVERLAP, STAGED_ONLY] {
        assert_eq!(
            files.iter().filter(|file| file.new_path.as_deref() == Some(expected)).count(),
            1
        );
    }
    let overlap = files.iter().find(|file| file.new_path.as_deref() == Some(OVERLAP)).unwrap();
    let added: Vec<_> = overlap
        .hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .filter(|line| line.origin == DiffLineOrigin::Addition)
        .map(|line| line.content.as_str())
        .collect();
    assert_eq!(added, ["final overlap\n"]);
    assert!(
        !overlap
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .any(|line| line.content == "committed overlap\n")
    );
    let against_tag = git_engine::get_worktree_wip_diff(path, "refs/tags/target-tag").unwrap();
    assert_eq!(against_tag.len(), EXPECTED_FILES);
    let against_sha = git_engine::get_worktree_wip_diff(path, &target.to_string()).unwrap();
    assert_eq!(against_sha.len(), EXPECTED_FILES);

    write_file(&worktree_path, OVERLAP, "base\n");
    let restored = git_engine::get_worktree_wip_diff(path, "refs/heads/target").unwrap();
    assert!(!restored.is_empty());
    assert_eq!(restored.len(), EXPECTED_FILES - 1);
    assert!(!restored.iter().any(|file| file.new_path.as_deref() == Some(OVERLAP)));
}

#[test]
fn staged_change_restored_in_workdir_is_omitted() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    write_file(directory.path(), OVERLAP, "base\n");
    stage(&repo, &[OVERLAP]);
    let base = commit_all(&repo, "base", None);
    write_file(directory.path(), OVERLAP, "staged\n");
    stage(&repo, &[OVERLAP]);
    write_file(directory.path(), OVERLAP, "base\n");
    let tree = repo.find_commit(base).unwrap().tree().unwrap();
    let staged = repo.diff_tree_to_index(Some(&tree), None, None).unwrap();
    assert!(staged.deltas().count() > 0);

    let path = directory.path().to_str().unwrap();
    let files = git_engine::get_worktree_wip_diff(path, "HEAD").unwrap();
    assert!(files.is_empty());
}

#[test]
fn unrelated_history_has_a_typed_refusal() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    write_file(directory.path(), OVERLAP, "base\n");
    stage(&repo, &[OVERLAP]);
    let base = commit_all(&repo, "base", None);
    let tree = repo.find_commit(base).unwrap().tree().unwrap();
    let signature = test_signature();
    repo.commit(Some("refs/heads/unrelated"), &signature, &signature, "unrelated", &tree, &[])
        .unwrap();
    let path = directory.path().to_str().unwrap();
    assert!(matches!(
        git_engine::get_worktree_wip_diff(path, "refs/heads/unrelated"),
        Err(Error::WorktreeWipUnrelatedHistories)
    ));
}
