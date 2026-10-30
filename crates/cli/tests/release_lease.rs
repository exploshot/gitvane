use gitvane_cli::release_lease::hold_release;
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use std::collections::HashSet;
use std::fs;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EXECUTABLE_NAME: &str = "gv";
const HELPER_NAME: &str = "gitvane-structural-helper";
const RELEASES_NAME: &str = ".gv-releases";
const CURRENT_NAME: &str = "current";
const PREVIOUS_NAME: &str = "previous";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const STARTUP_POLL_INTERVAL: Duration = Duration::from_millis(10);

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

#[test]
fn native_gv_keeps_its_helper_across_rotations_until_exit() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let destination = root.path().join("bin");
    fs::create_dir(&source).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_gv"), source.join(EXECUTABLE_NAME)).unwrap();
    let releases = destination.join(RELEASES_NAME);
    let installer = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ci/install_cli.py");
    let mut builds = HashSet::new();
    let mut held = None;
    let mut running = None;

    for version in 0..4 {
        let helper = source.join(HELPER_NAME);
        fs::write(&helper, format!("#!/bin/sh\nprintf version-{version}\n")).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let install = Command::new("python3")
            .arg(&installer)
            .arg(&source)
            .arg(&destination)
            .output()
            .unwrap();
        assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
        let current = fs::read_link(releases.join(CURRENT_NAME)).unwrap();
        assert!(builds.insert(current.clone()));
        if version == 0 {
            let release = releases.join(&current);
            let child = Command::new(destination.join(EXECUTABLE_NAME))
                .arg("mcp")
                .env("GITVANE_DATA_DIR", root.path().join("data"))
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            held = Some(release);
            running = Some(child);
            let deadline = Instant::now() + STARTUP_TIMEOUT;
            while try_exclusive(held.as_ref().unwrap()) {
                assert!(Instant::now() < deadline, "native gv did not acquire its release lease");
                assert!(running.as_mut().unwrap().try_wait().unwrap().is_none());
                std::thread::sleep(STARTUP_POLL_INTERVAL);
            }
        }
    }

    let held = held.unwrap();
    let mut running = running.unwrap();
    assert_eq!(builds.len(), 4);
    assert_ne!(
        fs::read_link(releases.join(CURRENT_NAME)).unwrap().as_os_str(),
        held.file_name().unwrap()
    );
    assert_ne!(
        fs::read_link(releases.join(PREVIOUS_NAME)).unwrap().as_os_str(),
        held.file_name().unwrap()
    );
    assert!(running.try_wait().unwrap().is_none());
    assert!(held.join(EXECUTABLE_NAME).is_file());
    let helper = Command::new(held.join(HELPER_NAME)).output().unwrap();
    assert!(helper.status.success());
    assert_eq!(helper.stdout, b"version-0");

    drop(running.stdin.take());
    assert!(running.wait().unwrap().success());
    let helper = source.join(HELPER_NAME);
    fs::write(&helper, "#!/bin/sh\nprintf version-4\n").unwrap();
    let install =
        Command::new("python3").arg(&installer).arg(&source).arg(&destination).output().unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    assert!(!held.exists());
    let retained: Vec<_> = fs::read_dir(&releases)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir() && !path.is_symlink())
        .collect();
    assert_eq!(retained.len(), 2);
}
