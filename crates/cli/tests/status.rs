mod common;

use common::{assert_success, gv_in, json_in, TRACKED};
use std::process::Command;

const UNTRACKED: &str = "new file.txt";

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
fn clean_status_is_explicit() {
    let fixture = common::repository();
    let human = gv_in(&fixture.path, ["status"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.ends_with("Working tree clean.\n"), "{text}");
}

#[test]
fn a_directory_without_a_repository_is_refused_with_a_nonzero_exit() {
    let temp = tempfile::tempdir().unwrap();
    let (exit, reply) = json_in(temp.path(), ["status"]);
    assert_ne!(exit, 0);
    assert_eq!(reply["status"], "failure");
    assert!(reply["code"].as_str().is_some_and(|code| !code.is_empty()));
    assert!(reply["message"].as_str().is_some_and(|message| message.contains("discover")));
}

#[test]
fn status_discovers_repository_from_nested_directory() {
    let fixture = common::repository();
    let nested = fixture.path.join("sub").join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("file.txt"), "new\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&nested)
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let discovered: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let (root_exit, root) = json_in(&fixture.path, ["status"]);
    assert_eq!(root_exit, 0);
    assert_eq!(discovered, root);
    let entries = discovered["result"]["data"]["entries"].as_array().unwrap();
    let expected_population = std::fs::read_dir(&nested).unwrap().count();
    assert!(expected_population > 0);
    assert_eq!(entries.len(), expected_population);
    assert_eq!(entries[0]["path"], "sub/nested/file.txt");

    let human =
        Command::new(env!("CARGO_BIN_EXE_gv")).current_dir(&nested).arg("status").output().unwrap();
    assert_eq!(human.status.code(), Some(0));
    assert!(String::from_utf8(human.stdout).unwrap().contains("sub/nested/file.txt"));

    let branch = Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&nested)
        .args(["branch", "list", "--json"])
        .output()
        .unwrap();
    assert_eq!(branch.status.code(), Some(0));
    let discovered_branches: serde_json::Value = serde_json::from_slice(&branch.stdout).unwrap();
    let (branch_exit, root_branches) = json_in(&fixture.path, ["branch", "list"]);
    assert_eq!(branch_exit, 0);
    assert_eq!(discovered_branches, root_branches);
    let branches = discovered_branches["result"]["data"].as_array().unwrap();
    let expected_branches = fixture.repo.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(expected_branches > 0);
    assert_eq!(branches.len(), expected_branches);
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
fn git_dir_environment_selects_the_repository_with_an_explicit_worktree() {
    let fixture = common::repository();
    let outside = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(outside.path())
        .env("GIT_DIR", fixture.path.join(".git"))
        .env("GIT_WORK_TREE", &fixture.path)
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

#[test]
fn git_ceiling_directories_stops_repository_discovery() {
    let fixture = common::repository();
    let nested = fixture.path.join("sub").join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    let without_ceiling = Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&nested)
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert_eq!(without_ceiling.status.code(), Some(0));
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&nested)
        .env("GIT_CEILING_DIRECTORIES", &fixture.path)
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert_ne!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "failure");
}
