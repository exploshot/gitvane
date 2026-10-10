use crate::common;

use common::{AUTHOR, EMAIL, TRACKED, assert_failure, assert_success, gv_in, json_in};
use std::path::Path;

#[test]
fn show_resolves_short_id_and_parent_expression() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "second\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
    let short = &fixture.head.to_string()[..8];
    for revision in [short, "HEAD~1"] {
        let (exit, reply) = json_in(&fixture.path, ["show", revision]);
        assert_eq!(exit, 0);
        assert_success(&reply, "show", "show");
        assert_eq!(reply["result"]["data"]["commit"]["sha"], fixture.head.to_string());
        let files = reply["result"]["data"]["files"].as_array().unwrap();
        assert_eq!(
            files.len(),
            fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap().len()
        );
        assert!(!files.is_empty());
        assert_eq!(files[0]["newPath"], TRACKED);
    }
    let human = gv_in(&fixture.path, ["show", short]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("commit "));
    assert!(text.contains(TRACKED));
}

#[test]
fn show_reads_text_blob_at_revision_and_reports_missing_path() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["show", &format!("{}:{TRACKED}", fixture.head)]);
    assert_eq!(exit, 0);
    assert_success(&reply, "show", "show");
    assert_eq!(reply["result"]["data"]["content"], "one\n");
    assert_eq!(reply["result"]["data"]["path"], TRACKED);

    let (exit, reply) = json_in(&fixture.path, ["show", &format!("{}:missing.txt", fixture.head)]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "revision_file_not_found", "not_found");
}

#[test]
fn show_refuses_binary_blob_at_revision() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join("binary.bin"), [0, 1, 2]).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("binary.bin")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let revision = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "binary", &tree, &[&parent])
        .unwrap();

    let (exit, reply) = json_in(&fixture.path, ["show", &format!("{revision}:binary.bin")]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "file_inspection_refused", "refused");
}
