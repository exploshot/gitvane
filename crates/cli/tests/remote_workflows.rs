use serde_json::Value;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command as Process;

const VALID_INTENT: &str = r#"{"schemaVersion":1,"host":"fixture.example.test","user":null,"port":22,"repository":{"label":"Fixture","path":"/srv/repo"}}"#;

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
fn worker_logs_without_daemon_token_is_typed_refusal() {
    let runtime = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote", "worker", "logs", "--subscription", "42", "--daemon"])
        .arg(runtime.path())
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(4));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "credential_file");
}

#[test]
fn worker_launch_requires_daemon_owned_session_before_ssh() {
    let root = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote", "worker", "launch", "--intent", VALID_INTENT, "--artifact-dir"])
        .arg(root.path())
        .args(["--profile-id", "reviewer", "--task-id", "task", "--input", "review", "--daemon"])
        .arg(root.path().join("missing-daemon"))
        .arg("--json")
        .env("GITVANE_DATA_DIR", root.path().join("app-data"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "remote_session_unavailable");
    assert!(!reply["message"].as_str().unwrap().contains("artifact"));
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
fn deployment_consent_list_and_revoke_use_cli_grantee_without_repository() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("app-data");
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let ssh = bin.join("ssh");
    fs::write(&ssh, "#!/bin/sh\nprintf 'hostname example\\nuser operator\\nport 22\\n'\n").unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let listed = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "consent", "list", "--json"])
        .env("GITVANE_DATA_DIR", &data_dir)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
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
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .current_dir(root.path())
        .output()
        .unwrap();
    assert_eq!(revoked.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&revoked.stdout).unwrap();
    assert_eq!(reply["command"], "remote-host.consent.revoke");
    assert_eq!(reply["result"]["revoked"], false);
    assert!(reply["result"]["key"].as_str().is_some());
}

#[test]
fn consent_revoke_resolves_alias_and_proxy_to_the_recorded_key() {
    const ALIAS: &str = "build-alias";
    const RESOLVED: &str = "build.example.test";
    const USER: &str = "builder";
    const PORT: u16 = 2222;
    const PROXY: &str = "jump.example.test";
    const DIGEST: &str = "aa11bb22cc33dd44ee55ff6600778899aabbccddeeff00112233445566778899";
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("app-data");
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let ssh = bin.join("ssh");
    fs::write(
        &ssh,
        format!("#!/bin/sh\nprintf 'hostname {RESOLVED}\\nuser {USER}\\nport {PORT}\\nproxyjump {PROXY}\\n'\n"),
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let target = RemoteDeploymentTarget::new(RESOLVED.to_owned(), Some(USER.to_owned()), PORT)
        .unwrap()
        .with_proxy_jump(Some(PROXY.to_owned()))
        .unwrap();
    let approved = RemoteDeploymentConsentRequest::new(
        target.clone(),
        vec![RemoteConsentArtifact {
            target: DaemonArtifactTarget::X86_64UnknownLinuxMusl,
            binary_version: "1.0.0".to_owned(),
            protocol_version: 1,
            sha256: DIGEST.to_owned(),
            byte_length: 1,
        }],
    )
    .unwrap();
    let database = store::open_app_sql_store(&data_dir).unwrap();
    store::record_remote_deployment_consent(&database, store::DurableGrantee::Cli, &approved)
        .unwrap();
    crate::common::close_gui_owner(&database, &data_dir);
    drop(database);
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "consent", "revoke", ALIAS, "--json"])
        .env("GITVANE_DATA_DIR", &data_dir)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["result"]["key"], target.consent_key());
    assert_eq!(reply["result"]["revoked"], true);
    let database = store::open_peer_sql_store(&data_dir).unwrap();
    assert!(
        store::list_remote_deployment_consent(&database, store::DurableGrantee::Cli)
            .unwrap()
            .grants
            .is_empty()
    );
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
