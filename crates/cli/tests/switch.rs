use crate::common;

use common::{TRACKED, assert_failure, json_in};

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
fn switch_without_flags_names_the_blocking_file_and_suggests_stashing() {
    let fixture = common::repository();
    create_topic_branch(&fixture);
    std::fs::write(fixture.path.join(TRACKED), DIRTY_CONTENT).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["switch", "topic"]);
    assert_eq!(exit, gitvane_cli::reply::EXIT_REFUSED as i32);
    assert_failure(&reply, "switch_mutation_refused", "refused");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains(TRACKED), "{message}");
    assert!(message.contains("gv stash save"), "{message}");
}

#[test]
fn switch_blocked_by_an_ignored_file_does_not_suggest_stashing() {
    let fixture = common::repository();
    common::configure_committer(&fixture.repo);
    create_topic_branch(&fixture);
    test_support::git(&fixture.path, &["switch", "-q", "topic"]);
    std::fs::write(fixture.path.join("build.log"), "topic\n").unwrap();
    test_support::git(&fixture.path, &["add", "build.log"]);
    test_support::git(&fixture.path, &["commit", "-qm", "log"]);
    test_support::git(&fixture.path, &["switch", "-q", "-"]);
    std::fs::write(fixture.repo.path().join("info/exclude"), "build.log\n").unwrap();
    std::fs::write(fixture.path.join("build.log"), "local\n").unwrap();

    let (_, reply) = json_in(&fixture.path, ["switch", "topic"]);

    assert_failure(&reply, "switch_mutation_refused", "refused");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains("Move or delete the ignored files"), "{message}");
    assert!(!message.contains("gv stash save"), "{message}");
}
