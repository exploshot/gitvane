use crate::common;

use common::{TRACKED, assert_failure, assert_success, commit_file, gv_in, json_in};

#[test]
fn cat_file_prints_object_types() {
    let fixture = common::repository();
    let blob = format!("HEAD:{TRACKED}");
    for (object, kind) in [("HEAD", "commit"), ("HEAD^{tree}", "tree"), (blob.as_str(), "blob")] {
        let (exit, reply) = json_in(&fixture.path, ["cat-file", "-t", object]);
        assert_eq!(exit, 0);
        assert_success(&reply, "cat-file", "cat-file");
        assert_eq!(reply["result"]["data"], kind);
        let human = gv_in(&fixture.path, ["cat-file", "-t", object]);
        assert_eq!(String::from_utf8(human.stdout).unwrap(), format!("{kind}\n"));
    }
}

#[test]
fn cat_file_pretty_prints_blob_commit_and_tree() {
    let fixture = common::repository();
    let blob = format!("HEAD:{TRACKED}");
    let (exit, reply) = json_in(&fixture.path, ["cat-file", "-p", &blob]);
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["data"]["pretty"], "one\n");

    let commit = gv_in(&fixture.path, ["cat-file", "-p", "HEAD"]);
    let text = String::from_utf8(commit.stdout).unwrap();
    let tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    assert!(text.starts_with(&format!("tree {}\n", tree.id())));
    assert!(text.contains("fixture"));

    let listing = gv_in(&fixture.path, ["cat-file", "-p", "HEAD^{tree}"]);
    let text = String::from_utf8(listing.stdout).unwrap();
    assert!(!tree.is_empty());
    assert_eq!(text.lines().count(), tree.len());
    assert!(text.contains(&format!("100644 blob {}\t{TRACKED}", tree.get(0).unwrap().id())));
}

#[test]
fn cat_file_reports_unknown_object_and_requires_one_mode() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["cat-file", "-t", "missing-object"]);
    assert_eq!(exit, 3);
    assert_failure(&reply, "revision_not_found", "not_found");
    assert!(!gv_in(&fixture.path, ["cat-file", "HEAD"]).status.success());
    assert!(!gv_in(&fixture.path, ["cat-file", "-t", "-p", "HEAD"]).status.success());
}

#[test]
fn cat_file_types_a_binary_blob_that_pretty_print_refuses() {
    let fixture = common::repository();
    commit_file(&fixture, "binary.dat", [0xff_u8, 0xfe, 0x61]);
    let (exit, reply) = json_in(&fixture.path, ["cat-file", "-t", "HEAD:binary.dat"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["data"], "blob");
    let (exit, reply) = json_in(&fixture.path, ["cat-file", "-p", "HEAD:binary.dat"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "file_inspection_refused", "refused");
}
