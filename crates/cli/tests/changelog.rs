use crate::common;

use common::{assert_success, gv_in, json_in};

#[test]
fn changelog_json_and_text_share_grouped_release_data() {
    let fixture = common::repository();
    let first = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag_lightweight("v1", &first, false).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let second = fixture
        .repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "feat(cli): release notes\n\nRefs NGG-1702",
            &tree,
            &[&parent],
        )
        .unwrap();
    let last = fixture.repo.find_object(second, None).unwrap();
    fixture.repo.tag_lightweight("v2", &last, false).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["changelog", "v1..v2"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "changelog", "changelog");
    let groups = reply["result"]["data"]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["kind"], "feat");
    assert_eq!(groups[0]["scope"], "cli");
    assert_eq!(groups[0]["commits"].as_array().unwrap().len(), 1);
    assert_eq!(groups[0]["commits"][0]["ticketKeys"][0], "NGG-1702");

    let text = gv_in(&fixture.path, ["changelog", "v1..v2"]);
    assert!(text.status.success());
    let rendered = String::from_utf8(text.stdout).unwrap();
    assert_eq!(rendered, reply["result"]["data"]["markdown"].as_str().unwrap());
}

#[test]
fn changelog_reversed_tag_range_is_invalid_input() {
    let fixture = common::repository();
    let first = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag_lightweight("v1", &first, false).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let second = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "feat(cli): later release", &tree, &[&parent])
        .unwrap();
    let last = fixture.repo.find_object(second, None).unwrap();
    fixture.repo.tag_lightweight("v2", &last, false).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["changelog", "v2..v1"]);
    assert_ne!(exit, 0);
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["class"], "invalid_input");
}

#[test]
fn changelog_invalid_range_and_missing_repository_return_structured_failures() {
    let fixture = common::repository();
    let invalid = gv_in(&fixture.path, ["--json", "changelog", "v1...v2"]);
    assert!(!invalid.status.success());
    let invalid_reply: serde_json::Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(invalid_reply["class"], "invalid_input");

    let missing = fixture.path.join("missing-repository");
    let unavailable = gv_in(&missing, ["--json", "changelog", "v1..v2"]);
    assert!(!unavailable.status.success());
    let unavailable_reply: serde_json::Value = serde_json::from_slice(&unavailable.stdout).unwrap();
    assert_eq!(unavailable_reply["status"], "failure");
    assert!(unavailable_reply["class"].is_string());
}

#[test]
fn changelog_control_bytes_are_safe_in_text_and_json_output() {
    let fixture = common::repository();
    let first = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag_lightweight("v1", &first, false).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let second = fixture
        .repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "feat(cli): deploy \u{1b}[31mred",
            &tree,
            &[&parent],
        )
        .unwrap();
    let last = fixture.repo.find_object(second, None).unwrap();
    fixture.repo.tag_lightweight("v2", &last, false).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["changelog", "v1..v2"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "changelog", "changelog");
    let markdown = reply["result"]["data"]["markdown"].as_str().unwrap();
    assert!(markdown.contains("\\u{1b}"));
    assert!(!markdown.contains('\u{1b}'));

    let text = gv_in(&fixture.path, ["changelog", "v1..v2"]);
    assert!(text.status.success());
    let rendered = String::from_utf8(text.stdout).unwrap();
    assert_eq!(rendered, markdown);
    assert!(!rendered.contains('\u{1b}'));
}
