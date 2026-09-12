#![cfg(unix)]

use providers_remote::HostSshAgent;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::net::UnixListener;

#[test]
fn host_agent_requires_an_owned_socket_in_a_private_directory() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let canonical = root.path().canonicalize().unwrap();
    let socket = canonical.join("agent");
    let _listener = UnixListener::bind(&socket).unwrap();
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
