use clap::Parser;
use gitvane_cli::commands::remote_host::{
    RemoteHostCommand, RemoteHostProbe, connect_failure, release_transport_failure,
};
use gitvane_cli::reply::{EXIT_CREDENTIAL, EXIT_REFUSED, EXIT_UNAVAILABLE, Reply};
use gitvane_cli::{Cli, Command};
use gitvane_core::remote_connections::ReleaseTransportError;
use serde_json::Value;
use shared_errors::{RemoteConnectError, RemoteConnectPhase, SshDirectoryError};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_connect::RemoteConnectionCatalog;
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
    ResourceBundleStatus,
};
use shared_types::remote_protocol::{
    HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
    RemoteIncarnationId, RemoteSessionId, ServerWelcome,
};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command as Process;

const VALID_INTENT: &str = r#"{"schemaVersion":1,"host":"fixture.example.test","user":null,"port":22,"repository":{"label":"Fixture","path":"/srv/repo"}}"#;
const ARTIFACT_DIRECTORY: &str = "/tmp/fixture-artifacts";
const RESOURCE_DIRECTORY: &str = "/tmp/fixture-resources";

#[test]
fn remote_host_connect_result_is_a_probe_without_a_session_handle() {
    let session_id = RemoteSessionId::try_from("fixture-session-0001".to_owned()).unwrap();
    let incarnation = RemoteIncarnationId::try_from("fixture-incarnation-0001".to_owned()).unwrap();
    let version = ProtocolText::try_from("0.1.0".to_owned()).unwrap();
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("fixture-nonce-0001".to_owned()).unwrap(),
        session_id: session_id.clone(),
        incarnation: incarnation.clone(),
        daemon_version: version.clone(),
        request_bytes: 4096,
        response_bytes: 4096,
    };
    let grants = RepositoryGrants {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: CatalogMethod::RepositoryGrants,
        session_id,
        incarnation,
        host_grant_id: RemoteGrantId::try_from("fixture-host-grant-0001".to_owned()).unwrap(),
        repositories: vec![GrantedRepository {
            grant_id: RemoteGrantId::try_from("fixture-grant-0001".to_owned()).unwrap(),
            label: ProtocolText::try_from("Fixture".to_owned()).unwrap(),
            repository_path: "/srv/repo".to_owned(),
        }],
    };
    assert_eq!(grants.repositories.len(), 1);
    let catalog = RemoteConnectionCatalog::from_authenticated(&welcome, &grants, &version).unwrap();
    let probe = RemoteHostProbe::from_catalog(&catalog, ResourceBundleStatus::Available);
    let result = serde_json::to_value(&probe).unwrap();
    assert_eq!(result.as_object().unwrap().len(), 3);
    assert_eq!(result["kind"], "probe");
    assert_eq!(result["resourceBundleStatus"], "available");
    assert_eq!(result["repositories"].as_array().unwrap().len(), 1);
    assert_eq!(result["repositories"][0]["label"], "Fixture");
    assert_eq!(result["repositories"][0]["repositoryPath"], "/srv/repo");
    assert!(result.get("sessionId").is_none());
    assert!(result["repositories"][0].get("endpoint").is_none());
    assert!(!probe.text().contains("fixture-session-0001"));
    assert!(probe.text().starts_with("Connection probe succeeded"));

    let expected = [
        (ResourceBundleStatus::Unknown, "unknown", "unknown"),
        (ResourceBundleStatus::Missing, "missing", "missing"),
        (ResourceBundleStatus::FailedVerification, "failedVerification", "failed verification"),
        (ResourceBundleStatus::Available, "available", "available"),
    ];
    let covered: std::collections::BTreeSet<_> =
        expected.iter().map(|(_, wire, _)| *wire).collect();
    assert_eq!(covered.len(), expected.len());
    for (status, wire, text) in expected {
        let probe = RemoteHostProbe::from_catalog(&catalog, status);
        let result = serde_json::to_value(&probe).unwrap();
        assert_eq!(result["resourceBundleStatus"], wire);
        assert!(probe.text().contains(&format!("Resource bundle: {text}\n")));
        assert!(probe.text().ends_with("Fixture\t/srv/repo\n"));
    }
}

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
    let logs =
        Cli::try_parse_from(["gv", "remote", "worker", "logs", "--subscription", "42"]).unwrap();
    assert!(matches!(logs.command, Command::Remote { .. }));
    assert!(logs.global.repo.is_none());
}

#[test]
fn remote_host_connect_forwards_the_parsed_resource_directory() {
    let cli = Cli::try_parse_from([
        "gv",
        "remote-host",
        "connect",
        "--intent",
        VALID_INTENT,
        "--artifact-dir",
        ARTIFACT_DIRECTORY,
        "--resource-dir",
        RESOURCE_DIRECTORY,
    ])
    .unwrap();
    let Command::RemoteHost { command: RemoteHostCommand::Connect { connection } } = cli.command
    else {
        panic!("remote host connect command required");
    };
    assert_eq!(connection.resource_dir.as_deref(), Some(std::path::Path::new(RESOURCE_DIRECTORY)));

    let source = include_str!("../src/commands/remote_host.rs");
    let connect = source
        .split("pub(crate) async fn connect(")
        .nth(1)
        .unwrap()
        .split("pub fn release_transport_failure(")
        .next()
        .unwrap();
    let compact = connect.split_whitespace().collect::<String>();
    assert!(compact.contains("connect_headless_staged(&transport.config,intent)"));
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
fn remote_host_connect_json_keeps_typed_consent_and_authentication_refusals() {
    let failures = [
        (
            RemoteConnectError::ConsentMissing,
            "remote_connect_consent_missing",
            "refused",
            EXIT_REFUSED,
        ),
        (
            RemoteConnectError::AuthenticationRefused { phase: RemoteConnectPhase::Authentication },
            "remote_connect_authentication_refused",
            "credential",
            EXIT_CREDENTIAL,
        ),
    ];
    assert_eq!(failures.len(), 2);
    for (error, code, class, exit_code) in failures {
        let failure = connect_failure(error);
        let reply: Value =
            serde_json::from_str(&Reply::failure(&failure).to_json().unwrap()).unwrap();
        assert_eq!(reply["code"], code);
        assert_eq!(reply["class"], class);
        assert_eq!(failure.exit_code(), exit_code);
    }
}

#[test]
fn worker_logs_without_a_live_session_is_typed_unavailable() {
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote", "worker", "logs", "--subscription", "1", "--json"])
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "process_state_unavailable");
    assert_eq!(reply["class"], "unavailable");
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
    assert_eq!(start_reply["code"], "remote_session_unavailable");
    let cancel = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "cancel", "remote-job-1234567890", "--daemon"])
        .arg(&runtime)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(cancel.status.code(), Some(9));
    let cancel_reply: Value = serde_json::from_slice(&cancel.stdout).unwrap();
    assert_eq!(cancel_reply["code"], "remote_session_unavailable");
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

const UNUSABLE_KNOWN_HOSTS_REASON: &str = "known_hosts is a symlink";

#[test]
fn connect_keeps_the_ssh_directory_code_for_an_unusable_known_hosts() {
    let failure = release_transport_failure(ReleaseTransportError::KnownHosts(
        SshDirectoryError::HostTrustUnusable { reason: UNUSABLE_KNOWN_HOSTS_REASON },
    ));
    assert_eq!(failure.code(), "ssh_directory");
    assert_eq!(failure.exit_code(), EXIT_UNAVAILABLE);
}

#[test]
fn consent_preview_reports_ssh_directory_for_an_unusable_known_hosts() {
    let home = tempfile::tempdir().unwrap();
    let ssh_directory = home.path().join(".ssh");
    fs::create_dir(&ssh_directory).unwrap();
    fs::set_permissions(&ssh_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let target = home.path().join("elsewhere");
    fs::write(&target, "").unwrap();
    std::os::unix::fs::symlink(&target, ssh_directory.join("known_hosts")).unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["remote-host", "consent", "prepare", "example", "--artifact-dir"])
        .arg(home.path())
        .arg("--json")
        .env("HOME", home.path())
        .current_dir(home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(i32::from(EXIT_UNAVAILABLE)));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "ssh_directory");
}
