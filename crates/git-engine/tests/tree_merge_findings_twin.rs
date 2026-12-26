#![cfg(unix)]

use std::fs;
use std::path::Path;

use git_engine::{GitEnvironmentPolicy, StructuralPolicy, start_merge};

use crate::common::git_twin::{
    TwinRepos, assert_head_matches, assert_index_matches, assert_refs_match,
    assert_worktree_matches, real_git,
};

fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
}

fn commit_file(path: &Path, name: &str, content: &str, message: &str) {
    fs::write(path.join(name), content).expect("write fixture file");
    real_git(path, &["add", "--", name]);
    real_git(path, &["commit", "-qm", message]);
}

// A fast-forward that turns a tracked directory into a file must clear
// every occupant first, not stop at the first one a listing happens to
// return; an ignored occupant is removed the same way git removes it, not
// left to hide a real one behind it. NGG-4248 (review M M2).
#[test]
fn fast_forward_turning_a_directory_into_a_file_clears_every_occupant() {
    let twin = TwinRepos::init("ff-directory-to-file-occupants");
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        fs::create_dir_all(path.join("thing")).expect("make thing dir");
        fs::write(path.join("thing/inner.txt"), "dir content\n").expect("write inner file");
        fs::write(path.join(".gitignore"), "thing/scratch.ignored\n").expect("write gitignore");
        real_git(path, &["add", "."]);
        real_git(path, &["commit", "-qm", "base has a directory and ignores a scratch path"]);
        real_git(path, &["branch", "topic"]);
        real_git(path, &["checkout", "-q", "topic"]);
        real_git(path, &["rm", "-rq", "thing"]);
        fs::write(path.join("thing"), "file content\n").expect("write replacement file");
        real_git(path, &["add", "thing"]);
        real_git(path, &["commit", "-qm", "topic turns thing into a file"]);
        real_git(path, &["checkout", "-q", "main"]);
        fs::write(path.join("thing/scratch.ignored"), "ignored scratch content\n")
            .expect("write ignored occupant");
    }
    real_git(&twin.git_path, &["merge", "-q", "--ff-only", "topic"]);
    start_merge(
        twin.gitvane_path.to_str().expect("utf8 path"),
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("a fast-forward must clear an ignored occupant, not refuse it");

    assert!(twin.gitvane_path.join("thing").is_file(), "thing must become a file");
    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("thing")).expect("read gitvane thing"),
        "file content\n"
    );
    assert_head_matches(&twin);
    assert_refs_match(&twin);
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}
