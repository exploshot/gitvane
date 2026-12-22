use super::{parse, prepare};
use serde_json::json;
use shared_errors::DaemonBootstrapError;
use std::fs;
use std::os::unix::fs::PermissionsExt;

const GROUP_WRITABLE_MODE: u32 = 0o775;
const PRIVATE_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;

#[test]
fn configured_agent_is_absolute_versioned_bounded_and_strict() {
    let valid = json!({"version":1,"sshAgentSocket":"/run/user/1000/gitvane-agent/socket"});
    assert_eq!(
        parse(&serde_json::to_vec(&valid).unwrap()).unwrap().ssh_agent_socket,
        std::path::Path::new("/run/user/1000/gitvane-agent/socket")
    );
    let mut checked = 0;
    for invalid in [
        json!({"version":2,"sshAgentSocket":"/socket"}),
        json!({"version":1,"sshAgentSocket":"relative/socket"}),
        json!({"version":1,"sshAgentSocket":"/socket\n"}),
        json!({"version":1,"sshAgentSocket":"/socket","token":"unsupported"}),
        json!({"version":1}),
        json!({"version":1,"sshAgentSocket":format!("/{}", "x".repeat(4096))}),
    ] {
        assert!(parse(&serde_json::to_vec(&invalid).unwrap()).is_err());
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 6);
}

#[test]
fn present_host_config_under_group_writable_config_reports_unsafe_ancestor() {
    const CHILD_HOME: &str = "GITVANE_HOST_TRANSPORT_CHILD_HOME";
    if let Some(home) = std::env::var_os(CHILD_HOME) {
        let error = prepare().err().unwrap();
        match error {
            DaemonBootstrapError::UnsafeAncestry { path, reason, mode, .. } => {
                assert_eq!(path, std::path::PathBuf::from(home).join(".config"));
                assert!(reason.contains("writable"));
                assert_eq!(mode, GROUP_WRITABLE_MODE);
            }
            other => panic!("unexpected error: {other:?}"),
        }
        return;
    }
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().canonicalize().unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(PRIVATE_MODE)).unwrap();
    let config = home.join(".config");
    let gitvane = config.join("gitvane");
    fs::create_dir_all(&gitvane).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(GROUP_WRITABLE_MODE)).unwrap();
    fs::set_permissions(&gitvane, fs::Permissions::from_mode(PRIVATE_MODE)).unwrap();
    let file = gitvane.join(super::CONFIG_FILE);
    fs::write(&file, b"{}").unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(FILE_MODE)).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "host_transport::tests::present_host_config_under_group_writable_config_reports_unsafe_ancestor",
        ])
        .env("HOME", &home)
        .env(CHILD_HOME, &home)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8(output.stdout).unwrap().contains("1 passed"));
}
