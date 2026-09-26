mod common;

use common::{assert_failure, assert_success, json_in};
use std::process::Command;

const UNKNOWN_REVISION: &str = "0000000000000000000000000000000000000001";
const TREE_REVISION: &str = "HEAD^{tree}";

#[test]
fn tag_list_matches_git_for_lightweight_and_annotated_tags() {
    let fixture = common::repository();
    let commit = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag_lightweight("v0.9", &commit, false).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture.repo.tag("v1.0", &commit, &signature, "release", false).unwrap();
    let git = Command::new("git").arg("tag").current_dir(&fixture.path).output().unwrap();
    let gv = common::gv_in(&fixture.path, ["tag", "list"]);
    assert_eq!(gv.status.code(), git.status.code());
    assert_eq!(gv.stdout, git.stdout);
}

#[test]
fn tag_delete_matches_git_for_lightweight_and_annotated_tags() {
    for annotated in [false, true] {
        let stock = common::repository();
        let gv = common::repository();
        for fixture in [&stock, &gv] {
            let commit = fixture.repo.find_object(fixture.head, None).unwrap();
            if annotated {
                let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
                fixture.repo.tag("v1.0", &commit, &signature, "release", false).unwrap();
            } else {
                fixture.repo.tag_lightweight("v1.0", &commit, false).unwrap();
            }
        }
        let git = Command::new("git")
            .args(["tag", "-d", "v1.0"])
            .current_dir(&stock.path)
            .output()
            .unwrap();
        let result = common::gv_in(&gv.path, ["tag", "delete", "v1.0"]);
        assert_eq!(result.status.code(), git.status.code());
        assert_eq!(stock.repo.tag_names(None).unwrap().len(), 0);
        assert_eq!(gv.repo.tag_names(None).unwrap().len(), 0);
    }
}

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
