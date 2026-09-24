mod common;

use common::{assert_success, gv_in, json_in, TRACKED};

const UNTRACKED: &str = "new file.txt";

#[test]
fn status_reports_modified_and_untracked_entries_in_json_and_table() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), "new\n").unwrap();
    let expected = [TRACKED, UNTRACKED];
    let (exit, reply) = json_in(&fixture.path, ["status"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "status", "status");
    let status = &reply["result"]["data"];
    assert_eq!(status["headSha"], fixture.head.to_string());
    assert_eq!(status["detached"], false);
    let entries = status["entries"].as_array().unwrap();
    assert_eq!(entries.len(), expected.len());
    for path in expected {
        assert!(entries.iter().any(|entry| entry["path"] == path), "{path}");
    }
    let human = gv_in(&fixture.path, ["status"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.starts_with("On branch "));
    assert!(text.contains(TRACKED));
    assert!(text.contains(UNTRACKED));
    assert_eq!(text.lines().count(), 1 + 2 + expected.len());
}

#[test]
fn clean_status_is_explicit() {
    let fixture = common::repository();
    let human = gv_in(&fixture.path, ["status"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.ends_with("Working tree clean.\n"), "{text}");
}

#[test]
fn a_directory_without_a_repository_is_refused_with_a_nonzero_exit() {
    let temp = tempfile::tempdir().unwrap();
    let (exit, reply) = json_in(temp.path(), ["status"]);
    assert_ne!(exit, 0);
    assert_eq!(reply["status"], "failure");
    assert!(reply["code"].as_str().is_some_and(|code| !code.is_empty()));
}
