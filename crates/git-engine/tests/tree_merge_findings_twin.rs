#![cfg(unix)]

use std::fs;
use std::path::Path;

use git_engine::{GitEnvironmentPolicy, StructuralPolicy, start_merge};

use crate::common::git_twin::{
    TwinRepos, assert_head_matches, assert_index_matches, assert_refs_match,
    assert_worktree_matches, real_git,
};
use crate::rebase_twin::commit_file;

fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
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

// Two directories turning into files in the same fast-forward are two
// separate collision roots; checking only the first (the old
// added_path_collision) leaves the second to reach libgit2's own checkout
// mid-way, with its own ignored occupant never cleared. NGG-4248 (F4a).
#[test]
fn fast_forward_clears_occupants_under_every_directory_that_becomes_a_file() {
    let twin = TwinRepos::init("ff-two-directories-to-files-occupants");
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        for directory in ["alpha", "zeta"] {
            fs::create_dir_all(path.join(directory)).expect("make directory");
            fs::write(path.join(directory).join("inner.txt"), "dir content\n")
                .expect("write inner file");
        }
        fs::write(path.join(".gitignore"), "alpha/scratch.ignored\nzeta/scratch.ignored\n")
            .expect("write gitignore");
        real_git(path, &["add", "."]);
        real_git(path, &["commit", "-qm", "base has two directories and ignores scratch paths"]);
        real_git(path, &["branch", "topic"]);
        real_git(path, &["checkout", "-q", "topic"]);
        for directory in ["alpha", "zeta"] {
            real_git(path, &["rm", "-rq", directory]);
            fs::write(path.join(directory), "file content\n").expect("write replacement file");
            real_git(path, &["add", directory]);
        }
        real_git(path, &["commit", "-qm", "topic turns both directories into files"]);
        real_git(path, &["checkout", "-q", "main"]);
        for directory in ["alpha", "zeta"] {
            fs::write(path.join(directory).join("scratch.ignored"), "ignored scratch content\n")
                .expect("write ignored occupant");
        }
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
    .expect("a fast-forward must clear an ignored occupant under every collision root");

    for directory in ["alpha", "zeta"] {
        assert!(twin.gitvane_path.join(directory).is_file(), "{directory} must become a file");
    }
    assert_head_matches(&twin);
    assert_refs_match(&twin);
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

// Deleting an ignored occupant is only safe once every other refusal for
// the same switch has already passed; a later refusal (here, a path staged
// differently from HEAD) must find the occupant exactly as the user left
// it, not already removed. NGG-4248 (F4b).
#[test]
fn a_refused_fast_forward_never_deletes_an_ignored_occupant_first() {
    for staged in [true, false] {
        refused_fast_forward_keeps_an_ignored_occupant(staged);
    }
}

fn refused_fast_forward_keeps_an_ignored_occupant(staged: bool) {
    let twin = TwinRepos::init(&format!("ff-directory-to-file-refused-{staged}"));
    let path = &twin.gitvane_path;
    prepare_repository(path);
    fs::create_dir_all(path.join("thing")).expect("make thing dir");
    fs::write(path.join("thing/inner.txt"), "dir content\n").expect("write inner file");
    fs::write(path.join(".gitignore"), "thing/scratch.ignored\n").expect("write gitignore");
    real_git(path, &["add", "."]);
    commit_file(path, "shared.txt", "base\n", "base has a directory, a file and ignores a path");
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    real_git(path, &["rm", "-rq", "thing"]);
    fs::write(path.join("thing"), "file content\n").expect("write replacement file");
    real_git(path, &["add", "thing"]);
    fs::write(path.join("shared.txt"), "topic\n").expect("write topic shared content");
    real_git(path, &["add", "shared.txt"]);
    real_git(path, &["commit", "-qm", "topic turns thing into a file and edits shared.txt"]);
    real_git(path, &["checkout", "-q", "main"]);
    fs::write(path.join("thing/scratch.ignored"), "ignored scratch content\n")
        .expect("write ignored occupant");
    // Staged differently from HEAD on a path the fast-forward must also
    // touch: refuse_index_divergence refuses this switch after the
    // occupant scan has already run.
    fs::write(path.join("shared.txt"), "diverged\n").expect("write diverged shared content");
    if staged {
        real_git(path, &["add", "shared.txt"]);
    }

    let outcome = start_merge(
        path.to_str().expect("utf8 path"),
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    assert!(outcome.is_err(), "a diverged staged path must refuse the fast-forward");
    assert_eq!(
        fs::read_to_string(path.join("thing/scratch.ignored")).expect("read ignored occupant"),
        "ignored scratch content\n",
        "a refused switch must never have deleted the ignored occupant"
    );
}

// A failing filter clears an occupant out of the way, the same as a
// successful write would, but must never cost it: the write's own rollback
// puts the collision root back, and the occupant is restored with it.
// NGG-4248 (F4b, point 4).
#[test]
fn a_failing_filter_during_a_fast_forward_restores_a_cleared_ignored_occupant() {
    let twin = TwinRepos::init("ff-directory-to-file-filter-failure-keeps-occupant");
    let path = &twin.gitvane_path;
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
    fs::write(path.join(".gitattributes"), "thing filter=lfs\n").expect("write attributes");
    real_git(path, &["add", "thing", ".gitattributes"]);
    real_git(path, &["commit", "-qm", "topic turns thing into a filtered file"]);
    real_git(path, &["checkout", "-q", "main"]);
    fs::write(path.join("thing/scratch.ignored"), "ignored scratch content\n")
        .expect("write ignored occupant");
    real_git(path, &["config", "filter.lfs.clean", "cat"]);
    real_git(path, &["config", "filter.lfs.smudge", "false"]);
    real_git(path, &["config", "filter.lfs.required", "true"]);

    let outcome = start_merge(
        path.to_str().expect("utf8 path"),
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    assert!(outcome.is_err(), "a failing smudge filter must refuse the fast-forward");
    assert!(path.join("thing").is_dir(), "thing must still be a directory after the failure");
    assert_eq!(
        fs::read_to_string(path.join("thing/scratch.ignored")).expect("read ignored occupant"),
        "ignored scratch content\n",
        "a failing filter must not cost the occupant it cleared out of the way"
    );
}
