use crate::common;

use common::{TRACKED, gv_in, json_in, repository};
use std::fs;
use std::path::Path;
use std::process::Command;

const SECOND_MESSAGE: &str = "second";
const OTHER_BRANCH: &str = "other";
const SECOND_CONTENT: &str = "two\n";
const THIRD_CONTENT: &str = "three\n";
const RESOLVED_CONTENT: &str = "resolved\n";
const THIRD_MESSAGE: &str = "third";
const MERGE_MESSAGE: &str = "merge other";
const OTHER_FILE: &str = "other.txt";
const OTHER_CONTENT: &str = "other\n";
const GIT_MERGE_EXIT: i32 = 128;

fn on_disk_conflicts(repo: &git2::Repository) -> Vec<git2::IndexConflict> {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index.conflicts().unwrap().collect::<Result<Vec<_>, _>>().unwrap()
}

fn commit_second(fixture: &common::Fixture) -> git2::Oid {
    commit_tracked(fixture, SECOND_CONTENT, SECOND_MESSAGE, fixture.head)
}

fn commit_tracked(
    fixture: &common::Fixture,
    content: &str,
    message: &str,
    parent_oid: git2::Oid,
) -> git2::Oid {
    fs::write(fixture.path.join(TRACKED), content).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repo.find_commit(parent_oid).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
}

fn configure_identity(repo: &git2::Repository) {
    let mut config = repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
    config.set_str("core.editor", "true").unwrap();
}

fn current_branch(fixture: &common::Fixture) -> String {
    fixture.repo.head().unwrap().shorthand().unwrap().to_owned()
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
fn reset_soft_and_mixed_match_stock_git_index_and_worktree() {
    for mode in ["soft", "mixed"] {
        let fixture = repository();
        let branch = current_branch(&fixture);
        commit_second(&fixture);
        let stock_path = fixture.temp.path().join(format!("stock-{mode}"));
        git2::Repository::clone(fixture.path.to_str().unwrap(), &stock_path).unwrap();
        let target = fixture.head.to_string();
        let stock = Command::new("git")
            .arg("-C")
            .arg(&stock_path)
            .args(["reset", &format!("--{mode}"), &target])
            .output()
            .unwrap();
        assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
        let (exit, reply) = json_in(&fixture.path, ["reset", &branch, &target, "--mode", mode]);
        assert_eq!(exit, 0, "{reply}");
        common::assert_success(&reply, "reset", "resetBranch");
        assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));

        for args in [["ls-files", "-s"], ["status", "--porcelain"]] {
            let stock = Command::new("git").arg("-C").arg(&stock_path).args(args).output().unwrap();
            let actual =
                Command::new("git").arg("-C").arg(&fixture.path).args(args).output().unwrap();
            assert!(stock.status.success());
            assert!(actual.status.success());
            assert_eq!(actual.stdout, stock.stdout, "mode={mode}");
        }
        assert_eq!(
            fs::read(fixture.path.join(TRACKED)).unwrap(),
            fs::read(stock_path.join(TRACKED)).unwrap()
        );
    }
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
fn revert_creates_inverse_commit() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let second = commit_second(&fixture);
    let (exit, reply) = json_in(&fixture.path, ["revert", &second.to_string()]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "revert", "revertCommitRecoverable");
    let new_oid = reply["result"]["data"]["commitOid"].as_str().unwrap();
    let commit = fixture.repo.find_commit(git2::Oid::from_str(new_oid).unwrap()).unwrap();
    assert_eq!(commit.parent_id(0).unwrap(), second);
    let content = fs::read_to_string(fixture.path.join(TRACKED)).unwrap();
    assert_eq!(content, "one\n");
}

#[test]
fn revert_abort_on_conflict_reports_conflict_and_restores_repository() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let second = commit_second(&fixture);
    let third = commit_tracked(&fixture, THIRD_CONTENT, THIRD_MESSAGE, second);

    let (exit, reply) =
        json_in(&fixture.path, ["revert", "--abort-on-conflict", &second.to_string()]);

    assert_eq!(exit, 5, "{reply}");
    common::assert_failure(&reply, "revert_conflict", "conflict");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains(&second.to_string()), "{message}");
    assert!(message.contains(TRACKED), "{message}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(third));
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert!(on_disk_conflicts(&fixture.repo).is_empty());
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), THIRD_CONTENT);
    assert!(fixture.repo.statuses(None).unwrap().is_empty());
}

#[test]
fn revert_abort_on_conflict_refuses_dirty_worktree_without_changing_it() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let second = commit_second(&fixture);
    fs::write(fixture.path.join(TRACKED), THIRD_CONTENT).unwrap();

    let (exit, reply) =
        json_in(&fixture.path, ["revert", "--abort-on-conflict", &second.to_string()]);

    assert_eq!(exit, 4, "{reply}");
    common::assert_failure(&reply, "revert_refused", "refused");
    assert!(reply["message"].as_str().unwrap().contains("clean index and working tree"));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(second));
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert!(on_disk_conflicts(&fixture.repo).is_empty());
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), THIRD_CONTENT);
}

#[test]
fn revert_no_commit_preserves_preexisting_staged_changes_like_git() {
    let gv = repository();
    let stock = repository();
    for candidate in [&gv, &stock] {
        configure_identity(&candidate.repo);
        commit_second(candidate);
        fs::write(candidate.path.join(OTHER_FILE), OTHER_CONTENT).unwrap();
        let mut index = candidate.repo.index().unwrap();
        index.add_path(Path::new(OTHER_FILE)).unwrap();
        index.write().unwrap();
    }
    let gv_head = gv.repo.head().unwrap().target().unwrap();
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["revert", "--no-commit", "HEAD"])
        .output()
        .unwrap();
    let (exit, reply) = json_in(&gv.path, ["revert", "--no-commit", "HEAD"]);

    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(gv.repo.head().unwrap().target(), Some(gv_head));
    let gv_status = Command::new("git")
        .arg("-C")
        .arg(&gv.path)
        .args(["status", "--porcelain=v1"])
        .output()
        .unwrap();
    let stock_status = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["status", "--porcelain=v1"])
        .output()
        .unwrap();
    assert_eq!(gv_status.stdout, stock_status.stdout);
    assert!(!stock_status.stdout.is_empty());
}

#[test]
fn revert_merge_without_mainline_matches_git_refusal_and_preserves_state() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(OTHER_BRANCH, &base, false).unwrap();
    let main = commit_second(&fixture);
    fs::write(fixture.path.join(OTHER_FILE), OTHER_CONTENT).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(OTHER_FILE)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let merge = fixture
        .repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            MERGE_MESSAGE,
            &tree,
            &[&fixture.repo.find_commit(main).unwrap(), &base],
        )
        .unwrap();
    drop(index);
    drop(tree);
    drop(base);
    let before = fs::read_to_string(fixture.path.join(TRACKED)).unwrap();
    let other_before = fs::read_to_string(fixture.path.join(OTHER_FILE)).unwrap();

    let git = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["revert", "--no-edit", &merge.to_string()])
        .output()
        .unwrap();
    let gv = gv_in(&fixture.path, ["revert", &merge.to_string()]);

    assert_eq!(git.status.code(), Some(GIT_MERGE_EXIT));
    assert_eq!(gv.status.code(), git.status.code());
    assert!(gv.stdout.is_empty());
    assert!(String::from_utf8_lossy(&git.stderr).contains("is a merge but no -m option was given"));
    assert!(String::from_utf8_lossy(&gv.stderr).contains("is a merge but no -m option was given"));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(merge));
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), before);
    assert_eq!(fs::read_to_string(fixture.path.join(OTHER_FILE)).unwrap(), other_before);
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
}

#[test]
fn conflicted_revert_matches_git_and_can_abort_or_continue() {
    let fixture = repository();
    let stock = repository();
    for candidate in [&fixture, &stock] {
        configure_identity(&candidate.repo);
        let second = commit_second(candidate);
        commit_tracked(candidate, THIRD_CONTENT, THIRD_MESSAGE, second);
    }
    let second = fixture.repo.head().unwrap().peel_to_commit().unwrap().parent_id(0).unwrap();
    let third = fixture.repo.head().unwrap().target().unwrap();
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["revert", "--no-edit", "HEAD~1"])
        .output()
        .unwrap();
    assert_eq!(stock_output.status.code(), Some(1));

    let (exit, reply) = json_in(&fixture.path, ["revert", &second.to_string()]);
    assert_eq!(exit, 5);
    common::assert_failure(&reply, "revert_conflict", "conflict");
    assert_eq!(fixture.repo.state(), stock.repo.state());
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Revert);
    let gv_conflicts = on_disk_conflicts(&fixture.repo);
    let stock_conflicts = on_disk_conflicts(&stock.repo);
    assert!(!stock_conflicts.is_empty());
    assert_eq!(gv_conflicts.len(), stock_conflicts.len());
    assert_eq!(gv_conflicts.len(), 1);
    for conflict in [&gv_conflicts[0], &stock_conflicts[0]] {
        assert!(conflict.ancestor.is_some());
        assert!(conflict.our.is_some());
        assert!(conflict.their.is_some());
    }
    let gv_content = fs::read_to_string(fixture.path.join(TRACKED)).unwrap();
    let stock_content = fs::read_to_string(stock.path.join(TRACKED)).unwrap();
    for marker in ["<<<<<<<", "=======", ">>>>>>>"] {
        assert!(gv_content.contains(marker));
        assert!(stock_content.contains(marker));
    }
    let (list_exit, list_reply) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(list_exit, 0);
    assert_eq!(list_reply["result"]["data"].as_array().unwrap().len(), 1);

    let (abort_exit, abort_reply) = json_in(&fixture.path, ["revert", "--abort"]);
    assert_eq!(abort_exit, 0);
    common::assert_success(&abort_reply, "revert", "abortRevert");
    assert_eq!(fixture.repo.head().unwrap().target().unwrap(), third);
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), THIRD_CONTENT);

    let (retry_exit, retry_reply) = json_in(&fixture.path, ["revert", &second.to_string()]);
    assert_eq!(retry_exit, 5);
    common::assert_failure(&retry_reply, "revert_conflict", "conflict");
    fs::write(fixture.path.join(TRACKED), RESOLVED_CONTENT).unwrap();
    let (stage_exit, stage_reply) = json_in(&fixture.path, ["stage", TRACKED]);
    assert_eq!(stage_exit, 0);
    assert_eq!(stage_reply["status"], "success");
    let (continue_exit, continue_reply) = json_in(&fixture.path, ["revert", "--continue"]);
    assert_eq!(continue_exit, 0);
    common::assert_success(&continue_reply, "revert", "continueRevert");
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert_ne!(fixture.repo.head().unwrap().target().unwrap(), third);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), RESOLVED_CONTENT);
}
