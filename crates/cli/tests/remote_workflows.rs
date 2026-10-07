use clap::Parser;
use gitvane_cli::{Cli, Command};
use serde_json::Value;
use std::fs;
use std::process::Command as Process;

use crate::common;

const VALID_INTENT: &str = r#"{"schemaVersion":1,"host":"fixture.example.test","user":null,"port":22,"repository":{"label":"Fixture","path":"/srv/repo"}}"#;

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
    let output =
        Cli::try_parse_from(["gv", "remote-host", "output", "--subscription", "42"]).unwrap();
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
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "process_state_unavailable");
    assert_eq!(reply["class"], "unavailable");
}

#[test]
fn worker_output_read_without_live_daemon_is_typed_unavailable() {
    let runtime = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "output", "--subscription", "42", "--daemon"])
        .arg(runtime.path())
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "process_state_unavailable");
}

#[test]
fn worker_launch_requires_daemon_owned_session_before_ssh() {
    let root = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "launch", "--intent", VALID_INTENT, "--artifact-dir"])
        .arg(root.path())
        .args(["--profile-id", "reviewer", "--task-id", "task", "--input", "review", "--daemon"])
        .arg(root.path().join("missing-daemon"))
        .arg("--json")
        .env("GITVANE_DATA_DIR", root.path().join("app-data"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "process_state_unavailable");
    assert!(!reply["message"].as_str().unwrap().contains("artifact"));
}

#[test]
fn remote_clone_start_and_cancel_require_the_daemon_controller() {
    let root = tempfile::tempdir().unwrap();
    let runtime = root.path().join("missing-daemon");
    let start = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "remote", "--intent", VALID_INTENT, "--artifact-dir"])
        .arg(root.path())
        .args(["ssh://fixture.example.test/srv/repo.git"])
        .arg(root.path().join("clone"))
        .arg("--daemon")
        .arg(&runtime)
        .arg("--json")
        .env("GITVANE_DATA_DIR", root.path().join("app-data"))
        .output()
        .unwrap();
    assert_eq!(start.status.code(), Some(9));
    let start_reply: Value = serde_json::from_slice(&start.stdout).unwrap();
    assert_eq!(start_reply["code"], "process_state_unavailable");
    let cancel = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "cancel", "remote-job-1234567890", "--daemon"])
        .arg(&runtime)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(cancel.status.code(), Some(9));
    let cancel_reply: Value = serde_json::from_slice(&cancel.stdout).unwrap();
    assert_eq!(cancel_reply["code"], "process_state_unavailable");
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
fn clone_cancel_uses_only_the_live_job_id() {
    let cli =
        Cli::try_parse_from(["gv", "clone", "cancel", "remote-job", "--daemon", "/tmp/runtime"])
            .unwrap();
    assert!(matches!(cli.command, Command::Clone { .. }));
    assert_eq!(cli.global.daemon, Some("/tmp/runtime".into()));
}

#[test]
fn local_clone_requires_a_live_daemon_before_starting() {
    let fixture = common::repository();
    let destination = fixture.temp.path().join("cloned");
    let data_dir = fixture.temp.path().join("app-data");
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "local", &format!("file://{}", fixture.path.display())])
        .arg(&destination)
        .args(["--yes", "--json"])
        .env("GITVANE_DATA_DIR", &data_dir)
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "process_state_unavailable");
    assert!(!destination.exists());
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
