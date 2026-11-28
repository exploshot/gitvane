use crate::common;

use common::{TRACKED, assert_failure, assert_success, gv_in, json_in};

#[test]
fn ls_tree_lists_entries_and_honours_path_and_flags() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["ls-tree", "HEAD"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "ls-tree", "ls-tree");
    let entries = reply["result"]["data"].as_array().unwrap();
    let tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    assert!(!tree.is_empty());
    assert_eq!(entries.len(), tree.len());
    assert_eq!(entries[0]["path"], TRACKED);
    assert_eq!(entries[0]["kind"], "blob");

    let human = gv_in(&fixture.path, ["ls-tree", "HEAD"]);
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(&format!("100644 blob {}\t{TRACKED}", tree.get(0).unwrap().id())));

    let names = gv_in(&fixture.path, ["ls-tree", "-r", "--name-only", "HEAD"]);
    assert_eq!(String::from_utf8(names.stdout).unwrap(), format!("{TRACKED}\n"));
}

#[test]
fn ls_tree_reports_unknown_revision() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["ls-tree", "missing-revision"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "revision_not_found", "not_found");
}
