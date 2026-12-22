use crate::common;

use common::{TRACKED, assert_failure, json_in, repository};
use serde_json::Value;
use std::fs;
use std::path::Path;

const LITERAL_PATH: &str = "item[1].txt";
const PATTERN_MATCH: &str = "item1.txt";
const COLLIDING_PATH: &str = "git-raw-path:747261636b65642e747874";
const LOCK_CONTENT: &str = "foreign owner";
const INDEX_LOCK_FILE: &str = "index.lock";
const BUSY_EXIT: i32 = 6;

fn assert_exact_success(reply: &Value, command: &str, path: &str) {
    assert_eq!(reply["status"], "success", "{reply}");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], command);
    assert_eq!(reply["result"]["paths"], serde_json::json!([path]));
}

fn index_contains(repo: &git2::Repository, path: &str) -> bool {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index.get_path(Path::new(path), 0).is_some()
}

#[test]
fn exact_stage_distinguishes_a_literal_raw_path_prefix_from_its_decoded_neighbor() {
    let fixture = repository();
    fs::write(fixture.path.join(COLLIDING_PATH), "literal\n").unwrap();
    fs::write(fixture.path.join(TRACKED), "neighbor change\n").unwrap();
    let original_neighbor =
        fixture.repo.index().unwrap().get_path(Path::new(TRACKED), 0).unwrap().id;

    let (exit, reply) = json_in(&fixture.path, ["stage", "--exact", COLLIDING_PATH]);
    assert_eq!(exit, 0, "{reply}");
    assert_exact_success(&reply, "stage", COLLIDING_PATH);
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new(COLLIDING_PATH), 0).is_some());
    assert_eq!(index.get_path(Path::new(TRACKED), 0).unwrap().id, original_neighbor);
}

#[test]
fn exact_unstage_treats_pathspec_characters_as_a_literal_file() {
    let fixture = repository();
    fs::write(fixture.path.join(LITERAL_PATH), "literal\n").unwrap();
    fs::write(fixture.path.join(PATTERN_MATCH), "pattern match\n").unwrap();
    assert_eq!(json_in(&fixture.path, ["stage", "--exact", LITERAL_PATH]).0, 0);
    assert_eq!(json_in(&fixture.path, ["stage", "--exact", PATTERN_MATCH]).0, 0);

    let (exit, reply) = json_in(&fixture.path, ["unstage", "--exact", LITERAL_PATH]);
    assert_eq!(exit, 0, "{reply}");
    assert_exact_success(&reply, "unstage", LITERAL_PATH);
    assert!(!index_contains(&fixture.repo, LITERAL_PATH));
    assert!(index_contains(&fixture.repo, PATTERN_MATCH));
}

#[test]
fn exact_file_operations_report_a_held_index_lock_without_changing_the_index() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let lock = fixture.repo.path().join(INDEX_LOCK_FILE);
    for command in ["stage", "unstage"] {
        let before = fs::read(fixture.repo.path().join("index")).unwrap();
        fs::write(&lock, LOCK_CONTENT).unwrap();
        let (exit, reply) = json_in(&fixture.path, [command, "--exact", TRACKED]);
        assert_eq!(exit, BUSY_EXIT, "{reply}");
        assert_failure(&reply, "worktree_locked_by_agent", "busy");
        assert_eq!(fs::read(&lock).unwrap(), LOCK_CONTENT.as_bytes());
        assert_eq!(fs::read(fixture.repo.path().join("index")).unwrap(), before);
        fs::remove_file(&lock).unwrap();
        if command == "stage" {
            assert_eq!(json_in(&fixture.path, ["stage", "--exact", TRACKED]).0, 0);
        }
    }
}
