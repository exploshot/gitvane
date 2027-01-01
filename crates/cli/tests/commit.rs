use crate::common;

use common::{configure_identity, json_ok};
use common::{gv_in, json_in, repository};
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::Command;

const ISOLATED_HOME: &str = "isolated-home";
const NEW_FILE: &str = "extra.txt";
const MESSAGE: &str = "add extra file";
const AMENDED_MESSAGE: &str = "add extra file, amended";

fn json_without_identity<I, S>(repository: &Path, arguments: I) -> (i32, serde_json::Value)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let isolated = repository.join(ISOLATED_HOME);
    fs::create_dir_all(&isolated).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .env("HOME", &isolated)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "")
        .env("GIT_CONFIG_COUNT", "0")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_AUTHOR_NAME")
        .env_remove("GIT_AUTHOR_EMAIL")
        .env_remove("EMAIL")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

#[test]
fn commit_lint_is_advisory_and_preserves_commit_outcome() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let signature = fixture.repo.signature().unwrap();
    for (path, subject) in [
        ("first.txt", "feat(editor): add composer"),
        ("second.txt", "fix(editor): keep draft"),
        ("third.txt", "feat(editor): show hints"),
    ] {
        test_support::write_and_stage(&fixture.repo, path, "content\n");
        let mut index = fixture.repo.index().unwrap();
        let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = fixture.repo.head().unwrap().peel_to_commit().unwrap();
        fixture
            .repo
            .commit(Some("HEAD"), &signature, &signature, subject, &tree, &[&parent])
            .unwrap();
    }
    test_support::write_and_stage(&fixture.repo, NEW_FILE, "content\n");
    let (exit, reply) = json_in(&fixture.path, ["commit", "--lint", "-m", MESSAGE]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "commit", "createCommit");
    assert!(reply["warning"].as_str().unwrap().contains("conventional subjects"));
}

#[test]
fn commit_refuses_without_configured_identity() {
    let fixture = repository();
    let (exit, reply) = json_without_identity(&fixture.path, ["commit", "-m", MESSAGE]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn repo_identity_reports_null_without_configured_identity() {
    let fixture = repository();
    let (exit, reply) = json_without_identity(&fixture.path, ["repo", "identity"]);
    assert_eq!(exit, 0);
    assert!(reply["result"].as_object().unwrap().contains_key("commit"));
    assert_eq!(reply["result"]["commit"], serde_json::Value::Null);
}

#[test]
fn commit_creates_commit_from_staged_tree() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    test_support::write_and_stage(&fixture.repo, NEW_FILE, "content\n");
    let reply = json_ok(&fixture.path, ["commit", "-m", MESSAGE], "commit", "createCommit");
    let new_oid = reply["result"]["data"]["commitOid"].as_str().unwrap();
    let commit = fixture.repo.find_commit(git2::Oid::from_str(new_oid).unwrap()).unwrap();
    assert_eq!(commit.message().unwrap(), format!("{MESSAGE}\n"));
    assert_eq!(commit.parent_id(0).unwrap(), fixture.head);
}

#[test]
fn commit_refuses_when_nothing_is_staged() {
    let stock = repository();
    let gv = repository();
    for fixture in [&stock, &gv] {
        configure_identity(&fixture.repo);
    }
    let stock_result = Command::new("git")
        .args(["commit", "-m", MESSAGE])
        .current_dir(&stock.path)
        .output()
        .unwrap();
    assert!(!stock_result.status.success());
    let (exit, reply) = json_in(&gv.path, ["commit", "-m", MESSAGE]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
    assert!(String::from_utf8_lossy(&stock_result.stdout).contains("nothing to commit"));
    assert!(reply["message"].as_str().unwrap().contains("no changes"));
    assert_eq!(stock.repo.head().unwrap().target(), Some(stock.head));
    assert_eq!(gv.repo.head().unwrap().target(), Some(gv.head));
}

#[test]
fn commit_amend_replaces_head_message_and_tree() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    test_support::write_and_stage(&fixture.repo, NEW_FILE, "content\n");
    let (exit, reply) = json_in(&fixture.path, ["commit", "-m", AMENDED_MESSAGE, "--amend"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "commit", "amendCommit");
    let new_oid = reply["result"]["data"]["commitOid"].as_str().unwrap();
    assert_ne!(new_oid, fixture.head.to_string());
    let commit = fixture.repo.find_commit(git2::Oid::from_str(new_oid).unwrap()).unwrap();
    assert_eq!(commit.message().unwrap(), format!("{AMENDED_MESSAGE}\n"));
    assert_eq!(commit.parent_count(), 0);
    let tree = commit.tree().unwrap();
    assert!(tree.get_path(Path::new(NEW_FILE)).is_ok());
}

#[test]
fn commit_amend_reset_author_takes_over_the_author_and_keeps_the_message() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let original = fixture.repo.find_commit(fixture.head).unwrap().message().unwrap().to_owned();
    let amend = |arguments: [&str; 2]| {
        let [flag, value] = arguments;
        let command = ["commit", "--amend", "--yes", flag, value];
        let command = command.into_iter().filter(|argument| !argument.is_empty());
        let (exit, reply) = json_in(&fixture.path, command.collect::<Vec<_>>());
        assert_eq!(exit, 0, "{reply}");
        let oid = reply["result"]["data"]["commitOid"].as_str().unwrap();
        let commit = fixture.repo.find_commit(git2::Oid::from_str(oid).unwrap()).unwrap();
        assert_eq!(commit.message().unwrap().trim_end(), original.trim_end());
        let author = commit.author();
        format!("{} <{}>", author.name().unwrap(), author.email().unwrap())
    };
    let named = "Named Person <named@example.test>";
    assert_eq!(amend(["--author", named]), named);
    let own = fixture.repo.signature().unwrap();
    let own = format!("{} <{}>", own.name().unwrap(), own.email().unwrap());
    assert_eq!(amend(["--reset-author", ""]), own);
}

#[test]
fn commit_amend_warns_on_stderr_when_head_is_already_on_a_remote() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    fixture.repo.remote("origin", "https://example.test/repo").unwrap();
    fixture.repo.reference("refs/remotes/origin/main", fixture.head, true, "fixture").unwrap();
    let output = gv_in(&fixture.path, ["commit", "-m", AMENDED_MESSAGE, "--amend", "--yes"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("already on"), "{stderr}");
    assert!(stderr.contains("origin/main"), "{stderr}");
}

#[test]
fn commit_amend_prints_no_warning_for_an_unpublished_commit() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let output = gv_in(&fixture.path, ["commit", "-m", AMENDED_MESSAGE, "--amend", "--yes"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.is_empty(), "{stderr}");
}

#[test]
fn commit_works_beside_a_cherry_pick_sequence_left_open() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    let sequencer = fixture.repo.path().join("sequencer");
    fs::create_dir(&sequencer).unwrap();
    let head = fixture.repo.head().unwrap().target().unwrap();
    fs::write(sequencer.join("todo"), format!("pick {head} left over\n")).unwrap();
    test_support::write_and_stage(&fixture.repo, NEW_FILE, "content\n");

    json_ok(&fixture.path, ["commit", "-m", MESSAGE], "commit", "createCommit");
}

#[test]
fn commit_works_during_a_bisect() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    fs::write(fixture.repo.path().join("BISECT_LOG"), "").unwrap();
    test_support::write_and_stage(&fixture.repo, NEW_FILE, "content\n");

    json_ok(&fixture.path, ["commit", "-m", MESSAGE], "commit", "createCommit");
}
