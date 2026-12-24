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
fn undo_without_a_recorded_step_is_refused() {
    let fixture = common::repository();
    let human = gv_in(&fixture.path, ["undo"]);
    assert!(!human.status.success());
    assert!(!String::from_utf8(human.stderr).unwrap().is_empty());
}

#[test]
fn published_commit_undo_requires_yes_and_redo_reuses_the_entry() {
    let fixture = common::repository();
    common::configure_noninteractive(&fixture.repo);
    std::fs::write(fixture.path.join(common::TRACKED), b"published change\n").unwrap();
    test_support::stage(&fixture.repo, common::TRACKED);
    let (exit, created) = json_in(&fixture.path, ["commit", "-m", "published"]);
    assert_eq!(exit, 0, "{created}");
    let head = fixture.repo.head().unwrap().target().unwrap();
    fixture.repo.reference("refs/remotes/origin/main", head, true, "fetched").unwrap();
    let index = fixture.repo.index().unwrap().write_tree().unwrap();
    let (exit, refused) = json_in(&fixture.path, ["undo"]);
    assert_ne!(exit, 0, "{refused}");
    assert!(refused.to_string().contains("--yes"), "{refused}");
    assert_eq!(fixture.repo.head().unwrap().target().unwrap(), head);
    let (exit, undone) = json_in(&fixture.path, ["undo", "--yes"]);
    assert_eq!(exit, 0, "{undone}");
    assert_success(&undone, "undo", "undo");
    assert_eq!(fixture.repo.head().unwrap().target().unwrap(), fixture.head);
    assert_eq!(fixture.repo.index().unwrap().write_tree().unwrap(), index);
    assert_eq!(std::fs::read(fixture.path.join(common::TRACKED)).unwrap(), b"published change\n");
    let id = undone["result"]["data"]["step"]["entryId"].as_str().unwrap();
    let (exit, redone) = json_in(&fixture.path, ["redo", id]);
    assert_eq!(exit, 0, "{redone}");
    assert_success(&redone, "redo", "redo");
    assert_eq!(fixture.repo.head().unwrap().target().unwrap(), head);
    let (exit, listing) = json_in(&fixture.path, ["undo", "--list"]);
    assert_eq!(exit, 0);
    assert_eq!(listing["result"]["data"]["entries"].as_array().unwrap().len(), 1);
}
