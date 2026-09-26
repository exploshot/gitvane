#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use providers_remote::resolve_ssh_deployment_target;
use shared_types::remote_connect::SSH_CONFIG_PORT;
use shared_types::remote_consent::RemoteDeploymentTarget;

const EXECUTABLE_MODE: u32 = 0o700;
const CONFIG_TIMEOUT_TEST_LIMIT: Duration = Duration::from_secs(15);

#[test]
fn changed_ssh_config_changes_the_approved_destination() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let wrapper = root.path().join("ssh-wrapper");
    fs::write(&wrapper, format!("#!/bin/sh\nexec ssh -F '{}' \"$@\"\n", config.display())).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();

    fs::write(&config, "Host box\n  HostName server-a.example.test\n  User alice\n  Port 2222\n")
        .unwrap();
    let first = resolve_ssh_deployment_target(&wrapper, &alias).unwrap();
    assert_eq!(first.host(), "server-a.example.test");
    assert_eq!(first.user(), Some("alice"));
    assert_eq!(first.port(), 2222);

    fs::write(&config, "Host box\n  HostName server-b.example.test\n  User bob\n  Port 2222\n")
        .unwrap();
    let second = resolve_ssh_deployment_target(&wrapper, &alias).unwrap();
    assert_eq!(second.host(), "server-b.example.test");
    assert_eq!(second.user(), Some("bob"));
    assert_ne!(first.consent_key(), second.consent_key());
}

#[test]
fn changed_proxy_command_changes_the_approved_route() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let wrapper = root.path().join("ssh-wrapper");
    fs::write(&wrapper, format!("#!/bin/sh\nexec ssh -F '{}' \"$@\"\n", config.display())).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();
    fs::write(&config, "Host box\n  HostName server.example.test\n  User alice\n  ProxyCommand ssh -W %h:%p gateway-a\n").unwrap();
    let first = resolve_ssh_deployment_target(&wrapper, &alias).unwrap();
    fs::write(&config, "Host box\n  HostName server.example.test\n  User alice\n  ProxyCommand ssh -W %h:%p gateway-b\n").unwrap();
    let second = resolve_ssh_deployment_target(&wrapper, &alias).unwrap();
    assert_ne!(first.consent_key(), second.consent_key());
}

#[test]
fn changed_proxy_jump_changes_the_approved_route() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let wrapper = root.path().join("ssh-wrapper");
    fs::write(&wrapper, format!("#!/bin/sh\nexec ssh -F '{}' \"$@\"\n", config.display())).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();
    fs::write(
        &config,
        "Host box\n  HostName server.example.test\n  User alice\n  ProxyJump gateway-a\n",
    )
    .unwrap();
    let first = resolve_ssh_deployment_target(&wrapper, &alias).unwrap();
    fs::write(
        &config,
        "Host box\n  HostName server.example.test\n  User alice\n  ProxyJump gateway-b\n",
    )
    .unwrap();
    let second = resolve_ssh_deployment_target(&wrapper, &alias).unwrap();
    assert_ne!(first.consent_key(), second.consent_key());
}

#[test]
fn explicit_user_and_port_take_precedence_over_ssh_config() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let wrapper = root.path().join("ssh-wrapper");
    fs::write(&wrapper, format!("#!/bin/sh\nexec ssh -F '{}' \"$@\"\n", config.display())).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    fs::write(&config, "Host box\n  HostName server-a.example.test\n  User alice\n  Port 2222\n")
        .unwrap();
    let target =
        RemoteDeploymentTarget::new("box".to_owned(), Some("bob".to_owned()), 2200).unwrap();
    let resolved = resolve_ssh_deployment_target(&wrapper, &target).unwrap();
    assert_eq!(resolved.host(), "server-a.example.test");
    assert_eq!(resolved.user(), Some("bob"));
    assert_eq!(resolved.port(), 2200);
}

#[test]
fn ipv6_hostname_is_a_valid_consent_destination() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let wrapper = root.path().join("ssh-wrapper");
    fs::write(&wrapper, format!("#!/bin/sh\nexec ssh -F '{}' \"$@\"\n", config.display())).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    fs::write(&config, "Host box\n  HostName 2001:db8::1\n  User alice\n  Port 2222\n").unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();

    let resolved = resolve_ssh_deployment_target(&wrapper, &alias).unwrap();
    assert_eq!(resolved.host(), "2001:db8::1");
    assert_eq!(resolved.user(), Some("alice"));
    assert_eq!(resolved.port(), 2222);
}

#[test]
fn hanging_ssh_configuration_is_stopped() {
    let root = tempfile::tempdir().unwrap();
    let wrapper = root.path().join("ssh-wrapper");
    fs::write(&wrapper, "#!/bin/sh\nexec sleep 30\n").unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();

    let start = Instant::now();
    assert!(resolve_ssh_deployment_target(&wrapper, &alias).is_err());
    assert!(start.elapsed() < CONFIG_TIMEOUT_TEST_LIMIT);
}
