#![cfg(unix)]

use providers_remote::{MAX_SSH_CONFIG_FILE_BYTES, list_ssh_config_hosts_at};
use shared_errors::SshConfigError;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

fn write_config(home: &Path, contents: &str) {
    let ssh_dir = home.join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::write(ssh_dir.join("config"), contents).unwrap();
}

fn assert_non_regular_file_returns_promptly(home: &Path) {
    let home = home.to_path_buf();
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        sender.send(list_ssh_config_hosts_at(&home)).unwrap();
    });
    let outcome = receiver.recv_timeout(Duration::from_secs(3));

    match outcome {
        Ok(Err(SshConfigError::NonRegularFile)) => {}
        Ok(other) => panic!("expected SshConfigError::NonRegularFile, got {other:?}"),
        Err(error) => panic!("config reader blocked on a non-regular file: {error:?}"),
    }
    reader.join().unwrap();
}

#[test]
fn parses_a_realistic_multi_host_config() {
    let root = tempfile::tempdir().unwrap();
    let fixture = [
        ("staging", "staging.example.test", "deploy0", 2200u16),
        ("prod-app", "prod-app.example.test", "deploy1", 2201u16),
        ("build-box", "build-box.example.test", "deploy2", 2202u16),
    ];
    let mut config = String::new();
    for (alias, hostname, user, port) in fixture {
        config.push_str(&format!(
            "Host {alias}\n  HostName {hostname}\n  User {user}\n  Port {port}\n  IdentityFile ~/.ssh/id_{alias}\n\n"
        ));
    }
    write_config(root.path(), &config);

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(fixture.len(), result.hosts.len());
    for (alias, hostname, user, port) in fixture {
        let host = result
            .hosts
            .iter()
            .find(|host| host.alias == alias)
            .unwrap_or_else(|| panic!("missing host for alias {alias}"));
        assert_eq!(host.hostname, Some(hostname.to_owned()));
        assert_eq!(host.user, Some(user.to_owned()));
        assert_eq!(host.port, Some(port));
    }
}

#[test]
fn a_malformed_port_value_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    write_config(root.path(), "Host broken\n  HostName broken.example.test\n  Port not-a-number\n");

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::Malformed { line, reason }) => {
            assert_eq!(line, 3);
            assert_eq!(reason, "Port is not a number");
        }
        other => panic!("expected SshConfigError::Malformed, got {other:?}"),
    }
}

#[test]
fn a_config_file_larger_than_the_size_limit_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let line = format!("#{}\n", "p".repeat(120));
    let repeats = MAX_SSH_CONFIG_FILE_BYTES / line.len() + 8;
    let config = line.repeat(repeats);
    assert!(config.len() > MAX_SSH_CONFIG_FILE_BYTES);
    write_config(root.path(), &config);

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::TooLarge { maximum }) => assert_eq!(maximum, MAX_SSH_CONFIG_FILE_BYTES),
        other => panic!("expected SshConfigError::TooLarge, got {other:?}"),
    }
}

#[test]
fn config_and_included_fifos_without_writers_are_rejected_before_open() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    let config = ssh_dir.join("config");
    let status = Command::new("mkfifo").arg(&config).status().unwrap();
    assert!(status.success());
    assert_non_regular_file_returns_promptly(root.path());

    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    let included = ssh_dir.join("included.conf");
    let status = Command::new("mkfifo").arg(&included).status().unwrap();
    assert!(status.success());
    write_config(root.path(), "Include included.conf\n");

    assert_non_regular_file_returns_promptly(root.path());
}

#[test]
fn literal_include_is_followed_and_contributes_hosts() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::write(
        ssh_dir.join("extra.conf"),
        "Host included-host\n  HostName included.example.test\n  User svc\n  Port 2201\n",
    )
    .unwrap();
    write_config(
        root.path(),
        "Host root-host\n  HostName root.example.test\n\nInclude extra.conf\n",
    );

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 2);
    let included = result.hosts.iter().find(|host| host.alias == "included-host").unwrap();
    assert_eq!(included.hostname, Some("included.example.test".to_owned()));
    assert_eq!(included.user, Some("svc".to_owned()));
    assert_eq!(included.port, Some(2201));
}

#[test]
fn an_include_that_escapes_the_ssh_directory_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(
        outside.path().join("secrets.conf"),
        "Host outside\n  HostName outside.example.test\n",
    )
    .unwrap();
    write_config(
        root.path(),
        &format!("Include {}\n", outside.path().join("secrets.conf").display()),
    );

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::IncludeEscapesSshDirectory { line }) => assert_eq!(line, 1),
        other => panic!("expected SshConfigError::IncludeEscapesSshDirectory, got {other:?}"),
    }
}

#[test]
fn an_include_cycle_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::write(ssh_dir.join("a.conf"), "Include b.conf\nHost a-host\n  HostName a.example.test\n")
        .unwrap();
    fs::write(ssh_dir.join("b.conf"), "Include a.conf\nHost b-host\n  HostName b.example.test\n")
        .unwrap();
    write_config(root.path(), "Include a.conf\n");

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::IncludeCycle { .. }) => {}
        other => panic!("expected SshConfigError::IncludeCycle, got {other:?}"),
    }
}
