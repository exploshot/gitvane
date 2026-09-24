mod common;

use common::{gv_in, json_in, repository, TRACKED};
use serde_json::Value;
use std::fs;
use std::path::Path;

const OUTSIDE_REPO_PATH: &str = "../outside.txt";
const NEW_FILE: &str = "new.txt";

fn assert_stage_success(reply: &Value, command: &str, expected_paths: &[&str]) {
    assert_eq!(reply["status"], "success", "{reply}");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], command);
    let paths: Vec<&str> =
        reply["result"]["paths"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(paths, expected_paths);
}

fn indexed_paths(repo: &git2::Repository) -> Vec<String> {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index.iter().map(|entry| String::from_utf8(entry.path).unwrap()).collect()
}

#[test]
fn stage_rejects_missing_paths_argument() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage"]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn stage_rejects_empty_path() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage", ""]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn stage_rejects_path_outside_repository() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage", OUTSIDE_REPO_PATH]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn stage_adds_new_and_modified_paths_to_index() {
    let fixture = repository();
    fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", TRACKED, NEW_FILE]);
    assert_eq!(exit, 0);
    assert_stage_success(&reply, "stage", &[TRACKED, NEW_FILE]);
    let staged = indexed_paths(&fixture.repo);
    assert!(staged.iter().any(|path| path == TRACKED), "{staged:?}");
    assert!(staged.iter().any(|path| path == NEW_FILE), "{staged:?}");
}

#[test]
fn stage_stops_after_first_failure_but_keeps_earlier_mutations() {
    let fixture = repository();
    fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", NEW_FILE, OUTSIDE_REPO_PATH]);
    assert_ne!(exit, 0);
    common::assert_failure(&reply, "validation", "invalid_input");
    let staged = indexed_paths(&fixture.repo);
    assert!(staged.iter().any(|path| path == NEW_FILE), "{staged:?}");
}

#[test]
fn unstage_resets_index_entry_to_head() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let (stage_exit, _) = json_in(&fixture.path, ["stage", TRACKED]);
    assert_eq!(stage_exit, 0);
    let (exit, reply) = json_in(&fixture.path, ["unstage", TRACKED]);
    assert_eq!(exit, 0);
    assert_stage_success(&reply, "unstage", &[TRACKED]);
    let head_tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    let head_entry = head_tree.get_path(Path::new(TRACKED)).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    let index_entry = index.get_path(Path::new(TRACKED), 0).unwrap();
    assert_eq!(index_entry.id, head_entry.id());
}

#[test]
fn stage_prints_human_readable_text() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let output = gv_in(&fixture.path, ["stage", TRACKED]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout, format!("Staged {TRACKED}\n"));
}

#[test]
fn unstage_prints_human_readable_text() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    json_in(&fixture.path, ["stage", TRACKED]);
    let output = gv_in(&fixture.path, ["unstage", TRACKED]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout, format!("Unstaged {TRACKED}\n"));
}
