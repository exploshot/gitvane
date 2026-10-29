use gitvane_cli::release_lease::hold_release;
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use std::os::fd::OwnedFd;
use std::path::Path;

const EXECUTABLE_NAME: &str = "gv";

fn try_exclusive(release: &Path) -> bool {
    let directory: OwnedFd =
        open(release, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).unwrap();
    flock(&directory, FlockOperation::NonBlockingLockExclusive).is_ok()
}

#[test]
fn held_release_refuses_exclusive_lock_until_dropped() {
    let release = tempfile::tempdir().unwrap();
    let executable = release.path().join(EXECUTABLE_NAME);
    std::fs::write(&executable, b"").unwrap();
    assert!(try_exclusive(release.path()));
    let held = hold_release(&executable).unwrap();
    assert!(!try_exclusive(release.path()));
    drop(held);
    assert!(try_exclusive(release.path()));
}

#[test]
fn missing_release_directory_is_a_typed_error() {
    let release = tempfile::tempdir().unwrap();
    let executable = release.path().join("absent").join(EXECUTABLE_NAME);
    assert!(hold_release(&executable).is_err());
}
