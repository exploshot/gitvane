#![cfg(target_os = "linux")]

use providers_remote::{SshTunnel, SshTunnelConfig};
use std::fs;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");

#[tokio::test]
async fn owned_open_reports_changed_host_key_without_retrying_ssh() {
    let root = tempfile::tempdir().unwrap();
    let hosts = root.path().join("known_hosts");
    fs::write(&hosts, b"populated fixture trust\n").unwrap();
    fs::write(root.path().join("shim-host-key-changed"), b"").unwrap();
    let binary = root.path().join("ssh-shim.sh");
    std::os::unix::fs::symlink(SSH_SHIM, &binary).unwrap();
    let error = match SshTunnel::open_owned(SshTunnelConfig {
        ssh_binary: binary,
        known_hosts: hosts,
        host: "fixture.example.test".into(),
        user: None,
        port: 22,
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
        remote_socket: "/run/fixture.sock".into(),
        startup_timeout: WAIT,
    })
    .await
    {
        Ok(_) => panic!("changed host key must block tunnel startup"),
        Err(error) => error,
    };
    let public = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
    assert_eq!(
        public.code(),
        shared_types::remote_connect::RemoteConnectFailureCode::HostKeyChanged
    );
    assert_eq!(fs::read_to_string(root.path().join("calls")).unwrap().lines().count(), 1);
}
