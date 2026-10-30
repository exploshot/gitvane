use gitvane_cli::release_lease::hold_release;
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::Command;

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

#[test]
fn native_launcher_runs_without_python_on_path() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(".gv-releases");
    let current = releases.join("build");
    std::fs::create_dir_all(&current).unwrap();
    std::fs::write(releases.join(".install.lock"), b"").unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_gv"));
    std::fs::copy(executable, releases.join("launcher")).unwrap();
    std::fs::copy(executable, current.join("gv")).unwrap();
    std::os::unix::fs::symlink("build", releases.join("current")).unwrap();
    let output = Command::new(releases.join("launcher"))
        .arg("--help")
        .env("PATH", "/nonexistent")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("Standalone GitVane"));
}
