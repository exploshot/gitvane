mod common;

use common::{assert_failure, assert_success, json_in, Fixture, TRACKED};

const TOPIC_CONTENT: &str = "two\n";
const DIRTY_CONTENT: &str = "dirty-conflict\n";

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
    assert_eq!(repo.head().unwrap().shorthand(), Some("topic"));
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), TOPIC_CONTENT.as_bytes());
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
    assert_eq!(exit, 1);
    assert_failure(&reply, "git", "internal");
    assert!(reply["message"].as_str().unwrap().contains(TRACKED));

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.head().unwrap().target(), head_before);
    assert_eq!(repo.head().unwrap().shorthand(), Some(starting_branch.as_str()));
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT.as_bytes());
    assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), index_before);
}
