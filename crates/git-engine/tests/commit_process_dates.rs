use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use git_engine::{GitEnvironmentPolicy, amend_commit, create_commit};
use git2::Repository;
use shared_types::{CommitRequest, Signature};

const CHILD_CASE: &str = "GITVANE_PROCESS_DATE_CASE";
const AUTHOR_DATE_ENV: &str = "GIT_AUTHOR_DATE";
const COMMITTER_DATE_ENV: &str = "GIT_COMMITTER_DATE";
const PROCESS_AUTHOR_DATE: &str = "1990-01-01T00:00:00 +0000";
const PROCESS_COMMITTER_DATE: &str = "1991-02-03T04:05:06 +0000";
const PROCESS_AUTHOR_TIMESTAMP: i64 = 631_152_000;
const PROCESS_COMMITTER_TIMESTAMP: i64 = 665_553_906;
const REQUEST_COMMITTER_DATE: &str = "2021-02-03T04:05:06 +0000";
const REQUEST_COMMITTER_TIMESTAMP: i64 = 1_612_325_106;
const NAME: &str = "Commit Author";
const EMAIL: &str = "commit@example.test";
const AUTHOR_TIMESTAMP: i64 = 1_700_000_000;
const TRACKED_FILE: &str = "tracked.txt";
const MESSAGE: &str = "ignore process dates";

fn isolated_case(case: &str) {
    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--ignored", "--exact", "commit_process_dates::process_date_child", "--nocapture"])
        .env(CHILD_CASE, case)
        .env(AUTHOR_DATE_ENV, PROCESS_AUTHOR_DATE)
        .env(COMMITTER_DATE_ENV, PROCESS_COMMITTER_DATE)
        .output()
        .expect("run isolated process date case");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn commit_without_committer_date_ignores_process_committer_date() {
    isolated_case("commit");
}

#[test]
fn amend_without_committer_date_ignores_process_committer_date() {
    isolated_case("amend");
}

#[test]
fn requested_committer_date_wins_over_process_committer_date() {
    isolated_case("requested");
}

fn request(committer_date: Option<&str>) -> CommitRequest {
    CommitRequest {
        message: MESSAGE.into(),
        author: Signature {
            name: NAME.into(),
            email: EMAIL.into(),
            timestamp: AUTHOR_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: committer_date.map(str::to_owned),
        no_verify: false,
    }
}

fn stage(repo: &Repository, content: &str) {
    let workdir = repo.workdir().expect("workdir");
    std::fs::write(workdir.join(TRACKED_FILE), content).expect("tracked file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(TRACKED_FILE)).expect("stage file");
    index.write().expect("write index");
}

fn now() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    i64::try_from(elapsed.as_secs()).expect("timestamp")
}

#[test]
#[ignore = "process dates are set before the child process starts"]
fn process_date_child() {
    let case = std::env::var(CHILD_CASE).expect("process date case");
    assert_eq!(std::env::var(COMMITTER_DATE_ENV).as_deref(), Ok(PROCESS_COMMITTER_DATE));
    let directory = tempfile::tempdir().expect("temporary repository");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut config = repo.config().expect("repository config");
    config.set_str("user.name", NAME).expect("committer name");
    config.set_str("user.email", EMAIL).expect("committer email");
    config.set_bool("commit.gpgsign", false).expect("signing config");
    let path = directory.path().to_str().expect("repository path");
    stage(&repo, "first\n");
    let started = now();
    match case.as_str() {
        "commit" => {
            create_commit(path, &request(None), GitEnvironmentPolicy::ScrubInherited)
                .expect("create commit");
        }
        "amend" => {
            create_commit(
                path,
                &request(Some(REQUEST_COMMITTER_DATE)),
                GitEnvironmentPolicy::ScrubInherited,
            )
            .expect("create commit");
            stage(&repo, "second\n");
            amend_commit(path, &request(None), GitEnvironmentPolicy::ScrubInherited)
                .expect("amend commit");
        }
        "requested" => {
            create_commit(
                path,
                &request(Some(REQUEST_COMMITTER_DATE)),
                GitEnvironmentPolicy::ScrubInherited,
            )
            .expect("create commit");
        }
        other => panic!("unknown process date case: {other}"),
    }
    let head = repo.head().expect("head").peel_to_commit().expect("commit");
    assert_eq!(head.author().when().seconds(), AUTHOR_TIMESTAMP);
    assert_ne!(head.author().when().seconds(), PROCESS_AUTHOR_TIMESTAMP);
    let committed = head.committer().when().seconds();
    assert_ne!(committed, PROCESS_COMMITTER_TIMESTAMP);
    if case == "requested" {
        assert_eq!(committed, REQUEST_COMMITTER_TIMESTAMP);
    } else {
        assert!(committed >= started, "committer time {committed} precedes {started}");
    }
}
