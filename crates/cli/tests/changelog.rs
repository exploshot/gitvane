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
            "feat(cli): release notes\n\nRefs PROJ-1702",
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
    assert_eq!(groups[0]["commits"][0]["ticketKeys"][0], "PROJ-1702");

    let text = gv_in(&fixture.path, ["changelog", "v1..v2"]);
    assert!(text.status.success());
    let rendered = String::from_utf8(text.stdout).unwrap();
    assert_eq!(rendered, reply["result"]["data"]["markdown"].as_str().unwrap());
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
