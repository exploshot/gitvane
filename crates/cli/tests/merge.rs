mod common;

use common::{assert_success, json_in, AUTHOR, EMAIL, TRACKED};
use git2::{build::CheckoutBuilder, Repository, RepositoryState};
use std::path::Path;

const OURS: &str = "ours";
const THEIRS: &str = "theirs";
const OURS_CONTENT: &str = "ours\n";
const THEIRS_CONTENT: &str = "theirs\n";

fn commit_file(repo: &Repository, path: &Path, content: &str, message: &str) -> git2::Oid {
    std::fs::write(path.join(TRACKED), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
}

fn conflicting() -> (common::Fixture, git2::Oid, git2::Oid) {
    let fixture = common::repository();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(THEIRS, &base, false).unwrap();
    fixture.repo.branch(OURS, &base, false).unwrap();
    fixture.repo.set_head(&format!("refs/heads/{OURS}")).unwrap();
    let ours = commit_file(&fixture.repo, &fixture.path, OURS_CONTENT, OURS);
    fixture.repo.set_head(&format!("refs/heads/{THEIRS}")).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    let theirs = commit_file(&fixture.repo, &fixture.path, THEIRS_CONTENT, THEIRS);
    fixture.repo.set_head(&format!("refs/heads/{OURS}")).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", AUTHOR).unwrap();
    config.set_str("user.email", EMAIL).unwrap();
    config.set_str("core.editor", "true").unwrap();
    drop(base);
    (fixture, ours, theirs)
}

#[test]
fn gv_merge_conflict_resolve_continue_records_both_parents_and_default_message() {
    let (fixture, ours, theirs) = conflicting();
    let (exit, started) = json_in(&fixture.path, ["merge", THEIRS]);
    assert_eq!(exit, 0, "{started}");
    assert_success(&started, "merge", "startMerge");
    assert_eq!(started["result"]["data"]["status"], "conflicted");
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    let conflicts = fixture.repo.index().unwrap().conflicts().unwrap().count();
    assert!(conflicts > 0);
    let merge_message = std::fs::read_to_string(fixture.repo.path().join("MERGE_MSG")).unwrap();
    let (exit, resolved) = json_in(&fixture.path, ["conflicts", "resolve", TRACKED, "--ours"]);
    assert_eq!(exit, 0, "{resolved}");
    let (exit, continued) = json_in(&fixture.path, ["merge", "continue"]);
    assert_eq!(exit, 0, "{continued}");
    assert_success(&continued, "merge", "continueMerge");
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.parent_id(0).unwrap(), ours);
    assert_eq!(commit.parent_id(1).unwrap(), theirs);
    assert_eq!(commit.message().unwrap().lines().next(), merge_message.lines().next());
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
}

#[test]
fn gv_merge_abort_restores_head_index_and_worktree() {
    let (fixture, ours, _) = conflicting();
    let before_index = fixture.repo.index().unwrap().write_tree().unwrap();
    let (exit, started) = json_in(&fixture.path, ["merge", THEIRS]);
    assert_eq!(exit, 0, "{started}");
    let (exit, aborted) = json_in(&fixture.path, ["merge", "abort"]);
    assert_eq!(exit, 0, "{aborted}");
    assert_success(&aborted, "merge", "abortMerge");
    assert_eq!(aborted["result"]["data"]["status"], "aborted");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(ours));
    assert_eq!(fixture.repo.index().unwrap().write_tree().unwrap(), before_index);
    assert_eq!(std::fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), OURS_CONTENT);
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
}

#[test]
fn gv_merge_continue_finishes_a_conflict_started_by_stock_git() {
    let (fixture, ours, theirs) = conflicting();
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .arg("merge")
        .arg("--no-edit")
        .arg(THEIRS)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    let (exit, resolved) = json_in(&fixture.path, ["conflicts", "resolve", TRACKED, "--theirs"]);
    assert_eq!(exit, 0, "{resolved}");
    let (exit, continued) = json_in(&fixture.path, ["merge", "continue"]);
    assert_eq!(exit, 0, "{continued}");
    assert_success(&continued, "merge", "continueMerge");
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.parent_id(0).unwrap(), ours);
    assert_eq!(commit.parent_id(1).unwrap(), theirs);
}

#[test]
#[cfg(unix)]
fn gv_merge_honours_merge_ff_config_message_and_hooks() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = common::repository();
    let original_branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(THEIRS, &base, false).unwrap();
    fixture.repo.set_head(&format!("refs/heads/{THEIRS}")).unwrap();
    commit_file(&fixture.repo, &fixture.path, THEIRS_CONTENT, THEIRS);
    fixture.repo.set_head(&original_branch).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", AUTHOR).unwrap();
    config.set_str("user.email", EMAIL).unwrap();
    config.set_str("merge.ff", "false").unwrap();
    let hooks = fixture.temp.path().join("configured-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("commit-msg");
    std::fs::write(&hook, "#!/bin/sh\nprintf hooked > hook-ran\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    config.set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    let (exit, merged) = json_in(&fixture.path, ["merge", THEIRS, "-m", "configured merge"]);
    assert_eq!(exit, 0, "{merged}");
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.message().unwrap().trim_end(), "configured merge");
    assert_eq!(std::fs::read_to_string(fixture.path.join("hook-ran")).unwrap(), "hooked");
}

#[test]
fn gv_merge_no_ff_creates_two_parent_commit_on_fast_forward() {
    let fixture = common::repository();
    let original_branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(THEIRS, &base, false).unwrap();
    fixture.repo.set_head(&format!("refs/heads/{THEIRS}")).unwrap();
    let theirs = commit_file(&fixture.repo, &fixture.path, THEIRS_CONTENT, THEIRS);
    fixture.repo.set_head(&original_branch).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", AUTHOR).unwrap();
    config.set_str("user.email", EMAIL).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["merge", THEIRS, "--no-ff", "-m", "forced merge"]);
    assert_eq!(exit, 0, "{reply}");
    let merge = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(merge.parent_count(), 2);
    assert_eq!(merge.parent_id(0).unwrap(), fixture.head);
    assert_eq!(merge.parent_id(1).unwrap(), theirs);
}

#[test]
fn gv_merge_abort_stops_a_merge_started_by_stock_git() {
    let (fixture, ours, _) = conflicting();
    let before_index = fixture.repo.index().unwrap().write_tree().unwrap();
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .arg("merge")
        .arg("--no-edit")
        .arg(THEIRS)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    let (exit, aborted) = json_in(&fixture.path, ["merge", "abort"]);
    assert_eq!(exit, 0, "{aborted}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(ours));
    assert_eq!(fixture.repo.index().unwrap().write_tree().unwrap(), before_index);
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
}
