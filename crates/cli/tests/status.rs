use crate::common;

use common::{TRACKED, assert_failure, assert_success, gv_in, json_in};
use std::process::{Command, Stdio};

const UNTRACKED: &str = "new file.txt";
const NESTED_UNTRACKED_ONE: &str = "untracked/one.txt";
const NESTED_UNTRACKED_TWO: &str = "untracked/two.txt";
const UNTRACKED_DIRECTORY: &str = "untracked/";
const SHOW_UNTRACKED_FILES_CONFIG: &str = "status.showUntrackedFiles";
const CONCURRENT_READERS: usize = 4;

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
fn status_untracked_modes_match_stock_git_in_json_and_table() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    std::fs::create_dir(fixture.path.join("untracked")).unwrap();
    for path in [NESTED_UNTRACKED_ONE, NESTED_UNTRACKED_TWO] {
        std::fs::write(fixture.path.join(path), "new\n").unwrap();
    }

    for (mode, stock_mode, expected_paths) in [
        ("no", "no", vec![TRACKED]),
        ("normal", "normal", vec![TRACKED, UNTRACKED_DIRECTORY]),
        ("all", "all", vec![TRACKED, NESTED_UNTRACKED_ONE, NESTED_UNTRACKED_TWO]),
        ("false", "no", vec![TRACKED]),
        ("true", "normal", vec![TRACKED, UNTRACKED_DIRECTORY]),
    ] {
        fixture.repo.config().unwrap().set_str(SHOW_UNTRACKED_FILES_CONFIG, stock_mode).unwrap();
        let stock = Command::new("git")
            .current_dir(&fixture.path)
            .args(["status", "--porcelain=v1"])
            .output()
            .unwrap();
        assert_eq!(
            stock.status.code(),
            Some(0),
            "{mode}: {}",
            String::from_utf8_lossy(&stock.stderr)
        );
        let stock_text = String::from_utf8(stock.stdout).unwrap();
        let mut stock_paths: Vec<_> = stock_text.lines().map(|line| &line[3..]).collect();
        stock_paths.sort_unstable();
        let mut expected_paths = expected_paths;
        expected_paths.sort_unstable();
        assert_eq!(stock_paths, expected_paths, "stock git {mode}");
        fixture.repo.config().unwrap().set_str(SHOW_UNTRACKED_FILES_CONFIG, mode).unwrap();

        let (exit, reply) = json_in(&fixture.path, ["status"]);
        assert_eq!(exit, 0, "gv status {mode}");
        assert_success(&reply, "status", "status");
        let entries = reply["result"]["data"]["entries"].as_array().unwrap();
        let mut actual_paths: Vec<_> =
            entries.iter().map(|entry| entry["path"].as_str().unwrap()).collect();
        actual_paths.sort_unstable();
        assert_eq!(actual_paths, stock_paths, "gv status --json {mode}");

        let human = gv_in(&fixture.path, ["status"]);
        assert_eq!(human.status.code(), Some(0), "gv status {mode}");
        let human_text = String::from_utf8(human.stdout).unwrap();
        let mut human_paths: Vec<_> = human_text
            .lines()
            .skip(3)
            .map(|line| line.split_whitespace().last().unwrap())
            .collect();
        human_paths.sort_unstable();
        assert_eq!(human_paths, stock_paths, "gv status table {mode}");
    }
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
fn concurrent_status_processes_return_the_same_repository_snapshot() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let mut children = Vec::with_capacity(CONCURRENT_READERS);
    for _ in 0..CONCURRENT_READERS {
        children.push(
            Command::new(env!("CARGO_BIN_EXE_gv"))
                .arg("--repo")
                .arg(&fixture.path)
                .args(["--json", "status"])
                .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir.path())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    assert_eq!(children.len(), CONCURRENT_READERS);
    let mut replies = Vec::with_capacity(children.len());
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_success(&reply, "status", "status");
        replies.push(reply);
    }
    assert_eq!(replies.len(), CONCURRENT_READERS);
    for reply in &replies[1..] {
        assert_eq!(reply, &replies[0]);
    }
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
fn status_discovers_repository_from_nested_directory() {
    let fixture = common::repository();
    fixture.repo.config().unwrap().set_str(SHOW_UNTRACKED_FILES_CONFIG, "all").unwrap();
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
    let human_text = String::from_utf8(human.stdout).unwrap();
    let human_paths: Vec<_> =
        human_text.lines().skip(3).map(|line| line.split_whitespace().last().unwrap()).collect();
    assert_eq!(human_paths.len(), expected_population);
    assert_eq!(human_paths[0], "file.txt");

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
fn repository_flag_displays_paths_from_process_directory() {
    let fixture = common::repository();
    fixture.repo.config().unwrap().set_str(SHOW_UNTRACKED_FILES_CONFIG, "all").unwrap();
    let selected = fixture.path.join("selected");
    let other = fixture.path.join("other");
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(&selected).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(selected.join("new.txt"), "new\n").unwrap();
    fixture.repo.config().unwrap().set_bool("status.relativePaths", true).unwrap();
    let expected_population = std::fs::read_dir(&selected).unwrap().count();
    assert!(expected_population > 0);
    assert_eq!(expected_population, 1);

    for (directory, expected_path) in
        [(outside.path(), "selected/new.txt"), (other.as_path(), "../selected/new.txt")]
    {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .current_dir(directory)
            .arg("--repo")
            .arg(&selected)
            .arg("status")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0));
        let text = String::from_utf8(output.stdout).unwrap();
        let paths: Vec<_> =
            text.lines().skip(3).map(|line| line.split_whitespace().last().unwrap()).collect();
        assert_eq!(paths.len(), expected_population);
        assert_eq!(paths[0], expected_path);
    }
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
