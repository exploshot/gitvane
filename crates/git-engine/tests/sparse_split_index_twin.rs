use std::fs;

use crate::common::git_twin::{
    TwinRepos, assert_head_matches, assert_index_matches, assert_refs_match,
    assert_worktree_matches, real_git,
};
use git_engine::{GitEnvironmentPolicy, reset_branch};
use shared_types::{ResetMode, ResetRequest};

fn hard_reset_request(target_oid: String) -> ResetRequest {
    ResetRequest {
        branch_name: "main".to_owned(),
        target_oid,
        target_expression: None,
        mode: ResetMode::Hard,
        expected_oid: None,
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
    }
}

#[test]
fn reset_hard_matches_git_with_a_split_index() {
    let twin = TwinRepos::init("reset-split-index");
    for path in [&twin.gitvane_path, &twin.git_path] {
        real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        fs::write(path.join("base.txt"), "base\n").unwrap();
        real_git(path, &["add", "base.txt"]);
        real_git(path, &["commit", "-qm", "base"]);
        fs::write(path.join("tracked.txt"), "tracked\n").unwrap();
        real_git(path, &["add", "tracked.txt"]);
        real_git(path, &["commit", "-qm", "tip"]);
        real_git(path, &["update-index", "--split-index"]);
    }
    let target = real_git(&twin.git_path, &["rev-parse", "HEAD~1"]);
    real_git(&twin.git_path, &["reset", "--hard", &target]);
    reset_branch(
        twin.gitvane_path.to_str().unwrap(),
        &hard_reset_request(target),
        GitEnvironmentPolicy::HonourCaller,
    )
    .expect("hard reset must not refuse a split index");

    assert_eq!(real_git(&twin.gitvane_path, &["status", "--porcelain=v1"]), "");
    assert!(!twin.gitvane_path.join("tracked.txt").exists());
    assert_eq!(fs::read_to_string(twin.gitvane_path.join("base.txt")).unwrap(), "base\n");
    assert_head_matches(&twin);
    assert_refs_match(&twin);
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

#[test]
fn reset_hard_matches_git_in_a_cone_sparse_checkout() {
    let twin = TwinRepos::init("reset-sparse-cone");
    for path in [&twin.gitvane_path, &twin.git_path] {
        real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        fs::create_dir_all(path.join("included")).unwrap();
        fs::create_dir_all(path.join("excluded")).unwrap();
        fs::write(path.join("root.txt"), "root-base\n").unwrap();
        fs::write(path.join("included/a.txt"), "included-base\n").unwrap();
        fs::write(path.join("excluded/b.txt"), "excluded-base\n").unwrap();
        real_git(path, &["add", "."]);
        real_git(path, &["commit", "-qm", "base"]);
        fs::write(path.join("root.txt"), "root-tip\n").unwrap();
        fs::write(path.join("included/a.txt"), "included-tip\n").unwrap();
        fs::write(path.join("excluded/b.txt"), "excluded-tip\n").unwrap();
        real_git(path, &["commit", "-qam", "tip"]);
        real_git(path, &["sparse-checkout", "init", "--cone"]);
        real_git(path, &["sparse-checkout", "set", "-q", "included"]);
        real_git(path, &["config", "index.sparse", "true"]);
        real_git(path, &["sparse-checkout", "reapply"]);
    }
    let target = real_git(&twin.git_path, &["rev-parse", "HEAD~1"]);
    real_git(&twin.git_path, &["reset", "--hard", &target]);
    reset_branch(
        twin.gitvane_path.to_str().unwrap(),
        &hard_reset_request(target),
        GitEnvironmentPolicy::HonourCaller,
    )
    .expect("hard reset must not refuse a cone sparse checkout with a sparse index");

    assert_eq!(real_git(&twin.gitvane_path, &["status", "--porcelain=v1"]), "");
    assert!(
        !twin.gitvane_path.join("excluded").exists(),
        "a directory outside the cone must not be written by the reset"
    );
    assert_eq!(fs::read_to_string(twin.gitvane_path.join("root.txt")).unwrap(), "root-base\n");
    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("included/a.txt")).unwrap(),
        "included-base\n"
    );
    assert_head_matches(&twin);
    assert_refs_match(&twin);
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}
