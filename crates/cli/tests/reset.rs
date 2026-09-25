mod common;

use common::{gv_in, json_in, repository, TRACKED};
use std::fs;
use std::path::Path;

const SECOND_MESSAGE: &str = "second";
const OTHER_BRANCH: &str = "other";
const UNKNOWN_REVISION: &str = "0000000000000000000000000000000000000001";

fn commit_second(fixture: &common::Fixture) -> git2::Oid {
    fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, SECOND_MESSAGE, &tree, &[&parent])
        .unwrap()
}

fn configure_identity(repo: &git2::Repository) {
    let mut config = repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
}

fn current_branch(fixture: &common::Fixture) -> String {
    fixture.repo.head().unwrap().shorthand().unwrap().to_owned()
}

#[test]
fn reset_rejects_missing_mode_flag() {
    let fixture = repository();
    let branch = current_branch(&fixture);
    let (exit, reply) = json_in(&fixture.path, ["reset", &branch, "HEAD"]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn reset_rejects_invalid_mode_value() {
    let fixture = repository();
    let branch = current_branch(&fixture);
    let (exit, reply) = json_in(&fixture.path, ["reset", &branch, "HEAD", "--mode", "bogus"]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn reset_hard_moves_branch_and_workdir_to_target() {
    let fixture = repository();
    let branch = current_branch(&fixture);
    let second = commit_second(&fixture);
    let (exit, reply) =
        json_in(&fixture.path, ["reset", &branch, &fixture.head.to_string(), "--mode", "hard"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "reset", "resetBranch");
    assert_eq!(reply["result"]["data"]["commitOid"], fixture.head.to_string());
    let branch_ref = fixture.repo.find_branch(&branch, git2::BranchType::Local).unwrap();
    assert_eq!(branch_ref.get().target().unwrap(), fixture.head);
    assert_ne!(fixture.head, second);
    let content = fs::read_to_string(fixture.path.join(TRACKED)).unwrap();
    assert_eq!(content, "one\n");
}

#[test]
fn reset_resolves_head_alias() {
    let fixture = repository();
    let branch = current_branch(&fixture);
    let second = commit_second(&fixture);
    let (exit, reply) = json_in(&fixture.path, ["reset", &branch, "HEAD", "--mode", "soft"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "reset", "resetBranch");
    assert_eq!(reply["result"]["data"]["commitOid"], second.to_string());
}

#[test]
fn reset_refuses_an_unknown_revision_before_moving_the_branch() {
    let fixture = repository();
    let branch = current_branch(&fixture);
    let (exit, reply) =
        json_in(&fixture.path, ["reset", &branch, UNKNOWN_REVISION, "--mode", "hard"]);
    assert_eq!(exit, 3);
    common::assert_failure(&reply, "revision_not_found", "not_found");
    assert!(reply["message"].as_str().unwrap().contains(UNKNOWN_REVISION));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
}

#[test]
fn reset_refuses_branch_that_is_not_checked_out() {
    let fixture = repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(OTHER_BRANCH, &head_commit, false).unwrap();
    commit_second(&fixture);
    let (exit, reply) = json_in(
        &fixture.path,
        ["reset", OTHER_BRANCH, &fixture.head.to_string(), "--mode", "soft"],
    );
    assert_eq!(exit, 4);
    common::assert_failure(&reply, "reset_refused", "refused");
}

#[test]
fn reset_prints_human_readable_text() {
    let fixture = repository();
    let branch = current_branch(&fixture);
    commit_second(&fixture);
    let output =
        gv_in(&fixture.path, ["reset", &branch, &fixture.head.to_string(), "--mode", "hard"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout, format!("Reset {branch} to {}\n", fixture.head));
}

#[test]
fn revert_creates_inverse_commit() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let second = commit_second(&fixture);
    let (exit, reply) = json_in(&fixture.path, ["revert", &second.to_string()]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "revert", "revertCommit");
    let new_oid = reply["result"]["data"]["commitOid"].as_str().unwrap();
    let commit = fixture.repo.find_commit(git2::Oid::from_str(new_oid).unwrap()).unwrap();
    assert_eq!(commit.parent_id(0).unwrap(), second);
    let content = fs::read_to_string(fixture.path.join(TRACKED)).unwrap();
    assert_eq!(content, "one\n");
}

#[test]
fn revert_prints_human_readable_text() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let second = commit_second(&fixture);
    let output = gv_in(&fixture.path, ["revert", &second.to_string()]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("Reverted as "), "{stdout}");
}

#[test]
fn revert_refuses_an_unknown_revision_before_creating_a_commit() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let (exit, reply) = json_in(&fixture.path, ["revert", UNKNOWN_REVISION]);
    assert_eq!(exit, 3);
    common::assert_failure(&reply, "revision_not_found", "not_found");
    assert!(reply["message"].as_str().unwrap().contains(UNKNOWN_REVISION));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
}
