use crate::common;

use common::{Fixture, TRACKED, assert_failure, assert_success, json_in};

const TOPIC_CONTENT: &str = "two\n";
const DIRTY_CONTENT: &str = "dirty-conflict\n";
const INITIAL_CONTENT: &str = "one\n";

fn create_topic_branch(fixture: &Fixture) -> git2::Oid {
    std::fs::write(fixture.path.join(TRACKED), TOPIC_CONTENT).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let topic_oid =
        fixture.repo.commit(None, &signature, &signature, "topic", &tree, &[&parent]).unwrap();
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
