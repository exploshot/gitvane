use clap::Parser;
use gitvane_cli::{Cli, Command};
use serde_json::Value;
use std::fs;
use std::process::Command as Process;

use crate::common;

#[test]
fn remote_host_commands_parse_without_repository_selection() {
    let commands = [
        ["gv", "remote-host", "hosts"].as_slice(),
        ["gv", "remote-host", "directory", "example", "/srv"].as_slice(),
        ["gv", "remote-host", "specs", "example"].as_slice(),
    ];
    assert_eq!(commands.len(), 3);
    for command in commands {
        let cli = Cli::try_parse_from(command).unwrap();
        assert!(matches!(cli.command, Command::RemoteHost { .. }));
        assert!(cli.global.repo.is_none());
    }
    let output = Cli::try_parse_from([
        "gv",
        "remote-host",
        "output",
        "--intent",
        "{}",
        "--artifact-dir",
        "/tmp/artifacts",
        "--profile-id",
        "reviewer",
        "--task-id",
        "task",
        "--input",
        "review",
    ])
    .unwrap();
    assert!(matches!(output.command, Command::RemoteHost { .. }));
}

#[test]
fn headless_remote_connect_rejects_malformed_intent_before_network() {
    let root = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "connect", "--intent", "{}", "--artifact-dir"])
        .arg(root.path())
        .arg("--json")
        .env("GITVANE_DATA_DIR", root.path().join("app-data"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "validation");
    assert_eq!(reply["class"], "invalid_input");
}

#[test]
fn worker_output_ack_without_a_live_session_is_typed_unavailable() {
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "ack", "--subscription", "1", "--delivered", "1", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(8));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "remote_transport");
    assert_eq!(reply["class"], "transport");
}

#[test]
fn ssh_hosts_have_human_and_typed_json_output_without_a_repository() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join(".ssh")).unwrap();
    fs::write(
        home.path().join(".ssh/config"),
        "Host build-box\n  HostName build.internal\n  User builder\n  Port 2222\n",
    )
    .unwrap();
    let human = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "hosts"])
        .env("HOME", home.path())
        .current_dir(home.path())
        .output()
        .unwrap();
    assert_eq!(human.status.code(), Some(0));
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("build-box"));
    assert!(text.contains("build.internal"));
    assert!(text.contains("builder"));
    assert!(text.contains("2222"));

    let json = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "hosts", "--json"])
        .env("HOME", home.path())
        .current_dir(home.path())
        .output()
        .unwrap();
    assert_eq!(json.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(reply["command"], "remote-host.hosts");
    assert_eq!(reply["result"]["hosts"][0]["alias"], "build-box");
    assert_eq!(reply["result"]["hosts"][0]["hostname"], "build.internal");
}

#[test]
fn invalid_remote_directory_has_a_typed_json_failure() {
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "directory", "example", "relative/path", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "ssh_directory");
    assert_eq!(reply["class"], "invalid_input");
}

#[test]
fn local_clone_requires_explicit_destination_approval() {
    let fixture = common::repository();
    let destination = fixture.temp.path().join("cloned");
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "local", &format!("file://{}", fixture.path.display())])
        .arg(&destination)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "validation");
    assert!(!destination.exists());
}

#[test]
fn remote_clone_refuses_local_transport_before_connecting() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("cloned");
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "remote", "--intent", "{}", "--artifact-dir"])
        .arg(root.path())
        .arg(format!("file://{}", root.path().display()))
        .arg(&destination)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(8));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "remote_clone");
    assert_eq!(reply["class"], "transport");
    assert!(!destination.exists());
}

#[test]
fn remote_clone_cancel_requires_a_complete_host_connection() {
    assert!(
        Cli::try_parse_from(["gv", "clone", "cancel", "remote-job", "--intent", "{}",]).is_err()
    );
}

#[test]
fn local_clone_returns_typed_progress_and_destination() {
    let fixture = common::repository();
    let destination = fixture.temp.path().join("cloned");
    let data_dir = fixture.temp.path().join("app-data");
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "local", &format!("file://{}", fixture.path.display())])
        .arg(&destination)
        .args(["--yes", "--json"])
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["command"], "clone.local");
    assert_eq!(reply["result"]["start"]["destination"], destination.to_str().unwrap());
    let updates = reply["result"]["updates"].as_array().unwrap();
    assert!(!updates.is_empty());
    assert_eq!(updates.last().unwrap()["kind"], "finished");
    assert!(destination.join(".git").exists());
}

#[test]
fn deployment_consent_list_and_revoke_use_cli_grantee_without_repository() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("app-data");
    let listed = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "consent", "list", "--json"])
        .env("GITVANE_DATA_DIR", &data_dir)
        .current_dir(root.path())
        .output()
        .unwrap();
    assert_eq!(listed.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(reply["command"], "remote-host.consent.list");
    assert_eq!(reply["result"]["grants"].as_array().unwrap().len(), 0);

    let revoked = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "consent", "revoke", "example", "--json"])
        .env("GITVANE_DATA_DIR", &data_dir)
        .current_dir(root.path())
        .output()
        .unwrap();
    assert_eq!(revoked.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&revoked.stdout).unwrap();
    assert_eq!(reply["command"], "remote-host.consent.revoke");
    assert_eq!(reply["result"], false);
}

#[test]
fn consent_grant_refuses_invalid_approved_request_before_persistence() {
    let root = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "consent", "grant", "--request", "{}", "--artifact-dir"])
        .arg(root.path())
        .arg("--json")
        .env("GITVANE_DATA_DIR", root.path().join("app-data"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "validation");
}

#[test]
fn consent_prepare_reports_missing_verified_artifacts_before_ssh() {
    let root = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "consent", "prepare", "example", "--artifact-dir"])
        .arg(root.path())
        .arg("--json")
        .env("GITVANE_DATA_DIR", root.path().join("app-data"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(8));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "remote_daemon_artifact_unavailable");
    assert_eq!(reply["class"], "transport");
}
