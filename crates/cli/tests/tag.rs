mod common;

use common::{assert_failure, assert_success, json_in};

const UNKNOWN_REVISION: &str = "0000000000000000000000000000000000000001";
const TREE_REVISION: &str = "HEAD^{tree}";

#[test]
fn tag_create_without_target_or_message_makes_a_lightweight_tag_at_head() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["tag", "create", "v1"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "tag.create", "createTag");
    let data = &reply["result"]["data"];
    assert_eq!(data["tagName"], "v1");
    assert_eq!(data["targetOid"], fixture.head.to_string());
    assert_eq!(data["annotated"], false);
    assert_eq!(data["tagOid"], fixture.head.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let reference = repo.find_reference("refs/tags/v1").unwrap();
    assert_eq!(reference.target(), Some(fixture.head));
}

#[test]
fn tag_create_with_a_message_makes_an_annotated_tag_object() {
    let fixture = common::repository();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["tag", "create", "v2", "-m", "release notes"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "tag.create", "createTag");
    let data = &reply["result"]["data"];
    assert_eq!(data["tagName"], "v2");
    assert_eq!(data["targetOid"], fixture.head.to_string());
    assert_eq!(data["annotated"], true);
    assert_ne!(data["tagOid"], fixture.head.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let tag_oid = git2::Oid::from_str(data["tagOid"].as_str().unwrap()).unwrap();
    let tag = repo.find_tag(tag_oid).unwrap();
    assert_eq!(tag.message().unwrap(), Some("release notes"));
    assert_eq!(tag.target_id(), fixture.head);
}

#[test]
fn tag_create_with_an_explicit_target_branch_resolves_it() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("base", &head_commit, false).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["tag", "create", "v3", "--target", "base"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "tag.create", "createTag");
    assert_eq!(reply["result"]["data"]["targetOid"], fixture.head.to_string());
}

#[test]
fn tag_create_refuses_an_unknown_revision_before_creating_a_tag() {
    let fixture = common::repository();
    let (exit, reply) =
        json_in(&fixture.path, ["tag", "create", "missing", "--target", UNKNOWN_REVISION]);
    assert_eq!(exit, 3);
    assert_failure(&reply, "revision_not_found", "not_found");
    assert!(reply["message"].as_str().unwrap().contains(UNKNOWN_REVISION));
    assert!(fixture.repo.find_reference("refs/tags/missing").is_err());
}

#[test]
fn tag_create_refuses_a_revision_that_is_not_a_commit() {
    let fixture = common::repository();
    let (exit, reply) =
        json_in(&fixture.path, ["tag", "create", "tree", "--target", TREE_REVISION]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "revision_not_commit", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains(TREE_REVISION));
    assert!(fixture.repo.find_reference("refs/tags/tree").is_err());
}
