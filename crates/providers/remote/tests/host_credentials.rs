#![cfg(unix)]

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIntent,
};
use providers_remote::HostSshAgent;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Command;

const AGENT_VARIABLE: &str = "SSH_AUTH_SOCK";
const TEST_AGENT_VARIABLE: &str = "NGG_1351_TEST_AGENT_SOCKET";
const EXPOSED_SOCKET_TEST: &str =
    "host_agent_rejects_exposed_socket_on_configuration_and_revalidation";
const PRIVATE_SOCKET_MODE: u32 = 0o600;
const EXPOSED_SOCKET_MODES: [u32; 2] = [0o660, 0o606];

#[test]
fn host_agent_requires_an_owned_socket_in_a_private_directory() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let canonical = root.path().canonicalize().unwrap();
    let socket = canonical.join("agent");
    let _listener = UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(PRIVATE_SOCKET_MODE))
        .unwrap();
    assert!(HostSshAgent::configured(socket.clone()).is_ok());
    let file = canonical.join("file");
    std::fs::write(&file, b"not an agent").unwrap();
    let link = canonical.join("linked-agent");
    symlink(&socket, &link).unwrap();
    let mut rejected = 0;
    for path in [root.path().join("absent"), file, link, "relative-agent".into()] {
        assert!(HostSshAgent::configured(path).is_err());
        rejected += 1;
    }
    assert!(rejected > 0);
    assert_eq!(rejected, 4);
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(HostSshAgent::configured(socket).is_err());
}

#[test]
fn host_agent_rejects_symlinked_and_writable_ancestors_above_private_parent() {
    let root = tempfile::tempdir().unwrap();
    let canonical = root.path().canonicalize().unwrap();
    std::fs::set_permissions(&canonical, std::fs::Permissions::from_mode(0o700)).unwrap();
    let ancestor = canonical.join("ancestor");
    let parent = ancestor.join("private");
    std::fs::create_dir_all(&parent).unwrap();
    for directory in [&ancestor, &parent] {
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let socket = parent.join("agent");
    let _listener = UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(PRIVATE_SOCKET_MODE))
        .unwrap();
    assert!(HostSshAgent::configured(socket.clone()).is_ok());
    let alias = canonical.join("alias");
    symlink(&ancestor, &alias).unwrap();
    assert!(HostSshAgent::configured(alias.join("private/agent")).is_err());
    let mut checked = 0;
    for mode in [0o722, 0o770, 0o777] {
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(HostSshAgent::configured(socket.clone()).is_err());
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 3);
    std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(HostSshAgent::configured(socket).is_ok());
}

#[test]
fn host_agent_rejects_exposed_socket_on_configuration_and_revalidation() {
    let Some(socket) = std::env::var_os(TEST_AGENT_VARIABLE).map(PathBuf::from) else {
        let root = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        std::fs::set_permissions(&canonical, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = canonical.join("agent");
        let _listener = UnixListener::bind(&socket).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(EXPOSED_SOCKET_TEST)
            .env(TEST_AGENT_VARIABLE, &socket)
            .env(AGENT_VARIABLE, &socket)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    };
    let request = CredentialRequest::for_remote_url(
        "ssh://git@example.test/repository.git",
        Some("git"),
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: true,
            user_pass_plaintext: false,
        },
        RemoteIntent::Fetch,
    )
    .unwrap();
    let mut checked = 0;
    for mode in EXPOSED_SOCKET_MODES {
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(PRIVATE_SOCKET_MODE))
            .unwrap();
        let agent = HostSshAgent::configured(socket.clone()).unwrap();
        assert!(matches!(agent.credential(&request), Ok(GitCredential::SshAgent { .. })));
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(HostSshAgent::configured(socket.clone()).is_err());
        assert!(matches!(
            agent.credential(&request),
            Err(shared_errors::Error::MissingCredential { .. })
        ));
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, EXPOSED_SOCKET_MODES.len());
}
