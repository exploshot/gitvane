#![cfg(unix)]

use std::path::PathBuf;
use std::time::Duration;

use providers_remote::{
    SshDirectoryConfig, SshHostSpecsConfig, TestSshInvocationError, list_remote_directory,
    probe_host_specs, validate_identity,
};
use shared_errors::{SshDirectoryError, SshHostSpecsError};
use shared_types::remote_connect::RemoteDirectoryRequest;
use shared_types::remote_host_specs::RemoteHostSpecsRequest;

const HOST_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-host-specs-shim.sh");
const DIRECTORY_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-directory-shim.sh");
const NOT_EXECUTABLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/not-executable");
const HOST: &str = "fixture.example.test";
const USER: &str = "fixture-user";
const PORT: u16 = 2222;
const PATH: &str = "/tmp";
const DEADLINE: Duration = Duration::from_secs(15);
const PREFLIGHT_CASES: [&str; 2] = ["known_hosts", "ssh_binary"];
const CALLER_IDENTITY_CASES: [(&str, &str, &str); 2] =
    [("-oProxyCommand=x", USER, "host"), (HOST, "bad\nuser", "user")];
const IDENTITY_CASES: [(&str, &str); 4] = [
    ("host", "host with spaces"),
    ("host", ""),
    ("user", "bad user"),
    ("user", "-oProxyCommand=touch /tmp/injected"),
];
const DIRECT_IDENTITY_CASES: [(&str, Option<&str>, Option<&str>); 4] = [
    ("host with spaces", Some(USER), Some("host")),
    (HOST, Some("bad user"), Some("user")),
    (HOST, Some("-oProxyCommand=touch /tmp/injected"), Some("user")),
    (HOST, Some(USER), None),
];

#[tokio::test]
async fn host_specs_uses_the_shared_preflight() {
    let host_root = tempfile::tempdir().expect("host identity fixture root");
    let host_binary = host_root.path().join("ssh-host-specs-shim.sh");
    std::os::unix::fs::symlink(HOST_SHIM, &host_binary).expect("host identity fixture shim");
    let host_known_hosts = host_root.path().join("known_hosts");
    std::fs::write(&host_known_hosts, b"fixture key\n").expect("host identity known hosts");
    let identity_population = CALLER_IDENTITY_CASES.iter().count();
    assert!(identity_population > 0);
    let mut identity_exercised = 0usize;
    for (host, user, field) in CALLER_IDENTITY_CASES {
        let host_config = SshHostSpecsConfig {
            ssh_binary: host_binary.clone(),
            known_hosts: host_known_hosts.clone(),
            timeout: DEADLINE,
        };
        let mut request = RemoteHostSpecsRequest::new(HOST.to_owned(), Some(USER.to_owned()), PORT)
            .expect("host identity request");
        request.host = host.to_owned();
        request.user = Some(user.to_owned());
        let result = probe_host_specs(host_config, &request).await;
        assert!(matches!(
            result,
            Err(SshHostSpecsError::InvalidRequest { field: actual }) if actual == field
        ));
        identity_exercised += 1;
    }
    assert_eq!(identity_exercised, identity_population);
    assert!(!host_root.path().join("argv").exists());
    let population = PREFLIGHT_CASES.iter().count();
    assert!(population > 0);
    let mut exercised = 0usize;
    for field in PREFLIGHT_CASES {
        let host_root = tempfile::tempdir().expect("host fixture root");
        let host_binary = host_root.path().join("ssh-host-specs-shim.sh");
        std::os::unix::fs::symlink(HOST_SHIM, &host_binary).expect("host fixture shim");
        let host_known_hosts = host_root.path().join("known_hosts");
        std::fs::write(&host_known_hosts, b"fixture key\n").expect("host known hosts");
        let mut host_config = SshHostSpecsConfig {
            ssh_binary: host_binary,
            known_hosts: host_known_hosts,
            timeout: DEADLINE,
        };
        apply_failure(&mut host_config.known_hosts, &mut host_config.ssh_binary, field);
        let host_request =
            RemoteHostSpecsRequest::new(HOST.to_owned(), Some(USER.to_owned()), PORT)
                .expect("host request");
        let host_result = probe_host_specs(host_config, &host_request).await;
        match field {
            "known_hosts" => {
                assert!(matches!(host_result, Err(SshHostSpecsError::HostTrustUnusable { .. })))
            }
            "ssh_binary" => assert!(matches!(
                host_result,
                Err(SshHostSpecsError::InvalidRequest { field: "ssh_binary" })
            )),
            _ => unreachable!(),
        }
        assert!(!host_root.path().join("argv").exists());
        exercised += 1;
    }
    assert_eq!(exercised, population);
}

#[tokio::test]
async fn directory_uses_the_shared_preflight() {
    let directory_root = tempfile::tempdir().expect("directory identity fixture root");
    let directory_binary = directory_root.path().join("ssh-directory-shim.sh");
    std::os::unix::fs::symlink(DIRECTORY_SHIM, &directory_binary)
        .expect("directory identity fixture shim");
    let directory_known_hosts = directory_root.path().join("known_hosts");
    std::fs::write(&directory_known_hosts, b"fixture key\n")
        .expect("directory identity known hosts");
    let identity_population = CALLER_IDENTITY_CASES.iter().count();
    assert!(identity_population > 0);
    let mut identity_exercised = 0usize;
    for (host, user, field) in CALLER_IDENTITY_CASES {
        let directory_config = SshDirectoryConfig {
            ssh_binary: directory_binary.clone(),
            known_hosts: directory_known_hosts.clone(),
            timeout: DEADLINE,
        };
        let mut request = RemoteDirectoryRequest::new(
            HOST.to_owned(),
            Some(USER.to_owned()),
            PORT,
            PATH.to_owned(),
        )
        .expect("directory identity request");
        request.host = host.to_owned();
        request.user = Some(user.to_owned());
        let result = list_remote_directory(directory_config, &request).await;
        assert!(matches!(
            result,
            Err(SshDirectoryError::InvalidRequest { field: actual }) if actual == field
        ));
        identity_exercised += 1;
    }
    assert_eq!(identity_exercised, identity_population);
    assert!(!directory_root.path().join("argv").exists());
    let population = PREFLIGHT_CASES.iter().count();
    assert!(population > 0);
    let mut exercised = 0usize;
    for field in PREFLIGHT_CASES {
        let directory_root = tempfile::tempdir().expect("directory fixture root");
        let directory_binary = directory_root.path().join("ssh-directory-shim.sh");
        std::os::unix::fs::symlink(DIRECTORY_SHIM, &directory_binary)
            .expect("directory fixture shim");
        let directory_known_hosts = directory_root.path().join("known_hosts");
        std::fs::write(&directory_known_hosts, b"fixture key\n").expect("directory known hosts");
        let mut directory_config = SshDirectoryConfig {
            ssh_binary: directory_binary,
            known_hosts: directory_known_hosts,
            timeout: DEADLINE,
        };
        apply_failure(&mut directory_config.known_hosts, &mut directory_config.ssh_binary, field);
        let directory_request = RemoteDirectoryRequest::new(
            HOST.to_owned(),
            Some(USER.to_owned()),
            PORT,
            PATH.to_owned(),
        )
        .expect("directory request");
        let directory_result = list_remote_directory(directory_config, &directory_request).await;
        match field {
            "known_hosts" => assert!(matches!(
                directory_result,
                Err(SshDirectoryError::HostTrustUnusable { .. })
            )),
            "ssh_binary" => assert!(matches!(
                directory_result,
                Err(SshDirectoryError::InvalidRequest { field: "ssh_binary" })
            )),
            _ => unreachable!(),
        }
        assert!(!directory_root.path().join("argv").exists());
        exercised += 1;
    }
    assert_eq!(exercised, population);
}

#[test]
fn shared_identity_preflight_rejects_malformed_and_option_injected_values() {
    let population = DIRECT_IDENTITY_CASES.iter().count();
    assert!(population > 0);
    let mut exercised = 0usize;
    for (host, user, expected_field) in DIRECT_IDENTITY_CASES {
        let result = validate_identity(host, user);
        match expected_field {
            Some(field) => assert!(matches!(
                result,
                Err(TestSshInvocationError::InvalidRequest { field: actual }) if actual == field
            )),
            None => assert!(result.is_ok()),
        }
        exercised += 1;
    }
    assert_eq!(exercised, population);
}

#[test]
fn both_request_types_reject_malformed_hosts_and_users() {
    let mut exercised = 0usize;
    for (field, value) in IDENTITY_CASES {
        let (host, user) = match field {
            "host" => (value, Some(USER)),
            "user" => (HOST, Some(value)),
            _ => unreachable!(),
        };
        let host_result =
            RemoteHostSpecsRequest::new(host.to_owned(), user.map(str::to_owned), PORT);
        assert!(matches!(
            host_result,
            Err(SshHostSpecsError::InvalidRequest { field: actual }) if actual == field
        ));
        let directory_result = RemoteDirectoryRequest::new(
            host.to_owned(),
            user.map(str::to_owned),
            PORT,
            PATH.to_owned(),
        );
        assert!(matches!(
            directory_result,
            Err(SshDirectoryError::InvalidRequest { field: actual }) if actual == field
        ));
        exercised += 2;
    }
    let population = IDENTITY_CASES.iter().count();
    assert!(population > 0);
    assert_eq!(exercised, population * 2);
}

fn apply_failure(known_hosts: &mut PathBuf, ssh_binary: &mut PathBuf, field: &str) {
    match field {
        "known_hosts" => *known_hosts = PathBuf::from("relative/known_hosts"),
        "ssh_binary" => *ssh_binary = PathBuf::from(NOT_EXECUTABLE),
        _ => unreachable!(),
    }
}
