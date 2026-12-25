use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::common;

use common::{Fixture, TRACKED, assert_failure, assert_success, json_in};

const TOPIC_CONTENT: &str = "two\n";
const DIRTY_CONTENT: &str = "dirty-conflict\n";
const INITIAL_CONTENT: &str = "one\n";
const SLOW_SMUDGE: &str = "touch .git/filter-started; sleep 60; cat";
const SLOW_FILE: &str = "zz-slow.txt";
const MANY_FILES: usize = 3_000;
const MANY_FOLDERS: usize = 30;
const BACKUP_PREFIX: &str = ".tmp";
const TERMINATED_EXIT: i32 = 143;
const FILTER_START_LIMIT: Duration = Duration::from_secs(30);
const FILTER_POLL: Duration = Duration::from_millis(20);

fn create_topic_branch(fixture: &Fixture) -> git2::Oid {
    test_support::write_and_stage(&fixture.repo, TRACKED, TOPIC_CONTENT);
    let topic_oid = test_support::commit_staged_to(
        &fixture.repo,
        None,
        &[fixture.head],
        "topic",
        &common::signature(),
    );
    fixture.repo.branch("topic", &fixture.repo.find_commit(topic_oid).unwrap(), false).unwrap();
    let head_commit = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.reset(&head_commit, git2::ResetType::Hard, None).unwrap();
    topic_oid
}

#[test]
fn checkout_switches_head_and_rewrites_the_tracked_file() {
    let fixture = common::repository();
    let topic_oid = create_topic_branch(&fixture);

    let (exit, reply) = json_in(&fixture.path, ["checkout", "topic"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "checkout", "checkout");
    assert_eq!(reply["result"]["data"]["headOid"], topic_oid.to_string());
    assert_eq!(reply["result"]["data"]["branchName"], "topic");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), "topic");
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), TOPIC_CONTENT.as_bytes());
}

fn checkout_topic(fixture: &Fixture) {
    let (exit, reply) = json_in(&fixture.path, ["checkout", "topic"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "checkout", "checkout");
}

#[test]
fn dirty_worktree_blocks_detached_checkout_and_preserves_head() {
    let fixture = common::repository();
    create_topic_branch(&fixture);
    checkout_topic(&fixture);
    std::fs::write(fixture.path.join(TRACKED), DIRTY_CONTENT).unwrap();
    let head_before = fixture.repo.head().unwrap().target();
    let target = fixture.head.to_string();
    let (exit, reply) = json_in(&fixture.path, ["checkout", &target]);
    assert_eq!(exit, common::INTERNAL_EXIT);
    assert_failure(&reply, "git", "internal");
    assert!(reply["message"].as_str().unwrap().contains(TRACKED));
    assert_eq!(fixture.repo.head().unwrap().target(), head_before);
    assert!(!fixture.repo.head_detached().unwrap());
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT.as_bytes());
}

#[test]
fn checkout_over_conflicting_dirty_changes_is_refused_and_preserves_state() {
    let fixture = common::repository();
    let starting_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_string();
    create_topic_branch(&fixture);
    std::fs::write(fixture.path.join(TRACKED), DIRTY_CONTENT).unwrap();
    let head_before = fixture.repo.head().unwrap().target();
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["checkout", "topic"]);
    assert_eq!(exit, common::INTERNAL_EXIT);
    assert_failure(&reply, "git", "internal");
    assert!(reply["message"].as_str().unwrap().contains(TRACKED));

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.head().unwrap().target(), head_before);
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), starting_branch);
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT.as_bytes());
    assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), index_before);
}

#[test]
fn checkout_commit_detaches_head_and_ignores_an_oid_shaped_branch() {
    let fixture = common::repository();
    let topic_oid = create_topic_branch(&fixture);
    let target = fixture.head.to_string();
    let topic = fixture.repo.find_commit(topic_oid).unwrap();
    fixture.repo.branch(&target, &topic, false).unwrap();
    checkout_topic(&fixture);

    let (exit, reply) = json_in(&fixture.path, ["checkout", "--commit", &target]);
    assert_eq!(exit, 0);
    assert_success(&reply, "checkout", "checkoutCommit");
    assert_eq!(reply["result"]["data"]["headOid"], target);
    assert!(reply["result"]["data"]["branchName"].is_null());
    assert!(reply["result"]["data"]["refusalReason"].is_null());
    assert!(fixture.repo.head_detached().unwrap());
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
    assert_eq!(
        fixture.repo.find_branch(&target, git2::BranchType::Local).unwrap().get().target(),
        Some(topic_oid)
    );
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), INITIAL_CONTENT.as_bytes());
}

fn assert_dirty_checkout_commit_refused(fixture: &Fixture) {
    let head_before = fixture.repo.head().unwrap().target();
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    let target = fixture.head.to_string();

    let (exit, reply) = json_in(&fixture.path, ["checkout", "--commit", &target]);
    assert_eq!(exit, common::INTERNAL_EXIT);
    assert_failure(&reply, "git", "internal");
    assert_eq!(
        reply["message"],
        "git operation 'checkout_refused' failed: checkout requires a clean worktree"
    );
    assert_eq!(fixture.repo.head().unwrap().target(), head_before);
    assert!(!fixture.repo.head_detached().unwrap());
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT.as_bytes());
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index_before);
}

#[test]
fn checkout_commit_refuses_staged_tracked_changes() {
    let fixture = common::repository();
    create_topic_branch(&fixture);
    checkout_topic(&fixture);
    std::fs::write(fixture.path.join(TRACKED), DIRTY_CONTENT).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(TRACKED)).unwrap();
    index.write().unwrap();

    assert_dirty_checkout_commit_refused(&fixture);
}

fn terminate_checkout_during_filter(fixture: &Fixture, filtered: &str, during: impl FnOnce()) {
    fixture.repo.config().unwrap().set_str("filter.slow.smudge", SLOW_SMUDGE).unwrap();
    let git_directory = fixture.path.join(".git");
    std::fs::create_dir_all(git_directory.join("info")).unwrap();
    let attributes = format!("{filtered} filter=slow\n");
    std::fs::write(git_directory.join("info/attributes"), attributes).unwrap();
    let head = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let mut child = common::gv_command(&fixture.path, ["checkout", "topic"])
        .env(common::GITVANE_DATA_DIR, common::isolated_data_dir(&fixture.path))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while !git_directory.join("filter-started").exists() {
        assert!(child.try_wait().unwrap().is_none(), "the checkout ended before its filter ran");
        assert!(started.elapsed() < FILTER_START_LIMIT, "the filter did not start");
        std::thread::sleep(FILTER_POLL);
    }
    assert!(git_directory.join("index.lock").exists());
    during();
    assert!(Command::new("kill").arg(child.id().to_string()).status().unwrap().success());

    assert_eq!(child.wait().unwrap().code(), Some(TERMINATED_EXIT));
    assert!(!git_directory.join("index.lock").exists());
    assert_eq!(fixture.repo.head().unwrap().name().unwrap(), head);
    let left = std::fs::read_dir(&git_directory)
        .unwrap()
        .any(|entry| entry.unwrap().file_name().to_string_lossy().starts_with(BACKUP_PREFIX));
    assert!(!left, "the backup folder is still there");
}

#[test]
fn a_terminated_checkout_releases_the_index_and_keeps_the_files() {
    let fixture = common::repository();
    create_topic_branch(&fixture);
    terminate_checkout_during_filter(&fixture, "*", || ());
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), INITIAL_CONTENT.as_bytes());
}

fn write_many(fixture: &Fixture, content: &str) {
    for number in 0..MANY_FILES {
        test_support::write_file(&fixture.path, &many_path(number), content);
    }
    test_support::write_file(&fixture.path, SLOW_FILE, content);
    let mut index = fixture.repo.index().unwrap();
    index.add_all(["many", SLOW_FILE], git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
}

fn many_path(number: usize) -> String {
    format!("many/{:02}/{number:04}.txt", number % MANY_FOLDERS)
}

#[test]
fn a_terminated_checkout_puts_every_file_back_before_the_process_ends() {
    let fixture = common::repository();
    let signature = common::signature();
    write_many(&fixture, INITIAL_CONTENT);
    let base = test_support::commit_index(&fixture.repo, "many", &signature);
    write_many(&fixture, TOPIC_CONTENT);
    let topic = test_support::commit_staged_to(&fixture.repo, None, &[base], "topic", &signature);
    fixture.repo.branch("topic", &fixture.repo.find_commit(topic).unwrap(), false).unwrap();
    let base = fixture.repo.find_object(base, None).unwrap();
    fixture.repo.reset(&base, git2::ResetType::Hard, None).unwrap();
    let read = |path: &str| std::fs::read(fixture.path.join(path)).unwrap();

    terminate_checkout_during_filter(&fixture, SLOW_FILE, || {
        assert_eq!(read(&many_path(0)), TOPIC_CONTENT.as_bytes());
    });

    for number in 0..MANY_FILES {
        let path = many_path(number);
        assert_eq!(read(&path), INITIAL_CONTENT.as_bytes(), "{path}");
    }
    assert_eq!(read(SLOW_FILE), INITIAL_CONTENT.as_bytes());
}

#[test]
fn a_checkout_that_finishes_after_the_signal_reports_success() {
    let fixture = common::repository();
    let topic = create_topic_branch(&fixture);
    fixture.repo.remote("origin", "https://example.test/repository.git").unwrap();
    fixture.repo.reference("refs/remotes/origin/later", topic, false, "fixture").unwrap();
    let git_directory = fixture.path.join(".git");
    let started_marker = git_directory.join("hook-started");
    let hook = git_directory.join("hooks/reference-transaction");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let marker = started_marker.display();
    let script = format!("#!/bin/sh\n[ -e '{marker}' ] && exit 0\ntouch '{marker}'\nsleep 2\n");
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut child = common::gv_command(&fixture.path, ["checkout", "origin/later"])
        .env(common::GITVANE_DATA_DIR, common::isolated_data_dir(&fixture.path))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while !started_marker.exists() {
        assert!(child.try_wait().unwrap().is_none(), "the checkout ended before its hook ran");
        assert!(started.elapsed() < FILTER_START_LIMIT, "the hook did not start");
        std::thread::sleep(FILTER_POLL);
    }
    assert!(Command::new("kill").arg(child.id().to_string()).status().unwrap().success());

    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert_eq!(fixture.repo.head().unwrap().name().unwrap(), "refs/heads/later");
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), TOPIC_CONTENT.as_bytes());
}
