use crate::common;

use common::{AUTHOR, EMAIL, gv, gv_in, json_in, repository};
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::Command;

const ISOLATED_HOME: &str = "isolated-home";
const NEW_FILE: &str = "extra.txt";
const MESSAGE: &str = "add extra file";
const AMENDED_MESSAGE: &str = "add extra file, amended";

fn configure_identity(repo: &git2::Repository) {
    let mut config = repo.config().unwrap();
    config.set_str("user.name", AUTHOR).unwrap();
    config.set_str("user.email", EMAIL).unwrap();
}

fn stage_new_file(path: &Path, repo: &git2::Repository, name: &str, content: &str) {
    fs::write(path.join(name), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(name)).unwrap();
    index.write().unwrap();
}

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
fn commit_rejects_missing_message_flag() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["commit"]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn insights_messages_json_reports_repository_sample() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["insights", "messages"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["command"], "insights.messages");
    assert_eq!(reply["result"]["sampledCommits"], 1);
    assert_eq!(reply["result"]["conventionalPercent"], 0);
    assert_eq!(reply["result"]["availability"], "available");
}

#[test]
fn insights_messages_missing_repository_returns_typed_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("deleted");
    let (exit, reply) = json_in(&missing, ["insights", "messages"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["command"], "insights.messages");
    assert_eq!(reply["result"]["availability"], "unavailable");
    assert_eq!(reply["result"]["unavailableReason"], "repository");
    assert_eq!(reply["result"]["sampledCommits"], 0);
    assert_eq!(reply["result"]["historyComplete"], false);
}

#[test]
fn insights_messages_missing_remote_session_returns_typed_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("deleted-session");
    let output = gv([
        OsStr::new("insights"),
        OsStr::new("messages"),
        OsStr::new("--remote"),
        missing.as_os_str(),
        OsStr::new("--grant"),
        OsStr::new("main"),
        OsStr::new("--json"),
    ]);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["command"], "insights.messages");
    assert_eq!(reply["result"]["availability"], "unavailable");
    assert_eq!(reply["result"]["unavailableReason"], "remoteSession");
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
        stage_new_file(&fixture.path, &fixture.repo, path, "content\n");
        let mut index = fixture.repo.index().unwrap();
        let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = fixture.repo.head().unwrap().peel_to_commit().unwrap();
        fixture
            .repo
            .commit(Some("HEAD"), &signature, &signature, subject, &tree, &[&parent])
            .unwrap();
    }
    stage_new_file(&fixture.path, &fixture.repo, NEW_FILE, "content\n");
    let (exit, reply) = json_in(&fixture.path, ["commit", "--lint", "-m", MESSAGE]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "commit", "createCommit");
    assert!(reply["warning"].as_str().unwrap().contains("conventional subjects"));
}

#[test]
fn commit_rejects_empty_message_at_clap_layer() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["commit", "-m", ""]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn commit_refuses_without_configured_identity() {
    let fixture = repository();
    let (exit, reply) = json_without_identity(&fixture.path, ["commit", "-m", MESSAGE]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
    assert_eq!(reply["message"], "no commit identity is configured for this repository");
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
fn commit_whitespace_only_message_is_refused_by_git_engine_as_internal() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    stage_new_file(&fixture.path, &fixture.repo, NEW_FILE, "content\n");
    let (exit, reply) = json_in(&fixture.path, ["commit", "-m", " "]);
    assert_eq!(exit, common::INTERNAL_EXIT);
    common::assert_failure(&reply, "commit", "internal");
}

#[test]
fn commit_creates_commit_from_staged_tree() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    stage_new_file(&fixture.path, &fixture.repo, NEW_FILE, "content\n");
    let (exit, reply) = json_in(&fixture.path, ["commit", "-m", MESSAGE]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "commit", "createCommit");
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
    stage_new_file(&fixture.path, &fixture.repo, NEW_FILE, "content\n");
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
fn commit_prints_human_readable_text() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    stage_new_file(&fixture.path, &fixture.repo, NEW_FILE, "content\n");
    let output = gv_in(&fixture.path, ["commit", "-m", MESSAGE]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("Created commit "), "{stdout}");
}

#[test]
fn commit_prints_successful_hook_output_on_stderr_like_git() {
    use std::os::unix::fs::PermissionsExt;

    const HOOK_STDOUT: &str = "hook stdout marker";
    const HOOK_STDERR: &str = "hook stderr marker";
    const HOOK_SCRIPT: &str =
        "#!/bin/sh\nprintf 'hook stdout marker\\n'\nprintf 'hook stderr marker\\n' >&2\n";

    let fixture = repository();
    configure_identity(&fixture.repo);
    stage_new_file(&fixture.path, &fixture.repo, NEW_FILE, "content\n");
    let hook = fixture.repo.path().join("hooks/pre-commit");
    fs::write(&hook, HOOK_SCRIPT).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let output = gv_in(&fixture.path, ["commit", "-m", MESSAGE]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains(HOOK_STDOUT), "{stdout}");
    assert!(stderr.contains(HOOK_STDOUT), "{stderr}");
    assert!(stderr.contains(HOOK_STDERR), "{stderr}");
}
