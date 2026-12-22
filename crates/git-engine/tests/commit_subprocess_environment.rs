use std::{path::Path, process::Command};

use git_engine::{GitEnvironmentPolicy, amend_commit, create_commit};
use git2::{Oid, Repository, Signature, Time};
use shared_types::{CommitRequest, Signature as RequestSignature};

const CHILD_CASE: &str = "GITVANE_COMMIT_SUBPROCESS_ENVIRONMENT_CASE";
const CONFIGURED_NAME: &str = "Repository User";
const CONFIGURED_EMAIL: &str = "repository@example.test";
const POISON_NAME: &str = "Daemon User";
const POISON_EMAIL: &str = "daemon@example.test";
const POISON_DATE: &str = "2009-02-13T23:31:30 +0000";
const POISON_TIMESTAMP: i64 = 1_234_567_890;
const FIXTURE_TIMESTAMP: i64 = 1_000_000_000;
const CURRENT_TIMESTAMP_FLOOR: i64 = 1_700_000_000;
const PATH: &str = "fixture.txt";
const CONFIG_COUNT_CASE: &str = "config-count";
#[cfg(unix)]
const HOOK_MARKER: &str = "hook-ran";
const CONFIG_OVERRIDE_COUNT: &str = "3";
const DISABLED_HOOKS_PATH: &str = "/dev/null";

fn poisoned_child(test: &str, case: &str) {
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args(["--exact", test, "--nocapture"])
        .env(CHILD_CASE, case)
        .env("GIT_AUTHOR_NAME", POISON_NAME)
        .env("GIT_AUTHOR_EMAIL", POISON_EMAIL)
        .env("GIT_AUTHOR_DATE", POISON_DATE)
        .env("GIT_COMMITTER_NAME", POISON_NAME)
        .env("GIT_COMMITTER_EMAIL", POISON_EMAIL)
        .env("GIT_COMMITTER_DATE", POISON_DATE);
    if case == CONFIG_COUNT_CASE {
        command
            .env("GIT_CONFIG_COUNT", CONFIG_OVERRIDE_COUNT)
            .env("GIT_CONFIG_KEY_0", "user.name")
            .env("GIT_CONFIG_VALUE_0", POISON_NAME)
            .env("GIT_CONFIG_KEY_1", "user.email")
            .env("GIT_CONFIG_VALUE_1", POISON_EMAIL)
            .env("GIT_CONFIG_KEY_2", "core.hooksPath")
            .env("GIT_CONFIG_VALUE_2", DISABLED_HOOKS_PATH);
    }
    let output = command.output().expect("child execution");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn assert_config_environment_is_scrubbed() {
    let (directory, repository) = fixture();
    commit(&repository, "base");
    let hooks = directory.path().join("custom-hooks");
    std::fs::create_dir_all(&hooks).expect("custom hooks directory");
    repository
        .config()
        .expect("repository config")
        .set_str("core.hooksPath", hooks.to_str().expect("hooks path"))
        .expect("configured hooks path");
    let hook = hooks.join("pre-commit");
    let marker = directory.path().join(HOOK_MARKER);
    crate::common::script_fixture::write_executable(
        &hook,
        &format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
    );
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome = create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("request commit with repository hook");
    let oid = Oid::from_str(&outcome.commit_oid).expect("commit oid");
    assert_configured_commit(&repository, oid);
    assert_eq!(std::fs::read_to_string(marker).expect("repository hook ran"), "ran");
}

#[cfg(unix)]
#[test]
fn commit_ignores_daemon_config_count_and_runs_repository_hook() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::commit_ignores_daemon_config_count_and_runs_repository_hook",
            CONFIG_COUNT_CASE,
        );
        return;
    }
    assert_config_environment_is_scrubbed();
}

fn fixture() -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    let mut config = repository.config().expect("repository config");
    config.set_str("user.name", CONFIGURED_NAME).expect("configured name");
    config.set_str("user.email", CONFIGURED_EMAIL).expect("configured email");
    drop(config);
    (directory, repository)
}

fn commit(repository: &Repository, content: &str) -> Oid {
    std::fs::write(repository.workdir().expect("workdir").join(PATH), content)
        .expect("write fixture");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage fixture");
    index.write().expect("write index");
    let tree = repository.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let signature =
        Signature::new(CONFIGURED_NAME, CONFIGURED_EMAIL, &Time::new(FIXTURE_TIMESTAMP, 0))
            .expect("signature");
    let parent = repository.head().ok().map(|head| head.peel_to_commit().expect("parent"));
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            content,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .expect("fixture commit")
}

fn assert_configured_commit(repository: &Repository, oid: Oid) {
    let commit = repository.find_commit(oid).expect("result commit");
    assert_eq!(commit.committer().name().expect("committer name"), CONFIGURED_NAME);
    assert_eq!(commit.committer().email().expect("committer email"), CONFIGURED_EMAIL);
    assert_ne!(commit.committer().when().seconds(), POISON_TIMESTAMP);
    assert!(commit.committer().when().seconds() >= CURRENT_TIMESTAMP_FLOOR);
}

#[test]
fn commit_uses_request_author_and_configured_committer() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::commit_uses_request_author_and_configured_committer",
            "commit",
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome = create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("request commit");
    let created = repository
        .find_commit(Oid::from_str(&outcome.commit_oid).expect("commit oid"))
        .expect("created commit");
    assert_eq!(created.author().name().expect("author name"), CONFIGURED_NAME);
    assert_eq!(created.author().email().expect("author email"), CONFIGURED_EMAIL);
    assert_eq!(created.author().when().seconds(), FIXTURE_TIMESTAMP);
    assert_configured_commit(&repository, created.id());
}

#[test]
fn amend_preserves_author_and_uses_configured_committer() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::amend_preserves_author_and_uses_configured_committer",
            "amend",
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    std::fs::write(directory.path().join(PATH), "amended").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "amended commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome = amend_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("amend");
    let amended = Oid::from_str(&outcome.commit_oid).expect("amended oid");
    assert_configured_commit(&repository, amended);
    assert_eq!(
        repository.find_commit(amended).expect("amended commit").author().when().seconds(),
        FIXTURE_TIMESTAMP
    );
}
