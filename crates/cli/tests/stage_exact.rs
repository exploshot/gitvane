use crate::common;

use common::{TRACKED, assert_failure, json_in, repository};
use serde_json::Value;
use std::fs;
use std::path::Path;

const LITERAL_PATH: &str = "item[1].txt";
const PATTERN_MATCH: &str = "item1.txt";
const COLLIDING_PATH: &str = "git-raw-path:747261636b65642e747874";
const LOCK_CONTENT: &str = "foreign owner";
const OUTSIDE_PATH: &str = "../outside.txt";
const MISSING_PATH: &str = "missing.txt";
const INDEX_LOCK_FILE: &str = "index.lock";
const IGNORED_PATH: &str = "secret.log";
const INVALID_INPUT_EXIT: i32 = 2;
const UNMATCHED_EXIT: i32 = 128;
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
fn exact_unstage_distinguishes_a_literal_raw_path_prefix_from_its_decoded_neighbor() {
    let fixture = repository();
    fs::write(fixture.path.join(COLLIDING_PATH), "literal\n").unwrap();
    fs::write(fixture.path.join(TRACKED), "neighbor change\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(COLLIDING_PATH)).unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let staged_neighbor = index.get_path(Path::new(TRACKED), 0).unwrap().id;
    drop(index);

    let (exit, reply) = json_in(&fixture.path, ["unstage", "--exact", COLLIDING_PATH]);
    assert_eq!(exit, 0, "{reply}");
    assert_exact_success(&reply, "unstage", COLLIDING_PATH);
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new(COLLIDING_PATH), 0).is_none());
    assert_eq!(index.get_path(Path::new(TRACKED), 0).unwrap().id, staged_neighbor);
}

#[test]
fn exact_missing_literal_raw_path_prefix_reports_the_requested_path() {
    let fixture = repository();
    let before = fs::read(fixture.repo.path().join("index")).unwrap();
    let expected = format!("pathspec '{COLLIDING_PATH}' did not match any files");

    for command in ["stage", "unstage"] {
        let (exit, reply) = json_in(&fixture.path, [command, "--exact", COLLIDING_PATH]);
        assert_eq!(exit, UNMATCHED_EXIT, "{reply}");
        assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
        assert_eq!(reply["message"], expected);
        assert_eq!(fs::read(fixture.repo.path().join("index")).unwrap(), before);
    }
}

#[test]
fn exact_stage_treats_pathspec_characters_as_a_literal_file() {
    let fixture = repository();
    fs::write(fixture.path.join(LITERAL_PATH), "literal\n").unwrap();
    fs::write(fixture.path.join(PATTERN_MATCH), "pattern match\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["stage", "--exact", LITERAL_PATH]);
    assert_eq!(exit, 0, "{reply}");
    assert_exact_success(&reply, "stage", LITERAL_PATH);
    assert!(index_contains(&fixture.repo, LITERAL_PATH));
    assert!(!index_contains(&fixture.repo, PATTERN_MATCH));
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
fn exact_stage_uses_gui_file_behavior_for_an_ignored_path() {
    let fixture = repository();
    fs::write(fixture.path.join(".gitignore"), format!("{IGNORED_PATH}\n")).unwrap();
    fs::write(fixture.path.join(IGNORED_PATH), "secret\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["stage", "--exact", IGNORED_PATH]);
    assert_eq!(exit, 0, "{reply}");
    assert_exact_success(&reply, "stage", IGNORED_PATH);
    assert!(index_contains(&fixture.repo, IGNORED_PATH));
}

#[test]
fn exact_file_operations_preserve_gui_validation_errors() {
    let fixture = repository();
    let before = fs::read(fixture.repo.path().join("index")).unwrap();
    for command in ["stage", "unstage"] {
        for path in [MISSING_PATH, OUTSIDE_PATH] {
            let (exit, reply) = json_in(&fixture.path, [command, "--exact", path]);
            assert_eq!(
                exit,
                if path == MISSING_PATH { UNMATCHED_EXIT } else { INVALID_INPUT_EXIT },
                "{reply}"
            );
            let code = if path == MISSING_PATH { "stage_pathspec_unmatched" } else { "validation" };
            assert_failure(&reply, code, "invalid_input");
            assert_eq!(fs::read(fixture.repo.path().join("index")).unwrap(), before);
        }
    }
}

#[test]
fn exact_requires_one_path_and_refuses_other_staging_modes() {
    let fixture = repository();
    fs::write(fixture.path.join("other.txt"), "other\n").unwrap();
    let before = fs::read(fixture.repo.path().join("index")).unwrap();
    for command in ["stage", "unstage"] {
        for args in [vec!["--exact"], vec!["--exact", TRACKED, "other.txt"]] {
            let mut request = vec![command];
            request.extend(args);
            let (exit, reply) = json_in(&fixture.path, request);
            assert_eq!(exit, INVALID_INPUT_EXIT, "{reply}");
            assert_failure(&reply, "validation", "invalid_input");
        }
        let (exit, reply) =
            json_in(&fixture.path, [command, "--exact", "--hunk", "invalid", TRACKED]);
        assert_eq!(exit, INVALID_INPUT_EXIT, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
    let (exit, reply) = json_in(&fixture.path, ["stage", "--exact", "--force", TRACKED]);
    assert_eq!(exit, INVALID_INPUT_EXIT, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
    assert_eq!(fs::read(fixture.repo.path().join("index")).unwrap(), before);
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
