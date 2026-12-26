use crate::common;

use crate::common::commit_path;
use common::{AUTHOR, EMAIL, TRACKED, assert_failure, assert_success, json_in};
use git2::{Repository, RepositoryState, build::CheckoutBuilder};
use std::path::Path;
#[cfg(unix)]
use std::process::Command;

const OURS: &str = "ours";
const THEIRS: &str = "theirs";

#[test]
fn merge_cleanup_creates_merge_commit_and_removes_branch() {
    let (fixture, _, theirs) = conflicting();
    let (exit, reply) = json_in(&fixture.path, ["merge", "start", THEIRS, "--cleanup"]);
    assert_ne!(exit, 0, "{reply}");
    assert!(fixture.repo.find_branch(THEIRS, git2::BranchType::Local).is_ok());
    let (exit, resolved) = json_in(&fixture.path, ["conflicts", "resolve", TRACKED, "--ours"]);
    assert_eq!(exit, 0, "{resolved}");
    let (exit, reply) = json_in(&fixture.path, ["merge", "continue"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["data"]["cleanup"]["branchDeleted"], true);
    assert!(fixture.repo.find_branch(THEIRS, git2::BranchType::Local).is_err());
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_count(), 2);
    assert_eq!(head.parent_id(1).unwrap(), theirs);
}

#[test]
fn merge_ff_only_fast_forwards_and_refuses_a_diverged_history() {
    let fixture = common::repository();
    let original_branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(THEIRS, &base, false).unwrap();
    fixture.repo.set_head("refs/heads/theirs").unwrap();
    let tip = commit_file(&fixture.repo, THEIRS_CONTENT, THEIRS);
    fixture.repo.set_head(&original_branch).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    assert_ne!(fixture.repo.head().unwrap().target(), Some(tip));
    let (exit, reply) = json_in(&fixture.path, ["merge", "start", THEIRS, "--ff-only"]);
    assert_eq!(exit, 0, "{reply}");
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.id(), tip);
    assert_eq!(head.parent_count(), 1);

    let (diverged, ours, _) = conflicting();
    let (exit, reply) = json_in(&diverged.path, ["merge", "start", THEIRS, "--ff-only"]);
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "branch_fast_forward_refused", "refused");
    assert_eq!(diverged.repo.head().unwrap().target(), Some(ours));
    assert_eq!(diverged.repo.state(), RepositoryState::Clean);
}

#[test]
fn merge_carry_keeps_local_changes_across_the_merge() {
    let fixture = common::repository();
    let original_branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(THEIRS, &base, false).unwrap();
    fixture.repo.set_head("refs/heads/theirs").unwrap();
    let tip = commit_file(&fixture.repo, THEIRS_CONTENT, THEIRS);
    fixture.repo.set_head(&original_branch).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    test_support::configure_identity(&fixture.repo, AUTHOR, EMAIL);
    std::fs::write(fixture.path.join("local.txt"), "local").unwrap();
    let (exit, reply) =
        json_in(&fixture.path, ["merge", "start", THEIRS, "--carry", "--include-untracked"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(tip));
    assert_eq!(std::fs::read_to_string(fixture.path.join("local.txt")).unwrap(), "local");
}

#[test]
fn merge_abort_never_cleans_up_recorded_branch() {
    let (fixture, _, _) = conflicting();
    let (exit, _) = json_in(&fixture.path, ["merge", "start", THEIRS, "--cleanup"]);
    assert_ne!(exit, 0);
    let (exit, reply) = json_in(&fixture.path, ["merge", "abort"]);
    assert_eq!(exit, 0, "{reply}");
    assert!(fixture.repo.find_branch(THEIRS, git2::BranchType::Local).is_ok());
    assert_eq!(reply["result"]["data"]["cleanup"]["branchDeleted"], false);
}

#[test]
fn merge_cleanup_rejects_tags_and_the_current_branch() {
    let fixture = common::repository();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.tag_lightweight("v1", head.as_object(), false).unwrap();
    fixture.repo.reference("refs/remotes/origin/topic", head.id(), false, "test").unwrap();
    let (exit, tagged) = json_in(&fixture.path, ["merge", "start", "v1", "--cleanup"]);
    assert_ne!(exit, 0, "{tagged}");
    let (exit, remote) = json_in(&fixture.path, ["merge", "start", "origin/topic", "--cleanup"]);
    assert_ne!(exit, 0, "{remote}");
    let current = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let (exit, current_reply) = json_in(&fixture.path, ["merge", "start", &current, "--cleanup"]);
    assert_ne!(exit, 0, "{current_reply}");
    assert!(fixture.repo.find_branch(&current, git2::BranchType::Local).is_ok());
}

fn linked_merge_fixture() -> (common::Fixture, std::path::PathBuf) {
    linked_merge_fixture_at("finished-branch")
}

fn linked_merge_fixture_at(name: &str) -> (common::Fixture, std::path::PathBuf) {
    let fixture = common::repository();
    let linked = fixture.temp.path().join(name);
    let output = test_support::git_command(&fixture.path)
        .args(["worktree", "add", "-b", THEIRS])
        .arg(&linked)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let linked_repo = Repository::open(&linked).unwrap();
    commit_file(&linked_repo, THEIRS_CONTENT, THEIRS);
    (fixture, linked)
}

#[test]
fn merge_cleanup_dirty_linked_worktree_keeps_branch_after_merge() {
    let (fixture, linked) = linked_merge_fixture();
    Repository::open(&linked)
        .unwrap()
        .config()
        .unwrap()
        .set_str("status.showUntrackedFiles", "no")
        .unwrap();
    std::fs::write(linked.join("untracked.txt"), "keep\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["merge", "start", THEIRS, "--cleanup"]);
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "worktree_remove_dirty", "refused");
    assert!(linked.join("untracked.txt").exists());
    assert!(fixture.repo.find_branch(THEIRS, git2::BranchType::Local).is_ok());
    assert_eq!(
        fixture.repo.head().unwrap().target(),
        Some(Repository::open(&linked).unwrap().head().unwrap().target().unwrap())
    );
}

#[test]
fn merge_cleanup_refuses_another_worktree_operation_before_removal() {
    let (fixture, linked) = linked_merge_fixture();
    let busy = fixture.temp.path().join("busy-worktree");
    let output = test_support::git_command(&fixture.path)
        .args(["worktree", "add", "-b", "busy"])
        .arg(&busy)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let busy_repo = Repository::open(&busy).unwrap();
    let theirs_tip = fixture
        .repo
        .find_branch(THEIRS, git2::BranchType::Local)
        .unwrap()
        .get()
        .peel_to_commit()
        .unwrap()
        .id();
    std::fs::write(busy_repo.path().join("MERGE_HEAD"), format!("{theirs_tip}\n")).unwrap();
    assert_eq!(busy_repo.state(), RepositoryState::Merge);
    let (exit, reply) = json_in(&fixture.path, ["merge", "start", THEIRS, "--cleanup"]);
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "branch_mutation_refused", "refused");
    assert!(linked.exists());
    assert!(fixture.repo.find_branch(THEIRS, git2::BranchType::Local).is_ok());
}
const OURS_CONTENT: &str = "ours\n";
const THEIRS_CONTENT: &str = "theirs\n";
const STRUCTURAL_PATH: &str = "sample.rs";
#[cfg(unix)]
const SCRIPT_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../git-engine/tests/fixtures/body-shim.sh");

#[cfg(unix)]
fn merge_hook_fixture() -> (common::Fixture, std::path::PathBuf, std::path::PathBuf) {
    let fixture = common::repository();
    let original_branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(THEIRS, &base, false).unwrap();
    fixture.repo.set_head(&format!("refs/heads/{THEIRS}")).unwrap();
    commit_file(&fixture.repo, THEIRS_CONTENT, THEIRS);
    fixture.repo.set_head(&original_branch).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    test_support::configure_identity(&fixture.repo, AUTHOR, EMAIL);
    let hooks = fixture.temp.path().join("caller-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-merge-commit");
    let mut body = hook.as_os_str().to_os_string();
    body.push(".body");
    std::fs::write(
        body,
        "#!/bin/sh\nprintf '%s\\n' \"$GIT_CONFIG_COUNT\" >> \"$GITVANE_HOOK_TRACE\"\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(SCRIPT_SHIM, &hook).unwrap();
    let trace = fixture.temp.path().join("merge-hook-trace");
    drop(base);
    (fixture, hooks, trace)
}

#[cfg(unix)]
#[test]
fn merge_honours_caller_hooks_and_config_like_git() {
    let (stock_fixture, stock_hooks, stock_trace) = merge_hook_fixture();
    let stock = test_support::git_command(&stock_fixture.path)
        .args(["merge", "--no-ff", "-m", "caller merge", THEIRS])
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", &stock_hooks)
        .env("GITVANE_HOOK_TRACE", &stock_trace)
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let (gv_fixture, gv_hooks, gv_trace) = merge_hook_fixture();
    let gv = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&gv_fixture.path)
        .args(["merge", "start", THEIRS, "--no-ff", "-m", "caller merge"])
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", &gv_hooks)
        .env("GITVANE_HOOK_TRACE", &gv_trace)
        .output()
        .unwrap();
    assert!(gv.status.success(), "{}", String::from_utf8_lossy(&gv.stderr));
    assert_eq!(
        std::fs::read_to_string(gv_trace).unwrap(),
        std::fs::read_to_string(stock_trace).unwrap()
    );
    assert_eq!(gv_fixture.repo.head().unwrap().peel_to_commit().unwrap().parent_count(), 2);
}

fn structural_source(side: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../git-engine/tests/fixtures/stack_restack_source/rs_adjacent_functions")
        .join(format!("{side}.rs"));
    std::fs::read_to_string(path).unwrap()
}

fn commit_structural_file(repo: &Repository, content: &str) {
    test_support::commit_path(repo, STRUCTURAL_PATH, content, "structural", &common::signature());
}

#[test]
fn gv_merge_defaults_to_structural_resolution_and_leaves_other_conflicts() {
    let fixture = common::repository();
    commit_structural_file(&fixture.repo, &structural_source("base"));
    let original_head = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let base = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.branch(THEIRS, &base, false).unwrap();
    commit_structural_file(&fixture.repo, &structural_source("ours"));
    commit_file(&fixture.repo, OURS_CONTENT, OURS);
    fixture.repo.set_head(&format!("refs/heads/{THEIRS}")).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_structural_file(&fixture.repo, &structural_source("theirs"));
    commit_file(&fixture.repo, THEIRS_CONTENT, THEIRS);
    fixture.repo.set_head(&original_head).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["merge", "start", THEIRS]);
    assert_eq!(exit, 5, "{reply}");
    assert_eq!(reply["status"], "failure");
    assert_eq!(
        reply["result"]["data"]["structurallyResolvedPaths"],
        serde_json::json!([STRUCTURAL_PATH])
    );
    let index = refreshed_index(&fixture.repo);
    let conflicts = index.conflicts().unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].our.as_ref().unwrap().path, TRACKED.as_bytes());
    assert_eq!(
        std::fs::read_to_string(fixture.path.join(STRUCTURAL_PATH)).unwrap(),
        structural_source("expected")
    );
    let (exit, listed) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["result"]["structurallyResolvedPaths"], serde_json::json!([STRUCTURAL_PATH]));
    assert_eq!(listed["result"]["data"].as_array().unwrap().len(), 1);
    let rendered = common::gv_in(&fixture.path, ["conflicts", "list"]);
    assert!(rendered.status.success());
    assert!(String::from_utf8_lossy(&rendered.stdout).contains("Structurally resolved\nsample.rs"));
}

fn commit_file(repo: &Repository, content: &str, message: &str) -> git2::Oid {
    commit_path(repo, TRACKED, content, message)
}

fn refreshed_index(repo: &Repository) -> git2::Index {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index
}

pub(super) fn conflicting() -> (common::Fixture, git2::Oid, git2::Oid) {
    let fixture = common::repository();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(THEIRS, &base, false).unwrap();
    fixture.repo.branch(OURS, &base, false).unwrap();
    fixture.repo.set_head(&format!("refs/heads/{OURS}")).unwrap();
    let ours = commit_file(&fixture.repo, OURS_CONTENT, OURS);
    fixture.repo.set_head(&format!("refs/heads/{THEIRS}")).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    let theirs = commit_file(&fixture.repo, THEIRS_CONTENT, THEIRS);
    fixture.repo.set_head(&format!("refs/heads/{OURS}")).unwrap();
    fixture.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    test_support::configure_identity(&fixture.repo, AUTHOR, EMAIL);
    let mut config = fixture.repo.config().unwrap();
    config.set_str("core.editor", "false").unwrap();
    drop(base);
    (fixture, ours, theirs)
}

#[test]
fn gv_merge_conflict_message_lists_the_conflicted_path() {
    let (fixture, _, _) = conflicting();
    let (exit, started) = json_in(&fixture.path, ["merge", "start", THEIRS]);
    assert_eq!(exit, 5, "{started}");
    assert_failure(&started, "merge_conflict", "conflict");
    let message = started["message"].as_str().unwrap();
    assert!(message.contains(TRACKED), "{message}");
}

#[test]
fn gv_merge_conflict_resolve_continue_records_both_parents_and_default_message() {
    let (fixture, ours, theirs) = conflicting();
    let (exit, started) = json_in(&fixture.path, ["merge", "start", THEIRS]);
    assert_eq!(exit, 5, "{started}");
    assert_failure(&started, "merge_conflict", "conflict");
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    let index = refreshed_index(&fixture.repo);
    let conflicts: Vec<_> = index.conflicts().unwrap().map(Result::unwrap).collect();
    assert_eq!(conflicts.len(), 1);
    assert!(conflicts[0].ancestor.is_some());
    assert!(conflicts[0].our.is_some());
    assert!(conflicts[0].their.is_some());
    let merge_message = std::fs::read_to_string(fixture.repo.path().join("MERGE_MSG")).unwrap();
    assert!(merge_message.starts_with("Merge branch 'theirs'"));
    let (exit, resolved) = json_in(&fixture.path, ["conflicts", "resolve", TRACKED, "--ours"]);
    assert_eq!(exit, 0, "{resolved}");
    assert!(!refreshed_index(&fixture.repo).has_conflicts());
    let (exit, continued) = json_in(&fixture.path, ["merge", "continue"]);
    assert_eq!(exit, 0, "{continued}");
    assert_success(&continued, "merge.continue", "continueMerge");
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.parent_id(0).unwrap(), ours);
    assert_eq!(commit.parent_id(1).unwrap(), theirs);
    assert_eq!(commit.message().unwrap().lines().next(), merge_message.lines().next());
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
}

fn compare_merge_message_with_stock_git(cleanup: Option<&str>) {
    let (gv_fixture, _, _) = conflicting();
    let (git_fixture, _, _) = conflicting();
    if let Some(mode) = cleanup {
        gv_fixture.repo.config().unwrap().set_str("commit.cleanup", mode).unwrap();
        git_fixture.repo.config().unwrap().set_str("commit.cleanup", mode).unwrap();
    }
    for fixture in [&gv_fixture, &git_fixture] {
        let (exit, started) = json_in(&fixture.path, ["merge", "start", THEIRS]);
        assert_eq!(exit, 5, "{started}");
        assert_failure(&started, "merge_conflict", "conflict");
        let (exit, resolved) = json_in(&fixture.path, ["conflicts", "resolve", TRACKED, "--ours"]);
        assert_eq!(exit, 0, "{resolved}");
    }
    let (exit, continued) = json_in(&gv_fixture.path, ["merge", "continue"]);
    assert_eq!(exit, 0, "{continued}");
    let stock_continue = match cleanup {
        Some("whitespace") => ["commit", "--no-edit"],
        _ => ["merge", "--continue"],
    };
    let stock = test_support::git_command(&git_fixture.path)
        .args(stock_continue)
        .env("GIT_EDITOR", ":")
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let actual = gv_fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let expected = git_fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(actual.message().unwrap(), expected.message().unwrap());
    match cleanup {
        None | Some("strip") => assert!(!actual.message().unwrap().contains("# Conflicts:")),
        Some("whitespace") => assert!(actual.message().unwrap().contains("# Conflicts:")),
        Some(other) => panic!("unexpected cleanup mode: {other}"),
    }
}

#[test]
fn gv_merge_continue_matches_stock_git_message_and_cleanup_config() {
    compare_merge_message_with_stock_git(None);
    compare_merge_message_with_stock_git(Some("strip"));
    compare_merge_message_with_stock_git(Some("whitespace"));
}

#[test]
fn gv_merge_start_rejects_an_existing_merge_with_nonzero_exit() {
    let (fixture, _, _) = conflicting();
    let (exit, started) = json_in(&fixture.path, ["merge", "start", THEIRS]);
    assert_eq!(exit, 5, "{started}");
    let (exit, failed) = json_in(&fixture.path, ["merge", "start", THEIRS]);
    assert_ne!(exit, 0, "{failed}");
    assert_failure(&failed, "validation", "invalid_input");
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
}

#[test]
fn gv_merge_ignores_inherited_repository_location_variables() {
    let (fixture, _, _) = conflicting();
    let other = common::repository();
    let other_head = other.repo.head().unwrap().target();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["merge", "start", THEIRS, "--json", "--repo"])
        .arg(&fixture.path)
        .env("GIT_DIR", other.repo.path())
        .env("GIT_WORK_TREE", &other.path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5));
    let started: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&started, "merge_conflict", "conflict");
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    assert_eq!(other.repo.head().unwrap().target(), other_head);
}

#[test]
fn gv_conflicts_resolve_rejects_external_index_without_writing_either_index() {
    let (fixture, _, _) = conflicting();
    let (exit, reply) = json_in(&fixture.path, ["merge", "start", THEIRS]);
    assert_eq!(exit, 5, "{reply}");
    let default = fixture.repo.path().join("index");
    let alternate = fixture.temp.path().join("alternate-index");
    let before = std::fs::read(&default).unwrap();
    std::fs::write(&alternate, &before).unwrap();
    assert!(refreshed_index(&fixture.repo).has_conflicts());

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .env("GIT_INDEX_FILE", &alternate)
        .args(["conflicts", "resolve", TRACKED, "--ours", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "validation", "invalid_input");
    assert_eq!(std::fs::read(default).unwrap(), before);
    assert_eq!(std::fs::read(alternate).unwrap(), before);
    assert!(refreshed_index(&fixture.repo).has_conflicts());
}

#[test]
fn gv_merge_abort_restores_head_index_and_worktree() {
    let (fixture, ours, _) = conflicting();
    let before_index = refreshed_index(&fixture.repo).write_tree().unwrap();
    let (exit, started) = json_in(&fixture.path, ["merge", "start", THEIRS]);
    assert_eq!(exit, 5, "{started}");
    let (exit, aborted) = json_in(&fixture.path, ["merge", "abort"]);
    assert_eq!(exit, 0, "{aborted}");
    assert_success(&aborted, "merge.abort", "abortMerge");
    assert_eq!(aborted["result"]["data"]["status"], "aborted");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(ours));
    assert_eq!(refreshed_index(&fixture.repo).write_tree().unwrap(), before_index);
    assert_eq!(std::fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), OURS_CONTENT);
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
}

#[test]
fn gv_merge_continue_finishes_a_conflict_started_by_stock_git() {
    let (fixture, ours, theirs) = conflicting();
    let output = test_support::git_command(&fixture.path)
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
    assert_success(&continued, "merge.continue", "continueMerge");
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.parent_id(0).unwrap(), ours);
    assert_eq!(commit.parent_id(1).unwrap(), theirs);
}
