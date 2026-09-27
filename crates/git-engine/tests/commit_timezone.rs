use std::process::Command;

use git2::Repository;
use git_engine::{
    author_signature_at, create_commit, current_author_signature, GitEnvironmentPolicy,
};
use shared_types::CommitRequest;

const CHILD_CASE: &str = "GITVANE_AUTHOR_TIME_CASE";
const TIMEZONE: &str = "Europe/Berlin";
const NAME: &str = "Commit Author";
const EMAIL: &str = "commit@example.test";
const SPRING_TIMESTAMP: i64 = 1_711_848_600;
const FALL_TIMESTAMP: i64 = 1_729_992_600;
const SPRING_OFFSET_MINUTES: i32 = 120;
const FALL_OFFSET_MINUTES: i32 = 60;
const TRACKED_FILE: &str = "tracked.txt";
const MESSAGE: &str = "record local author time";

fn isolated_case(case: &str) {
    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--ignored", "--exact", "commit_timezone::author_time_child", "--nocapture"])
        .env(CHILD_CASE, case)
        .env("TZ", TIMEZONE)
        .output()
        .expect("run isolated timezone case");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn spring_transition_uses_offset_at_the_actual_instant() {
    isolated_case("spring");
}

#[test]
fn fall_transition_uses_offset_at_the_actual_instant() {
    isolated_case("fall");
}

#[test]
fn current_author_uses_the_local_offset() {
    isolated_case("current");
}

#[test]
#[ignore = "timezone is set before the child process starts"]
fn author_time_child() {
    let case = std::env::var(CHILD_CASE).expect("timezone case");
    let (timestamp, expected_offset) = match case.as_str() {
        "spring" => (SPRING_TIMESTAMP, SPRING_OFFSET_MINUTES),
        "fall" => (FALL_TIMESTAMP, FALL_OFFSET_MINUTES),
        "current" => {
            let signature = current_author_signature(NAME.into(), EMAIL.into())
                .expect("current author signature");
            let expected = author_signature_at(NAME.into(), EMAIL.into(), signature.timestamp)
                .expect("local offset at current time");
            assert_eq!(signature.name, expected.name);
            assert_eq!(signature.email, expected.email);
            assert_eq!(signature.timestamp, expected.timestamp);
            assert_eq!(signature.offset_minutes, expected.offset_minutes);
            return;
        }
        other => panic!("unknown timezone case: {other}"),
    };
    let signature =
        author_signature_at(NAME.into(), EMAIL.into(), timestamp).expect("author signature");
    assert_eq!(signature.timestamp, timestamp);
    assert_eq!(signature.offset_minutes, expected_offset);
    let directory = tempfile::tempdir().expect("temporary repository");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut config = repo.config().expect("repository config");
    config.set_str("user.name", NAME).expect("committer name");
    config.set_str("user.email", EMAIL).expect("committer email");
    std::fs::write(directory.path().join(TRACKED_FILE), MESSAGE).expect("tracked file");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new(TRACKED_FILE)).expect("stage file");
    index.write().expect("write index");
    let request = CommitRequest {
        message: MESSAGE.into(),
        author: signature,
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    create_commit(
        directory.path().to_str().expect("repository path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create commit");
    let head = repo.head().expect("head").peel_to_commit().expect("commit");
    assert_eq!(head.author().when().seconds(), timestamp);
    assert_eq!(head.author().when().offset_minutes(), expected_offset);
}
