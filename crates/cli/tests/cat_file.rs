use crate::common;

use common::{TRACKED, assert_failure, gv_in, json_in};
use std::io::Write;
use std::process::Stdio;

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
fn cat_file_batch_reads_a_path_with_a_control_character() {
    let fixture = common::repository();
    common::commit_file(&fixture, "tab\tname", "body");
    let blob = fixture.repo.blob(b"body").unwrap();
    let mut child = common::gv_command(&fixture.path, ["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    child.stdin.take().unwrap().write_all(b"HEAD:tab\tname\n").unwrap();
    let output = child.wait_with_output().unwrap();

    assert!(output.status.success());
    assert_eq!(output.stdout, format!("{blob} blob 4\nbody\n").into_bytes());
}

#[test]
fn cat_file_batch_answers_every_name_from_standard_input() {
    let fixture = common::repository();
    let bytes = [0_u8, 159, b'\n', 7];
    common::commit_file(&fixture, "raw.bin", bytes);
    let blob = fixture.repo.blob(&bytes).unwrap();
    let mut child = common::gv_command(&fixture.path, ["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    child.stdin.take().unwrap().write_all(b"HEAD:raw.bin\nHEAD:absent\n").unwrap();
    let output = child.wait_with_output().unwrap();

    assert!(output.status.success());
    let mut expected = format!("{blob} blob {}\n", bytes.len()).into_bytes();
    expected.extend(bytes);
    expected.extend(b"\nHEAD:absent missing\n");
    assert_eq!(output.stdout, expected);
}
