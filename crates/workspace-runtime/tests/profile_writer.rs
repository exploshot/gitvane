use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use tokio::net::UnixListener;
use workspace_runtime::daemon_runtime::{HostLifetime, IDLE_CHECKS_BEFORE_EXIT, SOCKET_NAME};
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

#[test]
fn a_run_host_ends_when_idle_or_asked_but_never_under_a_working_run() {
    let mut lifetime = HostLifetime::default();
    let idle = |lifetime: &mut HostLifetime| {
        (1..=IDLE_CHECKS_BEFORE_EXIT).filter(|_| lifetime.ends(false, false)).count()
    };
    assert_eq!(idle(&mut lifetime), 1);

    let mut lifetime = HostLifetime::default();
    assert!((1..IDLE_CHECKS_BEFORE_EXIT).all(|_| !lifetime.ends(false, false)));
    assert!(!lifetime.ends(true, false));
    assert!(!lifetime.ends(false, true));
    assert_eq!(idle(&mut lifetime), 1);

    let mut lifetime = HostLifetime::default();
    lifetime.finish();
    assert!(!lifetime.ends(true, true));
    assert!(lifetime.ends(true, false));
}
