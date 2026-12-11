use crate::common;

use common::{NESTED, TRACKED, assert_failure, assert_success, commit_file, gv_in, json_in, paths};

#[test]
fn ls_tree_distinguishes_recursive_path_and_file_listings() {
    let fixture = common::repository();
    commit_file(&fixture, NESTED, "inner\n");
    let tree = fixture.repo.head().unwrap().peel_to_tree().unwrap();
    assert!(tree.len() > 1);

    let (exit, shallow) = json_in(&fixture.path, ["ls-tree", "HEAD"]);
    assert_eq!(exit, 0);
    assert_success(&shallow, "ls-tree", "ls-tree");
    assert_eq!(paths(&shallow).len(), tree.len());
    assert!(paths(&shallow).contains(&"dir".to_owned()));

    let (_, recursive) = json_in(&fixture.path, ["ls-tree", "-r", "HEAD"]);
    assert_eq!(paths(&recursive), [NESTED, TRACKED]);

    let (_, entry) = json_in(&fixture.path, ["ls-tree", "HEAD", "dir"]);
    assert_eq!(paths(&entry), ["dir"]);
    let (_, inside) = json_in(&fixture.path, ["ls-tree", "HEAD", "dir/"]);
    assert_eq!(paths(&inside), [NESTED]);

    let (_, file) = json_in(&fixture.path, ["ls-tree", "HEAD", TRACKED]);
    assert_eq!(paths(&file), [TRACKED]);

    let names = gv_in(&fixture.path, ["ls-tree", "-r", "--name-only", "HEAD"]);
    assert_eq!(String::from_utf8(names.stdout).unwrap(), format!("{NESTED}\n{TRACKED}\n"));
    let plain = gv_in(&fixture.path, ["ls-tree", "HEAD", TRACKED]);
    assert!(String::from_utf8(plain.stdout).unwrap().contains("100644 blob "));
}

#[test]
fn ls_tree_reports_unknown_revision_and_absent_path() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["ls-tree", "missing-revision"]);
    assert_eq!(exit, 3);
    assert_failure(&reply, "revision_not_found", "not_found");
    let (exit, reply) = json_in(&fixture.path, ["ls-tree", "HEAD", "absent"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "revision_file_not_found", "not_found");
}
