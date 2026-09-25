#![allow(dead_code)]
mod common;

use common::{gv_in, json_in, AUTHOR, EMAIL};
use std::fs;
use std::path::Path;

const SHARED_FILE: &str = "shared.txt";
const TOPIC_FILE_1: &str = "topic1.txt";
const TOPIC_FILE_2: &str = "topic2.txt";
const UPSTREAM_FILE: &str = "upstream.txt";
const BASE_MESSAGE: &str = "base";
const TOPIC1_MESSAGE: &str = "topic1";
const TOPIC2_MESSAGE: &str = "topic2";
const UPSTREAM_MESSAGE: &str = "upstream1";
const TOPIC_BRANCH: &str = "topic";
const UPSTREAM_BRANCH: &str = "upstream";
const UPSTREAM_REF: &str = "refs/heads/upstream";
const TOPIC_REF: &str = "refs/heads/topic";
const UNKNOWN_REVISION: &str = "0000000000000000000000000000000000000001";
const FILE_MODE: i32 = 0o100_644;

struct RebaseFixture {
    temp: tempfile::TempDir,
    path: std::path::PathBuf,
    repo: git2::Repository,
    topic1: git2::Oid,
    topic2: git2::Oid,
    upstream1: git2::Oid,
}

fn signature() -> git2::Signature<'static> {
    git2::Signature::now(AUTHOR, EMAIL).unwrap()
}

fn commit_on_head(
    repo: &git2::Repository,
    path: &Path,
    file: &str,
    content: &str,
    message: &str,
    parent: git2::Oid,
) -> git2::Oid {
    fs::write(path.join(file), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(file)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = signature();
    let parent_commit = repo.find_commit(parent).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent_commit]).unwrap()
}

fn build(conflicting: bool) -> RebaseFixture {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    fs::write(path.join(SHARED_FILE), "base\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(SHARED_FILE)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = signature();
    let base = repo.commit(Some("HEAD"), &signature, &signature, BASE_MESSAGE, &tree, &[]).unwrap();
    let base_commit = repo.find_commit(base).unwrap();
    repo.branch(TOPIC_BRANCH, &base_commit, false).unwrap();
    repo.branch(UPSTREAM_BRANCH, &base_commit, false).unwrap();
    repo.set_head(TOPIC_REF).unwrap();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    repo.checkout_head(Some(&mut checkout)).unwrap();

    let topic1 = if conflicting {
        commit_on_head(&repo, &path, SHARED_FILE, "topic-change\n", TOPIC1_MESSAGE, base)
    } else {
        commit_on_head(&repo, &path, TOPIC_FILE_1, "t1\n", TOPIC1_MESSAGE, base)
    };
    let topic2 = commit_on_head(&repo, &path, TOPIC_FILE_2, "t2\n", TOPIC2_MESSAGE, topic1);

    let base_tree = base_commit.tree().unwrap();
    let mut builder = repo.treebuilder(Some(&base_tree)).unwrap();
    if conflicting {
        let blob = repo.blob("upstream-change\n".as_bytes()).unwrap();
        builder.insert(SHARED_FILE, blob, FILE_MODE).unwrap();
    } else {
        let blob = repo.blob("up1\n".as_bytes()).unwrap();
        builder.insert(UPSTREAM_FILE, blob, FILE_MODE).unwrap();
    }
    let upstream_tree_oid = builder.write().unwrap();
    let upstream_tree = repo.find_tree(upstream_tree_oid).unwrap();
    let upstream1 = repo
        .commit(None, &signature, &signature, UPSTREAM_MESSAGE, &upstream_tree, &[&base_commit])
        .unwrap();
    repo.reference(UPSTREAM_REF, upstream1, true, "advance upstream").unwrap();
    drop(upstream_tree);
    drop(builder);
    drop(base_tree);
    drop(base_commit);
    drop(tree);

    RebaseFixture { temp, path, repo, topic1, topic2, upstream1 }
}

fn topic_tip(repo: &git2::Repository) -> git2::Oid {
    repo.find_branch(TOPIC_BRANCH, git2::BranchType::Local).unwrap().get().target().unwrap()
}

#[test]
fn rebase_plan_rejects_missing_upstream_argument() {
    let fixture = build(false);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "plan"]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn rebase_plan_refuses_an_unknown_upstream() {
    let fixture = build(false);
    let original_tip = topic_tip(&fixture.repo);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "plan", UNKNOWN_REVISION]);
    assert_eq!(exit, 3);
    common::assert_failure(&reply, "revision_not_found", "not_found");
    assert!(reply["message"].as_str().unwrap().contains(UNKNOWN_REVISION));
    assert_eq!(topic_tip(&fixture.repo), original_tip);
}

#[test]
fn rebase_run_refuses_an_unknown_upstream_before_rewriting_commits() {
    let fixture = build(false);
    let original_tip = topic_tip(&fixture.repo);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "run", UNKNOWN_REVISION]);
    assert_eq!(exit, 3);
    common::assert_failure(&reply, "revision_not_found", "not_found");
    assert!(reply["message"].as_str().unwrap().contains(UNKNOWN_REVISION));
    assert_eq!(topic_tip(&fixture.repo), original_tip);
}

#[test]
fn rebase_plan_lists_pending_pick_steps() {
    let fixture = build(false);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "plan", UPSTREAM_BRANCH]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "rebase.plan", "buildRebase");
    let steps = reply["result"]["data"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    for step in steps {
        assert_eq!(step["action"], "pick");
    }
}

#[test]
fn rebase_run_replays_topic_onto_moved_upstream_cleanly() {
    let fixture = build(false);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "rebase.run", "executeRebase");
    assert!(reply["result"]["data"]["pause"].is_null());
    assert_eq!(reply["result"]["data"]["appliedStepCount"], 2);

    let new_tip = topic_tip(&fixture.repo);
    assert_ne!(new_tip, fixture.topic2);
    let new_topic2 = fixture.repo.find_commit(new_tip).unwrap();
    assert_eq!(new_topic2.parent_count(), 1);
    let new_topic1 = new_topic2.parent(0).unwrap();
    assert_eq!(new_topic1.parent_count(), 1);
    assert_eq!(new_topic1.parent_id(0).unwrap(), fixture.upstream1);

    let tree = new_topic2.tree().unwrap();
    assert!(tree.get_path(Path::new(TOPIC_FILE_1)).is_ok());
    assert!(tree.get_path(Path::new(TOPIC_FILE_2)).is_ok());
    assert!(tree.get_path(Path::new(UPSTREAM_FILE)).is_ok());
}

#[test]
fn rebase_run_prints_human_readable_text() {
    let fixture = build(false);
    let output = gv_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("Applied 2 step(s)"), "{stdout}");
}

#[test]
fn rebase_run_conflict_then_conflicts_list_and_abort_restore_original_head() {
    let fixture = build(true);
    let original_tip = fixture.topic2;

    let (run_exit, run_reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(run_exit, 5);
    common::assert_failure(&run_reply, "rebase_conflict", "conflict");

    let (recoveries_exit, recoveries_reply) = json_in(&fixture.path, ["rebase", "recoveries"]);
    assert_eq!(recoveries_exit, 0);
    common::assert_success(&recoveries_reply, "rebase.recoveries", "rebaseRecoveries");
    let entries = recoveries_reply["result"]["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry["kind"], "available");
    assert_eq!(entry["value"]["phase"], "conflict");
    assert_eq!(entry["value"]["canContinue"], true);
    assert_eq!(entry["value"]["canAbort"], true);
    let sequencer_path = entry["value"]["execution"]["pause"]["sequencerPath"].as_str().unwrap();

    let (conflicts_exit, conflicts_reply) =
        json_in(Path::new(sequencer_path), ["conflicts", "list"]);
    assert_eq!(conflicts_exit, 0);
    common::assert_success(&conflicts_reply, "conflicts.list", "mergeConflicts");
    let conflicts = conflicts_reply["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["path"], SHARED_FILE);

    let (abort_exit, abort_reply) = json_in(&fixture.path, ["rebase", "abort"]);
    assert_eq!(abort_exit, 0);
    common::assert_success(&abort_reply, "rebase.abort", "abortRebase");
    assert_eq!(abort_reply["result"]["data"]["phase"], "aborted");
    assert_eq!(abort_reply["result"]["data"]["canContinue"], false);
    assert_eq!(abort_reply["result"]["data"]["canAbort"], false);

    assert_eq!(topic_tip(&fixture.repo), original_tip);

    let (final_exit, final_reply) = json_in(&fixture.path, ["rebase", "recoveries"]);
    assert_eq!(final_exit, 0);
    let final_entries = final_reply["result"]["data"]["entries"].as_array().unwrap();
    assert_eq!(final_entries.len(), 1);
    assert_eq!(final_entries[0]["value"]["phase"], "aborted");
    assert_eq!(final_entries[0]["value"]["canContinue"], false);
    assert_eq!(final_entries[0]["value"]["canAbort"], false);
}

#[test]
fn rebase_plan_and_run_refuse_a_second_paused_rebase() {
    let fixture = build(true);
    let original_tip = topic_tip(&fixture.repo);
    let (first_exit, first_reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(first_exit, 5);
    common::assert_failure(&first_reply, "rebase_conflict", "conflict");

    for command in ["plan", "run"] {
        let (exit, reply) = json_in(&fixture.path, ["rebase", command, UPSTREAM_BRANCH]);
        assert_eq!(exit, 4);
        common::assert_failure(&reply, "rebase_in_progress", "refused");
    }
    let (exit, reply) = json_in(&fixture.path, ["rebase", "recoveries"]);
    assert_eq!(exit, 0);
    let entries = reply["result"]["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(topic_tip(&fixture.repo), original_tip);

    let (abort_exit, abort_reply) = json_in(&fixture.path, ["rebase", "abort"]);
    assert_eq!(abort_exit, 0);
    common::assert_success(&abort_reply, "rebase.abort", "abortRebase");
    let (plan_exit, plan_reply) = json_in(&fixture.path, ["rebase", "plan", UPSTREAM_BRANCH]);
    assert_eq!(plan_exit, 0);
    common::assert_success(&plan_reply, "rebase.plan", "buildRebase");
}

#[test]
fn rebase_continue_and_abort_without_a_paused_rebase_are_refused() {
    let fixture = build(false);
    let (continue_exit, continue_reply) = json_in(&fixture.path, ["rebase", "continue"]);
    assert_eq!(continue_exit, 2);
    common::assert_failure(&continue_reply, "validation", "invalid_input");

    let (abort_exit, abort_reply) = json_in(&fixture.path, ["rebase", "abort"]);
    assert_eq!(abort_exit, 2);
    common::assert_failure(&abort_reply, "validation", "invalid_input");
}
