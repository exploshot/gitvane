use crate::common;

use common::{TRACKED, assert_failure, assert_success, gv_in, json_in};
use gitvane_cli::target::PathDisplay;
use shared_types::{MergeState, RepositoryStatus};
use std::process::Command;

const UNTRACKED: &str = "new file.txt";
const SHOW_UNTRACKED_FILES_CONFIG: &str = "status.showUntrackedFiles";

#[test]
fn status_does_not_call_an_unfinished_merge_clean_when_no_paths_differ() {
    let status = RepositoryStatus {
        head: Some("main".to_owned()),
        head_sha: None,
        detached: false,
        merge_state: Some(MergeState { source_ref: None }),
        jujutsu: false,
        lore: false,
        entries: Vec::new(),
    };
    let text = gitvane_cli::views::status(&status, &PathDisplay::RootRelative).unwrap();
    assert!(text.contains("Merging unknown source into main\n"));
    assert!(text.ends_with("Merge in progress; commit to finish.\n"));
}

#[test]
fn status_reports_modified_and_untracked_entries_in_json_and_table() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), "new\n").unwrap();
    let expected = [TRACKED, UNTRACKED];
    let (exit, reply) = json_in(&fixture.path, ["status"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "status", "status");
    let status = &reply["result"]["data"];
    assert!(status.get("mergeState").is_none());
    assert_eq!(status["headSha"], fixture.head.to_string());
    assert_eq!(status["detached"], false);
    let entries = status["entries"].as_array().unwrap();
    assert_eq!(entries.len(), expected.len());
    for path in expected {
        assert!(entries.iter().any(|entry| entry["path"] == path), "{path}");
    }
    let human = gv_in(&fixture.path, ["status"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.starts_with("On branch "));
    assert!(text.contains(TRACKED));
    assert!(text.contains(UNTRACKED));
    assert_eq!(text.lines().count(), 1 + 2 + expected.len());
}

#[test]
fn status_short_lists_untracked_and_modified_paths_like_git() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), "new\n").unwrap();
    let short = gv_in(&fixture.path, ["status", "--short"]);
    assert!(short.status.success());
    let text = String::from_utf8(short.stdout).unwrap();
    assert_eq!(text, format!(" M {TRACKED}\n?? \"{UNTRACKED}\"\n"));
}

#[test]
fn a_directory_without_a_repository_is_not_found_like_git() {
    let temp = tempfile::tempdir().unwrap();
    let stock = Command::new("git").arg("status").current_dir(temp.path()).output().unwrap();
    assert!(!stock.status.success());
    assert!(String::from_utf8_lossy(&stock.stderr).contains("not a git repository"));
    let (exit, reply) = json_in(temp.path(), ["status"]);
    assert_eq!(exit, 3);
    assert_failure(&reply, "repository_not_found", "not_found");
    assert!(reply["message"].as_str().unwrap().contains("no git repository"));
}

#[test]
fn status_paths_match_git_from_subdirectory_for_both_relative_paths_settings() {
    let fixture = common::repository();
    fixture.repo.config().unwrap().set_str(SHOW_UNTRACKED_FILES_CONFIG, "all").unwrap();
    let nested = fixture.path.join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    std::fs::write(nested.join("new.txt"), "new\n").unwrap();
    let expected_population = [fixture.path.join(TRACKED), nested.join("new.txt")]
        .iter()
        .filter(|path| path.is_file())
        .count();
    assert!(expected_population > 0);
    assert_eq!(expected_population, 2);

    for relative_paths in [true, false] {
        fixture.repo.config().unwrap().set_bool("status.relativePaths", relative_paths).unwrap();
        let stock = Command::new("git")
            .current_dir(&nested)
            .args(["status", "--short", "--untracked-files=all"])
            .output()
            .unwrap();
        assert_eq!(stock.status.code(), Some(0));
        let stock_text = String::from_utf8(stock.stdout).unwrap();
        let stock_paths: Vec<_> = stock_text.lines().map(|line| &line[3..]).collect();
        assert_eq!(stock_paths.len(), expected_population);

        let human = Command::new(env!("CARGO_BIN_EXE_gv"))
            .current_dir(&nested)
            .arg("status")
            .output()
            .unwrap();
        assert_eq!(human.status.code(), Some(0));
        let human_text = String::from_utf8(human.stdout).unwrap();
        let human_paths: Vec<_> = human_text
            .lines()
            .skip(3)
            .map(|line| line.split_whitespace().last().unwrap())
            .collect();
        assert_eq!(human_paths.len(), stock_paths.len());
        for path in &stock_paths {
            assert!(human_paths.contains(path), "{human_text}");
        }

        let json = Command::new(env!("CARGO_BIN_EXE_gv"))
            .current_dir(&nested)
            .args(["status", "--json"])
            .output()
            .unwrap();
        assert_eq!(json.status.code(), Some(0));
        let reply: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        let entries = reply["result"]["data"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), stock_paths.len());
        assert!(entries.iter().any(|entry| entry["path"] == TRACKED));
        assert!(entries.iter().any(|entry| entry["path"] == "sub/new.txt"));
    }
}

#[test]
fn repository_flag_discovers_from_a_nested_directory() {
    let fixture = common::repository();
    let nested = fixture.path.join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&nested)
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let discovered: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let (expected_exit, expected) = json_in(&fixture.path, ["status"]);
    assert_eq!(expected_exit, 0);
    assert_eq!(discovered, expected);
}

#[test]
fn explicit_repository_overrides_git_dir_and_git_work_tree() {
    let selected = common::repository();
    let foreign = common::repository();
    std::fs::write(selected.path.join(TRACKED), "selected change\n").unwrap();
    let (expected_exit, expected) = json_in(&selected.path, ["status"]);
    assert_eq!(expected_exit, 0);
    let entries = expected["result"]["data"]["entries"].as_array().unwrap();
    assert!(!entries.is_empty());
    for work_tree in [None, Some(foreign.path.as_path())] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command
            .current_dir(&foreign.path)
            .arg("--repo")
            .arg(&selected.path)
            .env("GIT_DIR", foreign.path.join(".git"))
            .args(["status", "--json"]);
        if let Some(path) = work_tree {
            command.env("GIT_WORK_TREE", path);
        } else {
            command.env_remove("GIT_WORK_TREE");
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        let discovered: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(discovered, expected);
    }
}
