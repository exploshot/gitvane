use crate::common;

use common::{TRACKED, assert_failure, assert_success, json_in};

const TOPIC_CONTENT: &str = "two\n";
const DIRTY_CONTENT: &str = "dirty-conflict\n";

fn create_topic_branch(fixture: &common::Fixture) {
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
}

#[test]
fn switch_return_flag_stashes_switches_and_resumes_on_return() {
    let fixture = common::repository();
    let initial_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    create_topic_branch(&fixture);
    std::fs::write(fixture.path.join(TRACKED), DIRTY_CONTENT).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["switch", "topic", "--return"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "switch", "switch_with_changes");
    assert_eq!(reply["result"]["data"]["checkout"]["branchName"], "topic");
    assert!(reply["result"]["data"]["stash"].is_object());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), "topic");
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), TOPIC_CONTENT.as_bytes());

    let (exit, reply) = json_in(&fixture.path, ["switch", &initial_branch]);
    assert_eq!(exit, 0);
    assert_success(&reply, "switch", "switch_with_changes");
    assert_eq!(reply["result"]["data"]["checkout"]["switchReturn"]["status"], "applied");
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT.as_bytes());
}

#[test]
fn switch_without_flags_names_the_blocking_file_and_suggests_a_flag() {
    let fixture = common::repository();
    create_topic_branch(&fixture);
    std::fs::write(fixture.path.join(TRACKED), DIRTY_CONTENT).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["switch", "topic"]);
    assert_eq!(exit, gitvane_cli::reply::EXIT_INVALID_INPUT as i32);
    assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains(TRACKED), "{message}");
    assert!(message.contains("--stash"), "{message}");
}
