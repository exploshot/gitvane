use crate::common;

use common::{assert_success, gv_in, json_in};

#[test]
fn undo_list_reports_an_empty_journal_in_json_and_human_output() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["undo", "--list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "undo.list", "listUndoSteps");
    let data = &reply["result"]["data"];
    assert!(data["entries"].as_array().unwrap().is_empty());
    assert!(data["unreadableEntries"].as_array().unwrap().is_empty());

    let human = gv_in(&fixture.path, ["undo", "--list"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("No undo steps."));
}

#[test]
fn undo_without_list_is_refused_rather_than_silently_doing_nothing() {
    let fixture = common::repository();
    let human = gv_in(&fixture.path, ["undo"]);
    assert!(!human.status.success());
    assert!(!String::from_utf8(human.stderr).unwrap().is_empty());
}
