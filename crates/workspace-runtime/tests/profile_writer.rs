use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use tokio::net::UnixListener;
use workspace_runtime::daemon_runtime::SOCKET_NAME;
use workspace_runtime::profile_writer::derive_profile_writer_state;

const PRIVATE_MODE: u32 = 0o700;
const SHARED_MODE: u32 = 0o755;
const TEMP_PREFIX: &str = "pw";
const EXPECTED_CASES: usize = 6;

fn private_runtime() -> (TempDir, PathBuf) {
    let root = tempfile::Builder::new().prefix(TEMP_PREFIX).tempdir().expect("temp root");
    let runtime = root.path().join("rt");
    fs::create_dir(&runtime).expect("runtime directory");
    fs::set_permissions(&runtime, Permissions::from_mode(PRIVATE_MODE)).expect("private mode");
    (root, runtime)
}

async fn derive(runtime: &Path) -> ProfileWriterState {
    derive_profile_writer_state(Some(runtime)).await
}

#[tokio::test]
async fn private_runtime_without_a_socket_is_alone() {
    let (_root, runtime) = private_runtime();
    assert_eq!(derive(&runtime).await, ProfileWriterState::Alone);
}

#[tokio::test]
async fn missing_runtime_directory_is_alone() {
    let (_root, runtime) = private_runtime();
    fs::remove_dir(&runtime).expect("remove runtime");
    assert_eq!(derive(&runtime).await, ProfileWriterState::Alone);
}

#[tokio::test]
async fn stale_socket_file_without_a_listener_is_alone() {
    let (_root, runtime) = private_runtime();
    let socket = runtime.join(SOCKET_NAME);
    drop(UnixListener::bind(&socket).expect("bind"));
    assert!(socket.exists());
    assert_eq!(derive(&runtime).await, ProfileWriterState::Alone);
}

#[tokio::test]
async fn live_listener_is_a_daemon_peer() {
    let (_root, runtime) = private_runtime();
    let _listener = UnixListener::bind(runtime.join(SOCKET_NAME)).expect("bind");
    assert_eq!(derive(&runtime).await, ProfileWriterState::DaemonPeer);
}

#[tokio::test]
async fn non_socket_at_the_socket_path_is_unreadable() {
    let (_root, runtime) = private_runtime();
    fs::write(runtime.join(SOCKET_NAME), b"").expect("plain file");
    assert_eq!(
        derive(&runtime).await,
        ProfileWriterState::Unknown { cause: ProfilePeerUnknownCause::SocketUnreadable }
    );
}

#[tokio::test]
async fn shared_runtime_directory_is_untrusted() {
    let (_root, runtime) = private_runtime();
    let _listener = UnixListener::bind(runtime.join(SOCKET_NAME)).expect("bind");
    fs::set_permissions(&runtime, Permissions::from_mode(SHARED_MODE)).expect("shared mode");
    assert_eq!(
        derive(&runtime).await,
        ProfileWriterState::Unknown { cause: ProfilePeerUnknownCause::UntrustedRuntime }
    );
}

#[tokio::test]
async fn derivation_covers_every_case_with_distinct_outcomes() {
    let (_root, alone) = private_runtime();
    let (_peer_root, peer) = private_runtime();
    let _listener = UnixListener::bind(peer.join(SOCKET_NAME)).expect("bind");
    let (_plain_root, plain) = private_runtime();
    fs::write(plain.join(SOCKET_NAME), b"").expect("plain file");
    let (_shared_root, shared) = private_runtime();
    fs::set_permissions(&shared, Permissions::from_mode(SHARED_MODE)).expect("shared mode");
    let relative = PathBuf::from("relative/runtime");
    let missing = alone.join("absent");
    let cases = [
        (alone, ProfileWriterState::Alone),
        (peer, ProfileWriterState::DaemonPeer),
        (plain, ProfileWriterState::Unknown { cause: ProfilePeerUnknownCause::SocketUnreadable }),
        (shared, ProfileWriterState::Unknown { cause: ProfilePeerUnknownCause::UntrustedRuntime }),
        (
            relative,
            ProfileWriterState::Unknown { cause: ProfilePeerUnknownCause::UntrustedRuntime },
        ),
        (missing, ProfileWriterState::Alone),
    ];
    assert_eq!(cases.len(), EXPECTED_CASES);
    let mut observed = 0;
    for (runtime, expected) in &cases {
        assert_eq!(&derive(runtime).await, expected, "{}", runtime.display());
        observed += 1;
    }
    assert_eq!(observed, EXPECTED_CASES);
}
