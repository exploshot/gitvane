#![cfg(unix)]

use std::fs;
use std::io::Cursor;
use std::num::IntErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use providers_remote::resolve_ssh_deployment_target;
use shared_errors::{RemoteConnectError, RemoteConnectPhase};
use shared_types::remote_connect::{
    RemoteConnectFailure, RemoteConnectFailureCode, SSH_CONFIG_PORT,
};
use shared_types::remote_consent::RemoteDeploymentTarget;

#[path = "../src/ssh_destination_capture.rs"]
mod capture;

const EXECUTABLE_MODE: u32 = 0o700;
const CONFIG_TIMEOUT_TEST_LIMIT: Duration = Duration::from_secs(15);
const OVERSIZED_OUTPUT_TEST_LIMIT: Duration = Duration::from_secs(5);
const OVERSIZED_OUTPUT_BYTES: usize = 16 * 1024 + 1;
const CAPTURE_TEST_MULTIPLIER: usize = 4;

#[test]
fn oversized_capture_never_retains_more_than_the_limit() {
    let input = vec![b'x'; capture::OUTPUT_LIMIT * CAPTURE_TEST_MULTIPLIER];
    let mut reader = Cursor::new(input);
    let mut bytes = Vec::new();
    loop {
        match capture::read_available(&mut reader, &mut bytes).unwrap() {
            capture::CaptureState::Pending => {}
            capture::CaptureState::TooLarge => break,
            capture::CaptureState::Complete => panic!("oversized input ended before refusal"),
        }
    }
    assert_eq!(bytes.len(), capture::OUTPUT_LIMIT);
    assert_eq!(reader.position(), (capture::OUTPUT_LIMIT + 1) as u64);
}

#[test]
fn oversized_capture_returns_cleanup_failure() {
    let error = capture::oversized_after_cleanup(Err(RemoteConnectError::ConsentUnreadable));
    assert!(matches!(error, RemoteConnectError::ConsentUnreadable));
}

#[test]
fn oversized_capture_returns_output_too_large_after_successful_cleanup() {
    let error = capture::oversized_after_cleanup(Ok(()));
    assert!(matches!(
        error,
        RemoteConnectError::OutputTooLarge { phase: RemoteConnectPhase::Capability }
    ));
}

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
fn malformed_ssh_config_port_reports_the_parse_failure() {
    let root = tempfile::tempdir().unwrap();
    let wrapper = root.path().join("ssh-wrapper");
    fs::write(
        &wrapper,
        "#!/bin/sh\nprintf 'hostname server.example.test\nuser alice\nport invalid\n'\n",
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();

    let error = resolve_ssh_deployment_target(&wrapper, &alias).unwrap_err();
    assert!(matches!(
        &error,
        RemoteConnectError::InvalidSshPort { source }
            if *source.kind() == IntErrorKind::InvalidDigit
    ));
    assert_eq!(
        RemoteConnectFailure::from_error(&error).code(),
        RemoteConnectFailureCode::InvalidSshPort
    );
}

#[test]
fn zero_ssh_config_port_reports_the_parse_failure() {
    let root = tempfile::tempdir().unwrap();
    let wrapper = root.path().join("ssh-wrapper");
    fs::write(&wrapper, "#!/bin/sh\nprintf 'hostname server.example.test\nuser alice\nport 0\n'\n")
        .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();

    let error = resolve_ssh_deployment_target(&wrapper, &alias).unwrap_err();
    assert!(matches!(
        &error,
        RemoteConnectError::InvalidSshPort { source } if *source.kind() == IntErrorKind::Zero
    ));
    assert_eq!(
        RemoteConnectFailure::from_error(&error).code(),
        RemoteConnectFailureCode::InvalidSshPort
    );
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

#[cfg(target_os = "linux")]
#[test]
fn timed_out_descendant_does_not_retain_the_reader_pipe() {
    let root = tempfile::tempdir().unwrap();
    let wrapper = root.path().join("ssh-wrapper");
    let pipe_file = root.path().join("stdout-pipe");
    let descendant_file = root.path().join("descendant.pid");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nreadlink /proc/$$/fd/1 > '{}'\nsleep 30 &\nprintf '%s' \"$!\" > '{}'\n",
            pipe_file.display(),
            descendant_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();

    let start = Instant::now();
    assert!(resolve_ssh_deployment_target(&wrapper, &alias).is_err());
    assert!(start.elapsed() < CONFIG_TIMEOUT_TEST_LIMIT);

    let pipe = fs::read_to_string(&pipe_file).unwrap();
    let retained = fs::read_dir("/proc/self/fd")
        .unwrap()
        .map(|entry| fs::read_link(entry.unwrap().path()))
        .any(|link| link.is_ok_and(|target| target.to_string_lossy() == pipe.trim()));
    let descendant = fs::read_to_string(&descendant_file).unwrap();
    std::process::Command::new("kill").arg(descendant).status().unwrap();
    assert!(!retained);
}

#[test]
fn oversized_ssh_configuration_stops_the_child_immediately() {
    let root = tempfile::tempdir().unwrap();
    let wrapper = root.path().join("ssh-wrapper");
    let pid_file = root.path().join("ssh.pid");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nprintf '%s' \"$$\" > '{}'\nprintf '%*s' {} ''\nexec sleep 30\n",
            pid_file.display(),
            OVERSIZED_OUTPUT_BYTES
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let alias = RemoteDeploymentTarget::new("box".to_owned(), None, SSH_CONFIG_PORT).unwrap();

    let start = Instant::now();
    let result = resolve_ssh_deployment_target(&wrapper, &alias);
    assert!(matches!(
        result,
        Err(RemoteConnectError::OutputTooLarge { phase: RemoteConnectPhase::Capability })
    ));
    assert!(start.elapsed() < OVERSIZED_OUTPUT_TEST_LIMIT);
    let pid = fs::read_to_string(&pid_file).unwrap();
    let status = std::process::Command::new("kill").arg("-0").arg(pid).status().unwrap();
    assert!(!status.success());
}
