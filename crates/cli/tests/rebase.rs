#![allow(dead_code)]
use crate::common;

use common::{AUTHOR, EMAIL, gv_in, json_in};
use std::fs;
use std::path::Path;
use std::process::Command;

const SHARED_FILE: &str = "shared.txt";
const TOPIC_FILE_1: &str = "topic1.txt";
const TOPIC_FILE_2: &str = "topic2.txt";
const UPSTREAM_FILE: &str = "upstream.txt";
const COLLISION_CONTENT: &str = "untracked collision\n";
const REBASE_REFUSAL_EXIT_CODE: i32 = 1;
const REBASE_CONFLICT_EXIT_CODE: i32 = 5;
const EXPECTED_TOPIC_REPLAY_COUNT: u32 = 2;
const BASE_MESSAGE: &str = "base";
const TOPIC1_MESSAGE: &str = "topic1";
const TOPIC2_MESSAGE: &str = "topic2";
const UPSTREAM_MESSAGE: &str = "upstream1";
const REWRITTEN_BASE_MESSAGE: &str = "rewritten base";
const TOPIC_BRANCH: &str = "topic";
const UPSTREAM_BRANCH: &str = "upstream";
const UPSTREAM_REF: &str = "refs/heads/upstream";
const TOPIC_REF: &str = "refs/heads/topic";
const UNKNOWN_REVISION: &str = "0000000000000000000000000000000000000001";
const FILE_MODE: i32 = 0o100_644;
const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const SIGNING_KEY: &str = "commit.gpgsign";
const REBASE_BACKEND_KEY: &str = "rebase.backend";
const GIT_EDITOR: &str = "GIT_EDITOR";
const FAILING_EDITOR: &str = "false";
const NON_UTF8_SUBJECT: &[u8] = b"non-utf8-\xff-subject\n";
const LOSSY_SUBJECT: &str = "non-utf8-\u{fffd}-subject";
#[cfg(unix)]
const SCRIPT_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../git-engine/tests/fixtures/body-shim.sh");

#[cfg(unix)]
#[test]
fn native_rebase_honors_command_scope_hook_like_git() {
    let fixture = build(false);
    let hooks = fixture.temp.path().join("caller-hooks");
    fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-rebase");
    let mut body = hook.as_os_str().to_os_string();
    body.push(".body");
    fs::write(body, "#!/bin/sh\nprintf 'called\\n' >> \"$GITVANE_HOOK_TRACE\"\nexit 1\n").unwrap();
    std::os::unix::fs::symlink(SCRIPT_SHIM, hook).unwrap();
    let trace = fixture.temp.path().join("hook-trace");
    let stock = Command::new("git")
        .args(["rebase", UPSTREAM_BRANCH])
        .current_dir(&fixture.path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", &hooks)
        .env("GITVANE_HOOK_TRACE", &trace)
        .output()
        .unwrap();
    assert!(!stock.status.success());
    assert_eq!(fs::read_to_string(&trace).unwrap(), "called\n");
    let gv = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["rebase", "run", UPSTREAM_BRANCH, "--repo"])
        .arg(&fixture.path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", &hooks)
        .env("GITVANE_HOOK_TRACE", &trace)
        .output()
        .unwrap();
    assert!(!gv.status.success());
    assert_eq!(fs::read_to_string(trace).unwrap(), "called\ncalled\n");
}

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
    let mut config = repo.config().unwrap();
    config.set_str(USER_NAME_KEY, AUTHOR).unwrap();
    config.set_str(USER_EMAIL_KEY, EMAIL).unwrap();
    config.set_bool(SIGNING_KEY, false).unwrap();
    config.set_str(REBASE_BACKEND_KEY, "merge").unwrap();
    drop(config);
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

fn on_disk_conflicts(repo: &git2::Repository) -> Vec<git2::IndexConflict> {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index.conflicts().unwrap().collect::<Result<Vec<_>, _>>().unwrap()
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
    for (step, oid) in steps.iter().zip([fixture.topic1, fixture.topic2]) {
        assert_eq!(step["action"], "pick");
        assert_eq!(step["commitOid"], oid.to_string());
        let stock = Command::new("git")
            .arg("-C")
            .arg(&fixture.path)
            .args(["log", "-1", "--format=%s", &oid.to_string()])
            .output()
            .unwrap();
        assert!(stock.status.success());
        let subject = String::from_utf8(stock.stdout).unwrap();
        assert_eq!(step["message"], subject.trim_end_matches('\n'));
    }
    let plain = gv_in(&fixture.path, ["rebase", "plan", UPSTREAM_BRANCH]);
    assert!(plain.status.success());
    let output = String::from_utf8(plain.stdout).unwrap();
    assert!(output.contains(&format!("{}  {TOPIC1_MESSAGE}", fixture.topic1)));
    assert!(output.contains(&format!("{}  {TOPIC2_MESSAGE}", fixture.topic2)));
}

#[test]
fn rebase_plan_displays_non_utf8_subject_lossily() {
    let fixture = build(false);
    let odb = fixture.repo.odb().unwrap();
    let original = odb.read(fixture.topic2).unwrap();
    let separator = b"\n\n";
    let position = original
        .data()
        .windows(separator.len())
        .position(|window| window == separator)
        .expect("commit has a header and message separator");
    let mut bytes = original.data()[..position + separator.len()].to_vec();
    bytes.extend_from_slice(NON_UTF8_SUBJECT);
    let oid = odb.write(git2::ObjectType::Commit, &bytes).unwrap();
    fixture.repo.reference(TOPIC_REF, oid, true, "non-UTF-8 subject").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["rebase", "plan", UPSTREAM_BRANCH]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "rebase.plan", "buildRebase");
    let steps = reply["result"]["data"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[1]["commitOid"], oid.to_string());
    assert_eq!(steps[1]["message"], LOSSY_SUBJECT);

    let plain = gv_in(&fixture.path, ["rebase", "plan", UPSTREAM_BRANCH]);
    assert!(plain.status.success());
    let output = String::from_utf8(plain.stdout).unwrap();
    assert!(output.contains(&format!("{oid}  {LOSSY_SUBJECT}")));
}

#[test]
fn rebase_run_replays_topic_onto_moved_upstream_cleanly() {
    let fixture = build(false);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "rebase.run", "runNativeRebase");
    assert!(reply["result"]["data"]["pause"].is_null());
    assert_eq!(reply["result"]["data"]["appliedStepCount"], EXPECTED_TOPIC_REPLAY_COUNT);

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
fn rebase_run_onto_rewritten_base_replays_only_topic_commits() {
    let fixture = build(false);
    let old_base = fixture.repo.find_commit(fixture.topic1).unwrap().parent_id(0).unwrap();
    let upstream = fixture.repo.find_commit(fixture.upstream1).unwrap();
    let signature = signature();
    let rewritten_base = fixture
        .repo
        .commit(
            None,
            &signature,
            &signature,
            REWRITTEN_BASE_MESSAGE,
            &upstream.tree().unwrap(),
            &[],
        )
        .unwrap();
    fixture.repo.reference(UPSTREAM_REF, rewritten_base, true, "rewrite upstream").unwrap();

    let (plan_exit, plan_reply) = json_in(&fixture.path, ["rebase", "plan", UPSTREAM_BRANCH]);
    assert_ne!(plan_exit, 0);
    common::assert_failure(&plan_reply, "rebase", "internal");
    assert_eq!(topic_tip(&fixture.repo), fixture.topic2);

    let old_base_text = old_base.to_string();
    let (exit, reply) = json_in(
        &fixture.path,
        ["rebase", "run", "--onto", UPSTREAM_BRANCH, old_base_text.as_str()],
    );
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "rebase.run", "runNativeRebase");
    assert_eq!(reply["result"]["data"]["appliedStepCount"], EXPECTED_TOPIC_REPLAY_COUNT);

    let new_tip = topic_tip(&fixture.repo);
    let new_topic2 = fixture.repo.find_commit(new_tip).unwrap();
    let new_topic1 = new_topic2.parent(0).unwrap();
    assert_eq!(new_topic2.message().unwrap(), TOPIC2_MESSAGE);
    assert_eq!(new_topic1.message().unwrap(), TOPIC1_MESSAGE);
    assert_eq!(new_topic1.parent_id(0).unwrap(), rewritten_base);
    assert_eq!(new_topic1.parent_count(), 1);
    let tree = new_topic2.tree().unwrap();
    assert!(tree.get_path(Path::new(TOPIC_FILE_1)).is_ok());
    assert!(tree.get_path(Path::new(TOPIC_FILE_2)).is_ok());
    assert!(tree.get_path(Path::new(UPSTREAM_FILE)).is_ok());
}

#[test]
fn rebase_run_onto_refuses_unknown_newbase_before_rewriting_commits() {
    let fixture = build(false);
    let original_tip = topic_tip(&fixture.repo);
    let (exit, reply) =
        json_in(&fixture.path, ["rebase", "run", "--onto", UNKNOWN_REVISION, UPSTREAM_BRANCH]);
    assert_eq!(exit, 3);
    common::assert_failure(&reply, "revision_not_found", "not_found");
    assert_eq!(topic_tip(&fixture.repo), original_tip);
}

#[test]
fn clean_rebase_matches_git_refs_and_exit_status() {
    let stock = build(false);
    let gv = build(false);
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["rebase", UPSTREAM_BRANCH])
        .output()
        .unwrap();
    let gv_output = gv_in(&gv.path, ["rebase", "run", UPSTREAM_BRANCH]);

    assert!(stock_output.status.success(), "{}", String::from_utf8_lossy(&stock_output.stderr));
    assert_eq!(gv_output.status.code(), stock_output.status.code());
    let stock_refs = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["for-each-ref", "--format=%(refname)"])
        .output()
        .unwrap();
    let gv_refs = Command::new("git")
        .arg("-C")
        .arg(&gv.path)
        .args(["for-each-ref", "--format=%(refname)"])
        .output()
        .unwrap();
    assert!(stock_refs.status.success());
    assert!(gv_refs.status.success());
    assert!(!stock_refs.stdout.is_empty());
    assert_eq!(gv_refs.stdout, stock_refs.stdout);
}

#[test]
fn rebase_ignores_inherited_repository_location() {
    let fixture = build(false);
    let other = build(false);
    let other_head = topic_tip(&other.repo);

    let (exit, reply) = common::json_in_with_git_location(
        &fixture.path,
        &other.path,
        ["rebase", "run", UPSTREAM_BRANCH],
    );

    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "rebase.run", "runNativeRebase");
    assert_ne!(topic_tip(&fixture.repo), fixture.topic2);
    assert_eq!(topic_tip(&other.repo), other_head);
}

#[test]
fn rebase_untracked_checkout_collision_matches_git_refusal() {
    let git_fixture = build(false);
    let gv_fixture = build(false);
    let git_index = fs::read(git_fixture.repo.path().join("index")).unwrap();
    let gv_index = fs::read(gv_fixture.repo.path().join("index")).unwrap();
    fs::write(git_fixture.path.join(UPSTREAM_FILE), COLLISION_CONTENT).unwrap();
    fs::write(gv_fixture.path.join(UPSTREAM_FILE), COLLISION_CONTENT).unwrap();

    let git_output = Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["rebase", UPSTREAM_BRANCH])
        .output()
        .unwrap();
    let gv_output = gv_in(&gv_fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);

    assert_ne!(git_output.status.code(), Some(0));
    assert_eq!(gv_output.status.code(), Some(common::REFUSED_EXIT));
    let (json_exit, json_reply) = json_in(&gv_fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(json_exit, common::REFUSED_EXIT, "{json_reply}");
    common::assert_failure(&json_reply, "rebase_checkout_collision", "refused");
    assert_eq!(topic_tip(&git_fixture.repo), git_fixture.topic2);
    assert_eq!(topic_tip(&gv_fixture.repo), gv_fixture.topic2);
    assert_eq!(fs::read(git_fixture.repo.path().join("index")).unwrap(), git_index);
    assert_eq!(fs::read(gv_fixture.repo.path().join("index")).unwrap(), gv_index);
    assert_eq!(
        fs::read_to_string(git_fixture.path.join(UPSTREAM_FILE)).unwrap(),
        COLLISION_CONTENT
    );
    assert_eq!(fs::read_to_string(gv_fixture.path.join(UPSTREAM_FILE)).unwrap(), COLLISION_CONTENT);
    assert!(!git_engine::native_rebase_in_progress(git_fixture.path.to_str().unwrap()).unwrap());
    assert!(!git_engine::native_rebase_in_progress(gv_fixture.path.to_str().unwrap()).unwrap());
    let recoveries = git_engine::list_rebase_recoveries(gv_fixture.path.to_str().unwrap()).unwrap();
    assert_eq!(recoveries.entries.len(), 0);
}

#[test]
fn rebase_reports_only_commits_actually_replayed() {
    let fixture = build(false);
    let upstream = fixture.repo.find_commit(fixture.upstream1).unwrap();
    let upstream_tree = upstream.tree().unwrap();
    let mut builder = fixture.repo.treebuilder(Some(&upstream_tree)).unwrap();
    let duplicate = fixture.repo.blob(b"t1\n").unwrap();
    builder.insert(TOPIC_FILE_1, duplicate, FILE_MODE).unwrap();
    let tree = fixture.repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = signature();
    fixture
        .repo
        .commit(
            Some(UPSTREAM_REF),
            &signature,
            &signature,
            "duplicate topic patch",
            &tree,
            &[&upstream],
        )
        .unwrap();

    let (exit, reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);

    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "rebase.run", "runNativeRebase");
    assert_eq!(reply["result"]["data"]["appliedStepCount"], 1);
    assert!(fixture.path.join(TOPIC_FILE_2).exists());
}

#[test]
fn rebase_recoveries_lists_and_aborts_a_retained_edit_pause() {
    let fixture = build(false);
    let path = fixture.path.to_str().unwrap();
    let mut plan = git_engine::build_rebase_plan(
        path,
        &fixture.upstream1.to_string(),
        &fixture.topic2.to_string(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 2);
    plan.steps[0].action = shared_types::RebaseAction::Edit;
    let execution = git_engine::execute_rebase_plan(
        path,
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(execution.pause.is_some());

    let (list_exit, list_reply) = json_in(&fixture.path, ["rebase", "recoveries"]);
    assert_eq!(list_exit, 0, "{list_reply}");
    common::assert_success(&list_reply, "rebase.recoveries", "rebaseRecoveries");
    let entries = list_reply["result"]["data"]["entries"].as_array().unwrap();
    assert!(!entries.is_empty());
    assert_eq!(entries.len(), 1);
    let (abort_exit, abort_reply) = json_in(&fixture.path, ["rebase", "abort"]);
    assert_eq!(abort_exit, 0, "{abort_reply}");
    common::assert_success(&abort_reply, "rebase.abort", "abortRebase");
    assert_eq!(topic_tip(&fixture.repo), fixture.topic2);
}

#[test]
fn retained_older_pause_refuses_native_rebase_and_remains_abortable() {
    let fixture = build(false);
    let path = fixture.path.to_str().unwrap();
    let mut plan = git_engine::build_rebase_plan(
        path,
        &fixture.upstream1.to_string(),
        &fixture.topic2.to_string(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 2);
    plan.steps[0].action = shared_types::RebaseAction::Edit;
    let execution = git_engine::execute_rebase_plan(
        path,
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let pause = execution.pause.unwrap();
    let native = git_engine::run_native_rebase(
        path,
        &fixture.upstream1.to_string(),
        &fixture.topic2.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(matches!(native, Err(shared_errors::Error::RebaseInProgress)), "{native:?}");
    let (run_exit, run_reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(run_exit, 4, "{run_reply}");
    common::assert_failure(&run_reply, "rebase_in_progress", "refused");
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert_eq!(topic_tip(&fixture.repo), fixture.topic2);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "abort"]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "rebase.abort", "abortRebase");
    assert_eq!(topic_tip(&fixture.repo), fixture.topic2);
    git_engine::cleanup_rebase_session(
        path,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
}

#[test]
fn unavailable_older_registration_does_not_block_native_abort() {
    let fixture = build(true);
    let path = fixture.path.to_str().unwrap();
    let result = git_engine::run_native_rebase(
        path,
        &fixture.upstream1.to_string(),
        &fixture.topic2.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(matches!(result, Err(shared_errors::Error::RebaseConflict { .. })), "{result:?}");
    let registrations = fixture.repo.path().join("ngg-rebase-recoveries");
    fs::create_dir_all(&registrations).unwrap();
    fs::write(registrations.join("invalid.json"), b"invalid").unwrap();
    let listing = git_engine::list_rebase_recoveries(path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert!(matches!(listing.entries[0], shared_types::RebaseRecoveryEntry::Unavailable(_)));

    let (exit, reply) = json_in(&fixture.path, ["rebase", "abort"]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "rebase.abort", "abortNativeRebase");
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert_eq!(topic_tip(&fixture.repo), fixture.topic2);
}

#[test]
fn signing_failure_restores_native_rebase_checkout() {
    let fixture = build(false);
    let mut config = fixture.repo.config().unwrap();
    config.set_bool(SIGNING_KEY, true).unwrap();
    config.set_str("gpg.program", FAILING_EDITOR).unwrap();
    drop(config);
    let original_tree = fixture.repo.head().unwrap().peel_to_commit().unwrap().tree_id();

    let result = git_engine::run_native_rebase(
        fixture.path.to_str().unwrap(),
        &fixture.upstream1.to_string(),
        &fixture.topic2.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );

    assert!(matches!(result, Err(shared_errors::Error::Rebase { .. })), "{result:?}");
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert_eq!(topic_tip(&fixture.repo), fixture.topic2);
    assert_eq!(fixture.repo.index().unwrap().write_tree().unwrap(), original_tree);
    assert_eq!(fs::read_to_string(fixture.path.join(TOPIC_FILE_1)).unwrap(), "t1\n");
}

#[cfg(unix)]
#[test]
fn rebase_bounds_hook_failure_diagnostic() {
    let fixture = build(false);
    common::install_noisy_failing_hook(&fixture.repo, "pre-rebase");

    let (exit, reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);

    assert_eq!(exit, common::INTERNAL_EXIT, "{reply}");
    common::assert_failure(&reply, "rebase", "internal");
    assert!(reply["message"].as_str().unwrap().len() < 4300);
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
    let stock = build(true);
    let original_tip = fixture.topic2;
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["rebase", UPSTREAM_BRANCH])
        .output()
        .unwrap();
    assert_eq!(stock_output.status.code(), Some(1));

    let (run_exit, run_reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(run_exit, 5);
    common::assert_failure(&run_reply, "rebase_conflict", "conflict");
    assert!(run_reply["message"].as_str().unwrap().contains("gv conflicts list"), "{run_reply}");
    assert_eq!(fixture.repo.state(), stock.repo.state());
    assert_eq!(fixture.repo.state(), git2::RepositoryState::RebaseInteractive);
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
    let gv_content = fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap();
    let stock_content = fs::read_to_string(stock.path.join(SHARED_FILE)).unwrap();
    for marker in ["<<<<<<<", "=======", ">>>>>>>"] {
        assert!(gv_content.contains(marker));
        assert!(stock_content.contains(marker));
    }
    assert!(!fixture.path.join(TOPIC_FILE_2).exists());
    assert!(!stock.path.join(TOPIC_FILE_2).exists());

    let (conflicts_exit, conflicts_reply) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(conflicts_exit, 0);
    common::assert_success(&conflicts_reply, "conflicts.list", "mergeConflicts");
    let conflicts = conflicts_reply["result"]["data"].as_array().unwrap();
    assert!(!conflicts.is_empty());
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["path"], SHARED_FILE);

    let (abort_exit, abort_reply) = json_in(&fixture.path, ["rebase", "abort"]);
    assert_eq!(abort_exit, 0);
    common::assert_success(&abort_reply, "rebase.abort", "abortNativeRebase");
    assert_eq!(abort_reply["result"]["data"]["commitOid"], original_tip.to_string());
    assert_eq!(topic_tip(&fixture.repo), original_tip);
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert_eq!(fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap(), "topic-change\n");
    assert!(fixture.path.join(TOPIC_FILE_2).exists());
}

#[test]
fn rebase_conflict_can_continue_and_replay_later_commits() {
    let fixture = build(true);
    let (run_exit, run_reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(run_exit, 5);
    common::assert_failure(&run_reply, "rebase_conflict", "conflict");
    assert!(!fixture.path.join(TOPIC_FILE_2).exists());

    fs::write(fixture.path.join(SHARED_FILE), "resolved\n").unwrap();
    let (stage_exit, stage_reply) = json_in(&fixture.path, ["stage", SHARED_FILE]);
    assert_eq!(stage_exit, 0);
    assert_eq!(stage_reply["status"], "success");
    let continue_output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["rebase", "continue"])
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .env(GIT_EDITOR, FAILING_EDITOR)
        .output()
        .unwrap();
    let continue_exit = continue_output.status.code().unwrap();
    let continue_reply: serde_json::Value =
        serde_json::from_slice(&continue_output.stdout).unwrap();
    assert_eq!(continue_exit, 0, "{continue_reply}");
    common::assert_success(&continue_reply, "rebase.continue", "continueNativeRebase");
    assert!(fixture.path.join(TOPIC_FILE_2).exists());
    assert_eq!(fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap(), "resolved\n");
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert_ne!(topic_tip(&fixture.repo), fixture.topic2);
}

#[test]
fn rebase_skip_discards_conflicted_commit_and_replays_later_commit_like_git() {
    let stock = build(true);
    let fixture = build(true);
    let stock_run = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["rebase", UPSTREAM_BRANCH])
        .output()
        .unwrap();
    let (run_exit, run_reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(stock_run.status.code(), Some(REBASE_REFUSAL_EXIT_CODE));
    assert_eq!(run_exit, REBASE_CONFLICT_EXIT_CODE, "{run_reply}");
    fs::write(stock.path.join(SHARED_FILE), "staged resolution\n").unwrap();
    let stock_stage =
        Command::new("git").arg("-C").arg(&stock.path).args(["add", SHARED_FILE]).output().unwrap();
    assert!(stock_stage.status.success());
    fs::write(fixture.path.join(SHARED_FILE), "staged resolution\n").unwrap();
    let (stage_exit, stage_reply) = json_in(&fixture.path, ["stage", SHARED_FILE]);
    assert_eq!(stage_exit, 0, "{stage_reply}");

    let stock_skip =
        Command::new("git").arg("-C").arg(&stock.path).args(["rebase", "--skip"]).output().unwrap();
    let (skip_exit, skip_reply) = json_in(&fixture.path, ["rebase", "skip"]);

    assert_eq!(skip_exit, stock_skip.status.code().unwrap(), "{skip_reply}");
    common::assert_success(&skip_reply, "rebase.skip", "skipNativeRebase");
    assert_eq!(fixture.repo.state(), stock.repo.state());
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    assert_eq!(
        fixture.repo.head().unwrap().peel_to_commit().unwrap().tree_id(),
        stock.repo.head().unwrap().peel_to_commit().unwrap().tree_id()
    );
    assert_eq!(fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap(), "upstream-change\n");
    assert!(fixture.path.join(TOPIC_FILE_2).exists());
    assert_ne!(topic_tip(&fixture.repo), fixture.topic2);
}

#[test]
fn rebase_skip_can_pause_again_and_skip_final_commit_like_git() {
    let stock = build(true);
    let fixture = build(true);
    for candidate in [&stock, &fixture] {
        commit_on_head(
            &candidate.repo,
            &candidate.path,
            SHARED_FILE,
            "topic-second\n",
            TOPIC2_MESSAGE,
            candidate.topic2,
        );
    }
    let stock_run = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["rebase", UPSTREAM_BRANCH])
        .output()
        .unwrap();
    let (run_exit, run_reply) = json_in(&fixture.path, ["rebase", "run", UPSTREAM_BRANCH]);
    assert_eq!(stock_run.status.code(), Some(REBASE_REFUSAL_EXIT_CODE));
    assert_eq!(run_exit, REBASE_CONFLICT_EXIT_CODE, "{run_reply}");

    for (expected_exit, expected_stock_exit, expected_state) in [
        (
            REBASE_CONFLICT_EXIT_CODE,
            REBASE_REFUSAL_EXIT_CODE,
            git2::RepositoryState::RebaseInteractive,
        ),
        (0, 0, git2::RepositoryState::Clean),
    ] {
        let stock_skip = Command::new("git")
            .arg("-C")
            .arg(&stock.path)
            .args(["rebase", "--skip"])
            .output()
            .unwrap();
        let (exit, reply) = json_in(&fixture.path, ["rebase", "skip"]);
        assert_eq!(exit, expected_exit, "{reply}");
        assert_eq!(stock_skip.status.code(), Some(expected_stock_exit));
        assert_eq!(fixture.repo.state(), expected_state);
        assert_eq!(fixture.repo.state(), stock.repo.state());
        if exit == 0 {
            common::assert_success(&reply, "rebase.skip", "skipNativeRebase");
        } else {
            common::assert_failure(&reply, "rebase_conflict", "conflict");
            assert!(!on_disk_conflicts(&fixture.repo).is_empty());
        }
    }
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
    let fixture_tip = fixture.repo.find_commit(topic_tip(&fixture.repo)).unwrap();
    let stock_tip = stock.repo.find_commit(topic_tip(&stock.repo)).unwrap();
    assert_eq!(fixture_tip.parent_ids().collect::<Vec<_>>(), [fixture.upstream1]);
    assert_eq!(stock_tip.parent_ids().collect::<Vec<_>>(), [stock.upstream1]);
    assert_eq!(fixture_tip.message_bytes(), stock_tip.message_bytes());
    assert_eq!(fixture_tip.tree_id(), stock_tip.tree_id());
    assert_eq!(
        fixture.repo.head().unwrap().peel_to_commit().unwrap().tree_id(),
        stock.repo.head().unwrap().peel_to_commit().unwrap().tree_id()
    );
    assert_eq!(fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap(), "upstream-change\n");
    assert!(fixture.path.join(TOPIC_FILE_2).exists());
}

#[test]
fn rebase_skip_without_a_paused_rebase_is_refused() {
    let fixture = build(false);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "skip"]);
    assert_eq!(exit, 2, "{reply}");
    common::assert_failure(&reply, "validation", "invalid_input");
    assert_eq!(topic_tip(&fixture.repo), fixture.topic2);
}

#[test]
fn rebase_skip_refuses_an_older_retained_pause_without_changing_it() {
    let fixture = build(false);
    let path = fixture.path.to_str().unwrap();
    let mut plan = git_engine::build_rebase_plan(
        path,
        &fixture.upstream1.to_string(),
        &fixture.topic2.to_string(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 2);
    plan.steps[0].action = shared_types::RebaseAction::Edit;
    let pause = git_engine::execute_rebase_plan(
        path,
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap()
    .pause
    .unwrap();

    let (exit, reply) = json_in(&fixture.path, ["rebase", "skip"]);

    assert_eq!(exit, 2, "{reply}");
    common::assert_failure(&reply, "validation", "invalid_input");
    assert_eq!(topic_tip(&fixture.repo), fixture.topic2);
    assert_eq!(git_engine::list_rebase_recoveries(path).unwrap().entries.len(), 1);
    git_engine::cleanup_rebase_session(
        path,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
}

// NGG-596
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
    assert!(git_engine::native_rebase_in_progress(fixture.path.to_str().unwrap()).unwrap());
    assert_eq!(topic_tip(&fixture.repo), original_tip);

    let (abort_exit, abort_reply) = json_in(&fixture.path, ["rebase", "abort"]);
    assert_eq!(abort_exit, 0);
    common::assert_success(&abort_reply, "rebase.abort", "abortNativeRebase");
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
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

// NGG-596
#[test]
fn rebase_run_onto_identical_upstream_matches_stock_git_no_op() {
    let fixture = build(false);
    let original_tip = topic_tip(&fixture.repo);

    let (exit, reply) = json_in(&fixture.path, ["rebase", "run", TOPIC_BRANCH]);

    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "rebase.run", "runNativeRebase");
    assert!(reply["result"]["data"]["pause"].is_null());
    assert_eq!(reply["result"]["data"]["appliedStepCount"], 0);
    assert_eq!(topic_tip(&fixture.repo), original_tip);

    let git_fixture = build(false);
    let git_original_tip = topic_tip(&git_fixture.repo);
    let git_output = Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .arg("rebase")
        .arg(TOPIC_BRANCH)
        .output()
        .unwrap();
    assert!(git_output.status.success(), "{}", String::from_utf8_lossy(&git_output.stderr));
    assert_eq!(topic_tip(&git_fixture.repo), git_original_tip);
}

// NGG-596
#[test]
fn rebase_run_onto_ancestor_upstream_reports_zero_applied_steps() {
    let fixture = build(false);
    let original_tip = topic_tip(&fixture.repo);

    let (exit, reply) = json_in(&fixture.path, ["rebase", "run", &fixture.topic1.to_string()]);

    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "rebase.run", "runNativeRebase");
    assert!(reply["result"]["data"]["pause"].is_null());
    assert_eq!(reply["result"]["data"]["appliedStepCount"], 0);
    assert_eq!(topic_tip(&fixture.repo), original_tip);
}

const MERGE_REFUSAL_CODE: &str = "rebase_range_contains_merge";
const INVALID_INPUT_EXIT_CODE: i32 = 2;
const INVALID_INPUT_CLASS: &str = "invalid_input";
const MERGE_MESSAGE: &str = "merge upstream into topic";
const MERGE_BLOCK_TEXT: &str = "Interactive rebase is unavailable";

fn merge_upstream_into_topic(fixture: &RebaseFixture) -> git2::Oid {
    let topic2 = fixture.repo.find_commit(fixture.topic2).unwrap();
    let upstream = fixture.repo.find_commit(fixture.upstream1).unwrap();
    let tree = topic2.tree().unwrap();
    let signature = signature();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, MERGE_MESSAGE, &tree, &[&topic2, &upstream])
        .unwrap()
}

#[test]
fn rebase_plan_and_availability_reject_a_range_containing_a_merge_with_the_same_typed_error() {
    let fixture = build(false);
    let merge = merge_upstream_into_topic(&fixture);
    let original_tip = topic_tip(&fixture.repo);
    assert_eq!(original_tip, merge);

    let base = fixture.repo.find_commit(fixture.topic1).unwrap().parent_id(0).unwrap();
    let (plan_exit, plan_reply) = json_in(&fixture.path, ["rebase", "plan", &base.to_string()]);
    assert_eq!(plan_exit, INVALID_INPUT_EXIT_CODE);
    common::assert_failure(&plan_reply, MERGE_REFUSAL_CODE, INVALID_INPUT_CLASS);
    assert!(plan_reply["message"].as_str().unwrap().contains(&merge.to_string()));

    let (availability_exit, availability_reply) =
        json_in(&fixture.path, ["rebase", "availability", &base.to_string()]);
    assert_eq!(availability_exit, 0);
    common::assert_success(&availability_reply, "rebase.availability", "rebaseAvailability");
    let data = &availability_reply["result"]["data"];
    assert_eq!(data["kind"], "blockedByMergeCommit");
    assert_eq!(data["mergeOid"], merge.to_string());
    let plain = gv_in(&fixture.path, ["rebase", "availability", &base.to_string()]);
    assert!(plain.status.success());
    let output = String::from_utf8(plain.stdout).unwrap();
    assert!(output.contains(MERGE_BLOCK_TEXT));
    assert!(output.contains(&merge.to_string()));
    assert_eq!(topic_tip(&fixture.repo), original_tip);
}

#[test]
fn rebase_availability_reports_a_linear_range_as_available() {
    let fixture = build(false);
    let (exit, reply) = json_in(&fixture.path, ["rebase", "availability", UPSTREAM_BRANCH]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "rebase.availability", "rebaseAvailability");
    assert_eq!(reply["result"]["data"]["kind"], "available");
    let (plan_exit, plan_reply) = json_in(&fixture.path, ["rebase", "plan", UPSTREAM_BRANCH]);
    assert_eq!(plan_exit, 0);
    assert_eq!(plan_reply["result"]["data"]["steps"].as_array().unwrap().len(), 2);
}
