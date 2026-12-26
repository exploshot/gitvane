#![cfg(unix)]

use std::fs;
use std::path::Path;

use git_engine::{GitEnvironmentPolicy, StructuralPolicy, run_native_rebase, start_merge};
use git2::{Oid, Repository};

use crate::common::git_twin::{TwinRepos, assert_index_matches, assert_worktree_matches, real_git};

fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
}

fn commit_file(path: &Path, name: &str, content: &str, message: &str) {
    fs::write(path.join(name), content).expect("write fixture file");
    real_git(path, &["add", "--", name]);
    real_git(path, &["commit", "-qm", message]);
}

// Commit objects carry an author/committer date, which the gitvane side
// does not fix the way the real-git fixture commands do; comparing the
// resulting tree rather than the commit or ref still proves every path's
// content, mode and presence matches exactly. NGG-4248 (review M H1).
fn head_tree_id(path: &Path) -> Oid {
    let repository = Repository::open(path).expect("open repository");
    let head = repository.head().expect("HEAD");
    let commit = head.peel_to_commit().expect("HEAD commit");
    commit.tree().expect("HEAD tree").id()
}

// A merge autostash resets the worktree to HEAD before replaying the merge;
// git never touches a skip-worktree path while doing so, present or not.
// NGG-4248 (review M H1).
#[test]
fn merge_autostash_keeps_a_present_skip_worktree_edit() {
    let twin = TwinRepos::init("merge-autostash-skip-worktree");
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        commit_file(path, "marked.txt", "tracked base\n", "base");
        commit_file(path, "dirty.txt", "dirty base\n", "base dirty");
        real_git(path, &["branch", "topic"]);
        real_git(path, &["checkout", "-q", "topic"]);
        commit_file(path, "topic-only.txt", "topic\n", "topic adds a file");
        real_git(path, &["checkout", "-q", "main"]);
        commit_file(path, "main-only.txt", "main\n", "main adds a file");
        real_git(path, &["update-index", "--skip-worktree", "marked.txt"]);
        fs::write(path.join("marked.txt"), "local edit must survive\n").expect("write marked edit");
        fs::write(path.join("dirty.txt"), "forces a real autostash\n").expect("write dirty edit");
        real_git(path, &["config", "merge.autostash", "true"]);
    }
    real_git(&twin.git_path, &["merge", "-q", "topic", "-m", "merge topic"]);
    start_merge(
        twin.gitvane_path.to_str().expect("utf8 path"),
        "topic",
        false,
        Some("merge topic"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("merge with an active autostash must not fail");

    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("marked.txt")).expect("read gitvane marked"),
        "local edit must survive\n"
    );
    assert_eq!(
        fs::read_to_string(twin.git_path.join("marked.txt")).expect("read git marked"),
        "local edit must survive\n"
    );
    assert_eq!(
        head_tree_id(&twin.gitvane_path),
        head_tree_id(&twin.git_path),
        "merged tree diverged from real git"
    );
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

// Same mechanism, the other hiding flag, and a direct (non-apply-backend)
// rebase rather than a merge. NGG-4248 (review M H1).
#[test]
fn rebase_autostash_keeps_a_present_assume_unchanged_edit() {
    let twin = TwinRepos::init("rebase-autostash-assume-unchanged");
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        commit_file(path, "marked.txt", "tracked base\n", "base");
        commit_file(path, "dirty.txt", "dirty base\n", "base dirty");
        real_git(path, &["branch", "upstream"]);
        real_git(path, &["checkout", "-q", "upstream"]);
        commit_file(path, "upstream-only.txt", "upstream\n", "upstream adds a file");
        real_git(path, &["checkout", "-q", "main"]);
        commit_file(path, "topic-only.txt", "topic\n", "topic adds a file");
        real_git(path, &["update-index", "--assume-unchanged", "marked.txt"]);
        fs::write(path.join("marked.txt"), "local edit must survive\n").expect("write marked edit");
        fs::write(path.join("dirty.txt"), "forces a real autostash\n").expect("write dirty edit");
        real_git(path, &["config", "rebase.autoStash", "true"]);
    }
    let old = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let upstream = real_git(&twin.git_path, &["rev-parse", "upstream"]);
    real_git(&twin.git_path, &["rebase", "upstream"]);
    run_native_rebase(
        twin.gitvane_path.to_str().expect("utf8 path"),
        &upstream,
        &old,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("rebase with an active autostash must not fail");

    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("marked.txt")).expect("read gitvane marked"),
        "local edit must survive\n"
    );
    assert_eq!(
        fs::read_to_string(twin.git_path.join("marked.txt")).expect("read git marked"),
        "local edit must survive\n"
    );
    assert_eq!(
        head_tree_id(&twin.gitvane_path),
        head_tree_id(&twin.git_path),
        "merged tree diverged from real git"
    );
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

// The sparse variant: a cone-excluded path that is nonetheless present and
// edited on disk must survive the autostash's reset exactly like a manually
// marked file does. NGG-4248 (review M H1).
#[test]
fn merge_autostash_keeps_a_present_sparse_excluded_edit() {
    let twin = TwinRepos::init("merge-autostash-sparse-cone");
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        fs::create_dir_all(path.join("included")).expect("make included dir");
        fs::create_dir_all(path.join("excluded")).expect("make excluded dir");
        fs::write(path.join("included/dirty.txt"), "included base\n").expect("write included file");
        fs::write(path.join("excluded/marked.txt"), "excluded base\n")
            .expect("write excluded file");
        real_git(path, &["add", "."]);
        real_git(path, &["commit", "-qm", "base"]);
        real_git(path, &["branch", "topic"]);
        real_git(path, &["checkout", "-q", "topic"]);
        commit_file(path, "topic-only.txt", "topic\n", "topic adds a file");
        real_git(path, &["checkout", "-q", "main"]);
        commit_file(path, "main-only.txt", "main\n", "main adds a file");
        real_git(path, &["sparse-checkout", "init", "--cone"]);
        real_git(path, &["config", "index.sparse", "true"]);
        real_git(path, &["sparse-checkout", "set", "-q", "included"]);
        fs::create_dir_all(path.join("excluded")).expect("remake excluded dir");
        fs::write(path.join("excluded/marked.txt"), "local edit must survive\n")
            .expect("write marked edit");
        fs::write(path.join("included/dirty.txt"), "forces a real autostash\n")
            .expect("write dirty edit");
        real_git(path, &["config", "merge.autostash", "true"]);
    }
    real_git(&twin.git_path, &["merge", "-q", "topic", "-m", "merge topic"]);
    start_merge(
        twin.gitvane_path.to_str().expect("utf8 path"),
        "topic",
        false,
        Some("merge topic"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("merge with an active autostash must not fail in a sparse checkout");

    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("excluded/marked.txt"))
            .expect("read gitvane marked"),
        "local edit must survive\n"
    );
    assert_eq!(
        fs::read_to_string(twin.git_path.join("excluded/marked.txt")).expect("read git marked"),
        "local edit must survive\n"
    );
    assert_eq!(
        head_tree_id(&twin.gitvane_path),
        head_tree_id(&twin.git_path),
        "merged tree diverged from real git"
    );
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

// A refused autostash reset (a path staged differently from HEAD with a
// hidden edit on top) must remove the state file it just published;
// otherwise every later autostash merge sees one already in progress, and
// an unrelated commit would apply the stale stash on top. NGG-4248 (F3).
#[test]
fn a_refused_merge_autostash_leaves_no_state_file() {
    let twin = TwinRepos::init("merge-autostash-refused-leaves-no-state");
    let path = &twin.gitvane_path;
    prepare_repository(path);
    commit_file(path, "marked.txt", "base\n", "base");
    commit_file(path, "dirty.txt", "dirty base\n", "base dirty");
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "topic-only.txt", "topic\n", "topic adds a file");
    real_git(path, &["checkout", "-q", "main"]);
    fs::write(path.join("marked.txt"), "staged version\n").expect("write staged version");
    real_git(path, &["add", "marked.txt"]);
    real_git(path, &["update-index", "--assume-unchanged", "marked.txt"]);
    fs::write(path.join("marked.txt"), "worktree version\n").expect("write worktree version");
    fs::write(path.join("dirty.txt"), "forces a real autostash\n").expect("write dirty edit");
    real_git(path, &["config", "merge.autostash", "true"]);

    let outcome = start_merge(
        path.to_str().expect("utf8 path"),
        "topic",
        false,
        Some("merge topic"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    assert!(outcome.is_err(), "a staged-and-hidden-edit path must refuse the autostash reset");
    assert!(
        !path.join(".git/MERGE_AUTOSTASH").exists(),
        "a refused autostash reset must not leave MERGE_AUTOSTASH behind"
    );
}

// Whether the reset wrote anything before a held lock refuses it cannot be
// told reliably from the caller, so the state file is still removed, but
// only once the stash is reachable; nothing was written here, so the edit
// stays exactly where the user left it. NGG-4248 (F3).
#[test]
fn a_locked_index_during_merge_autostash_leaves_no_state_file_and_keeps_the_edit() {
    let twin = TwinRepos::init("merge-autostash-locked-index");
    let path = &twin.gitvane_path;
    prepare_repository(path);
    commit_file(path, "dirty.txt", "dirty base\n", "base dirty");
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "topic-only.txt", "topic\n", "topic adds a file");
    real_git(path, &["checkout", "-q", "main"]);
    fs::write(path.join("dirty.txt"), "forces a real autostash\n").expect("write dirty edit");
    real_git(path, &["config", "merge.autostash", "true"]);
    fs::write(path.join(".git/index.lock"), "held by another process\n")
        .expect("simulate a held index lock");

    let outcome = start_merge(
        path.to_str().expect("utf8 path"),
        "topic",
        false,
        Some("merge topic"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    assert!(outcome.is_err(), "a held index lock must refuse the autostash reset");
    assert!(
        !path.join(".git/MERGE_AUTOSTASH").exists(),
        "a refused autostash reset must not leave MERGE_AUTOSTASH behind"
    );
    assert_eq!(
        fs::read_to_string(path.join("dirty.txt")).expect("read dirty.txt"),
        "forces a real autostash\n",
        "nothing was written, so the edit must still be in the worktree"
    );
}
