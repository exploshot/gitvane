#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use providers_remote::{
    SshDaemonLauncher, SshLauncherConfig, SshProbeConfig, SshTunnel, SshTunnelConfig,
    discover_ssh_host_for_consent, probe_daemon, resolve_ssh_deployment_target,
};
use shared_types::daemon_bootstrap::{
    BootstrapInstallDisposition, DaemonBootstrapReceipt, decode_bootstrap_request,
};
use shared_types::daemon_probe::{
    DAEMON_PROBE_PRODUCT, DAEMON_PROBE_SCHEMA_VERSION, DaemonProbeIdentity,
};
use shared_types::remote_consent::RemoteDeploymentTarget;

const RECORDER_SCRIPT: &str = "#!/bin/sh\nprintf '%s\\0' \"$@\" >\"${0%/*}/argv\"\nexit 255\n";
const RECORDER_NAME: &str = "ssh-recorder";
const KNOWN_HOSTS_NAME: &str = "known_hosts";
const ARGV_NAME: &str = "argv";
const EXECUTABLE_MODE: u32 = 0o755;
const HOST: &str = "fixture.example.test";
const USER: &str = "fixture-user";
const PORT: u16 = 2222;
const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const EXPECTED_SITES: usize = 5;
const LIVENESS_OPTIONS: [&str; 3] =
    ["ConnectTimeout=10", "ServerAliveInterval=5", "ServerAliveCountMax=3"];

struct Recorder {
    root: tempfile::TempDir,
}

impl Recorder {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join(RECORDER_NAME);
        fs::write(&script, RECORDER_SCRIPT).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
        fs::write(root.path().join(KNOWN_HOSTS_NAME), b"fixture host-key population\n").unwrap();
        Self { root }
    }

    fn ssh_binary(&self) -> PathBuf {
        self.root.path().join(RECORDER_NAME)
    }

    fn known_hosts(&self) -> PathBuf {
        self.root.path().join(KNOWN_HOSTS_NAME)
    }

    async fn arguments(&self) -> Vec<String> {
        let path = self.root.path().join(ARGV_NAME);
        tokio::time::timeout(DEADLINE, async {
            while !path.exists() {
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap();
        arguments_from(&path)
    }
}

fn arguments_from(path: &Path) -> Vec<String> {
    fs::read(path)
        .unwrap()
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8(part.to_vec()).unwrap())
        .collect()
}

fn identity() -> DaemonProbeIdentity {
    DaemonProbeIdentity {
        schema_version: DAEMON_PROBE_SCHEMA_VERSION,
        product: DAEMON_PROBE_PRODUCT.to_owned(),
        binary_version: "1.2.3".into(),
        protocol_version: 1,
        os: "linux".into(),
        arch: "x86_64".into(),
    }
}

fn receipt() -> DaemonBootstrapReceipt {
    let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon","binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION,"target":"x86_64-unknown-linux-musl","byteLength":1,"sha256":"a".repeat(64)});
    let wire = serde_json::json!({"schemaVersion":1,"managedHome":"/home/fixture","runtimeBase":"/run/user/1000","sessionId":"1".repeat(32),"artifactManifestJson":manifest.to_string(),"repositories":[{"label":"Fixture repository","path":"/srv/fixture-repo"}]});
    let request =
        decode_bootstrap_request(&serde_json::to_vec(&wire).unwrap(), env!("CARGO_PKG_VERSION"))
            .unwrap();
    DaemonBootstrapReceipt::prepared(&request, BootstrapInstallDisposition::Installed)
}

fn target() -> RemoteDeploymentTarget {
    RemoteDeploymentTarget::new(HOST.to_owned(), Some(USER.to_owned()), PORT).unwrap()
}

async fn destination_arguments() -> Vec<String> {
    let recorder = Recorder::new();
    let outcome = resolve_ssh_deployment_target(&recorder.ssh_binary(), &target());
    assert!(outcome.is_err());
    recorder.arguments().await
}

async fn staging_arguments() -> Vec<String> {
    let recorder = Recorder::new();
    let outcome = discover_ssh_host_for_consent(
        &target(),
        &target(),
        recorder.ssh_binary(),
        recorder.known_hosts(),
        &[],
    )
    .await;
    assert!(outcome.is_err());
    recorder.arguments().await
}

async fn launcher_arguments() -> Vec<String> {
    let recorder = Recorder::new();
    let config = SshLauncherConfig {
        ssh_binary: recorder.ssh_binary(),
        known_hosts: recorder.known_hosts(),
        host: HOST.to_owned(),
        user: Some(USER.to_owned()),
        port: PORT,
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
        graceful_timeout: Duration::from_millis(200),
    };
    let launcher = SshDaemonLauncher::start(config, &receipt()).unwrap();
    let arguments = recorder.arguments().await;
    drop(launcher);
    arguments
}

async fn probe_arguments() -> Vec<String> {
    let recorder = Recorder::new();
    let config = SshProbeConfig {
        ssh_binary: recorder.ssh_binary(),
        known_hosts: recorder.known_hosts(),
        host: HOST.to_owned(),
        user: Some(USER.to_owned()),
        port: PORT,
        remote_binary: PathBuf::from("/home/fixture/gitvane-daemon"),
        timeout: DEADLINE,
    };
    let outcome = probe_daemon(config, identity()).await;
    assert!(outcome.is_err());
    recorder.arguments().await
}

async fn tunnel_arguments() -> Vec<String> {
    let recorder = Recorder::new();
    let config = SshTunnelConfig {
        ssh_binary: recorder.ssh_binary(),
        known_hosts: recorder.known_hosts(),
        host: HOST.to_owned(),
        user: Some(USER.to_owned()),
        port: PORT,
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
        remote_socket: PathBuf::from("/run/user/1000/gitvane/daemon.sock"),
        startup_timeout: DEADLINE,
    };
    let outcome = SshTunnel::open(config).await;
    assert!(outcome.is_err());
    recorder.arguments().await
}

#[tokio::test]
async fn every_ssh_invocation_site_bounds_connect_and_liveness() {
    let sites = [
        ("ssh -G destination", destination_arguments().await),
        ("staging", staging_arguments().await),
        ("launcher", launcher_arguments().await),
        ("probe", probe_arguments().await),
        ("tunnel", tunnel_arguments().await),
    ];
    assert_eq!(sites.len(), EXPECTED_SITES);
    let observed = sites.iter().filter(|(_, arguments)| !arguments.is_empty()).count();
    assert_eq!(observed, EXPECTED_SITES);
    for (site, arguments) in &sites {
        for option in LIVENESS_OPTIONS {
            let occurrences =
                arguments.windows(2).filter(|pair| pair[0] == "-o" && pair[1] == option).count();
            assert_eq!(occurrences, 1, "{site}: {option}");
        }
    }
}
