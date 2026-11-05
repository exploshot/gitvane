use git_engine::structural_helper::resolve_helper_path_for_executable;
use gitvane_cli::release_lease::{
    LAUNCHER_LEASE_FD_ENV, LAUNCHER_LEASE_MIN_FD, REPLACED_EXECUTABLE_SUFFIX, ReleaseLease,
    close_launcher_lease, hold_release, launch_current, resolve_running_executable,
};
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EXECUTABLE_NAME: &str = "gv";
const HELPER_NAME: &str = "gitvane-structural-helper";
const RELEASES_NAME: &str = ".gv-releases";
const OTHER_RELEASES_NAME: &str = "releases-on-another-volume";
const CURRENT_NAME: &str = "current";
const PREVIOUS_NAME: &str = "previous";
const LAUNCHER_NAME: &str = "launcher";
const INSTALL_LOCK_NAME: &str = ".gv-install.lock";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const STARTUP_POLL_INTERVAL: Duration = Duration::from_millis(10);
const ROLLBACK_LOCK_WINDOW: Duration = Duration::from_millis(100);
const FD_63_TEST_CHILD: &str = "GITVANE_FD_63_TEST_CHILD";
const OCCUPIED_FD_TEST_CHILD: &str = "GITVANE_OCCUPIED_FD_TEST_CHILD";
const OCCUPIED_FD_PATH_ENV: &str = "GITVANE_OCCUPIED_FD_PATH";
const HELPER_STUB: &str = concat!("#!", "/bin/sh\nexit 0\n");

fn install_native_launcher(root: &Path) -> PathBuf {
    let source = root.join("source");
    let destination = root.join("bin");
    fs::create_dir(&source).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_gv"), source.join(EXECUTABLE_NAME)).unwrap();
    let helper = source.join(HELPER_NAME);
    fs::write(&helper, HELPER_STUB).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let installer = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ci/install_cli.py");
    let output =
        Command::new("python3").arg(installer).arg(&source).arg(&destination).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    destination.join(RELEASES_NAME)
}

const FORKED_RELEASE_TEST_CHILD: &str = "GITVANE_FORKED_RELEASE_TEST_CHILD";
#[cfg(target_os = "linux")]
const FORKED_INSTALL_TEST_CHILD: &str = "GITVANE_FORKED_INSTALL_TEST_CHILD";

fn retry_executable_file_busy<T>(
    mut attempt: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        match attempt() {
            Err(error)
                if error.kind() == ErrorKind::ExecutableFileBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(STARTUP_POLL_INTERVAL);
            }
            result => return result,
        }
    }
}

const LAUNCH_MARKER: &str = "current-release";

fn create_managed_layout(releases: &Path, target: &str) {
    fs::create_dir_all(releases).unwrap();
    fs::write(releases.join(INSTALL_LOCK_NAME), b"").unwrap();
    fs::write(releases.join(LAUNCHER_NAME), b"").unwrap();
    std::os::unix::fs::symlink(target, releases.join(CURRENT_NAME)).unwrap();
}

fn try_exclusive(release: &Path) -> bool {
    let directory: OwnedFd =
        open(release, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).unwrap();
    match flock(&directory, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            flock(&directory, FlockOperation::Unlock).unwrap();
            true
        }
        Err(_) => false,
    }
}
fn fork_with_inherited_fds() -> (libc::pid_t, OwnedFd) {
    let mut ready = [0; 2];
    let mut finish = [0; 2];
    create_cloexec_pipe(&mut ready);
    create_cloexec_pipe(&mut finish);
    let child = unsafe { libc::fork() };
    assert!(child >= 0);
    if child == 0 {
        unsafe {
            libc::close(ready[0]);
            libc::close(finish[1]);
            let ready_sent = libc::write(ready[1], b"1".as_ptr().cast(), 1);
            let mut signal = 0u8;
            let finished = libc::read(finish[0], (&mut signal as *mut u8).cast(), 1);
            libc::_exit(if ready_sent == 1 && finished == 1 && signal == b'1' { 0 } else { 1 });
        }
    }
    assert_eq!(unsafe { libc::close(ready[1]) }, 0);
    assert_eq!(unsafe { libc::close(finish[0]) }, 0);
    let mut signal = 0u8;
    assert_eq!(unsafe { libc::read(ready[0], (&mut signal as *mut u8).cast(), 1) }, 1);
    assert_eq!(unsafe { libc::close(ready[0]) }, 0);
    (child, unsafe { OwnedFd::from_raw_fd(finish[1]) })
}
fn release_forked_fd_holder(child: libc::pid_t, finish: OwnedFd) {
    assert_eq!(unsafe { libc::write(finish.as_raw_fd(), b"1".as_ptr().cast(), 1) }, 1);
    drop(finish);
    let mut status = 0;
    assert_eq!(unsafe { libc::waitpid(child, &mut status, 0) }, child);
    assert!(libc::WIFEXITED(status));
    assert_eq!(libc::WEXITSTATUS(status), 0);
}
fn create_cloexec_pipe(pipe: &mut [i32; 2]) {
    #[cfg(target_os = "linux")]
    assert_eq!(unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    #[cfg(not(target_os = "linux"))]
    {
        assert_eq!(unsafe { libc::pipe(pipe.as_mut_ptr()) }, 0);
        for fd in pipe {
            assert_eq!(unsafe { libc::fcntl(*fd, libc::F_SETFD, libc::FD_CLOEXEC) }, 0);
        }
    }
}

#[test]
fn held_release_refuses_exclusive_lock_until_dropped() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    create_managed_layout(&releases, "build");
    let executable = release.join(EXECUTABLE_NAME);
    std::fs::write(&executable, b"").unwrap();
    assert!(try_exclusive(&release));
    let held = hold_release(&executable).unwrap().unwrap();
    assert!(!try_exclusive(&release));
    drop(held);
    assert!(try_exclusive(&release));
}

#[test]
fn nested_release_refuses_exclusive_lock_until_dropped() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    let release = releases.join("nested").join("build");
    fs::create_dir_all(&release).unwrap();
    create_managed_layout(&releases, "nested/build");
    let executable = release.join(EXECUTABLE_NAME);
    fs::write(&executable, b"").unwrap();
    let held = hold_release(&executable).unwrap().unwrap();
    assert!(!try_exclusive(&release));
    drop(held);
    assert!(try_exclusive(&release));
}

#[test]
fn dropped_release_unlocks_fd_inherited_by_forked_child() {
    if std::env::var_os(FORKED_RELEASE_TEST_CHILD).is_none() {
        let output = retry_executable_file_busy(|| {
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "release_lease::dropped_release_unlocks_fd_inherited_by_forked_child",
                    "--nocapture",
                ])
                .env(FORKED_RELEASE_TEST_CHILD, "1")
                .output()
        })
        .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    create_managed_layout(&releases, "build");
    let executable = release.join(EXECUTABLE_NAME);
    fs::write(&executable, b"").unwrap();
    let held = hold_release(&executable).unwrap().unwrap();
    let (child, finish) = fork_with_inherited_fds();
    drop(held);
    let released = try_exclusive(&release);
    release_forked_fd_holder(child, finish);
    assert!(released);
}
#[test]
fn missing_release_directory_is_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    create_managed_layout(&releases, "absent");
    let executable = releases.join("absent").join(EXECUTABLE_NAME);
    assert!(hold_release(&executable).is_err());
}

#[test]
fn unmanaged_executable_in_unreadable_directory_needs_no_lease() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("searchable");
    fs::create_dir(&directory).unwrap();
    let executable = directory.join(EXECUTABLE_NAME);
    fs::copy(env!("CARGO_BIN_EXE_gv"), &executable).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o111)).unwrap();
    let held = hold_release(&executable).unwrap();
    let mut command = Command::new(&executable);
    command.arg("--help").env("GITVANE_DATA_DIR", root.path().join("data"));
    let output = retry_executable_file_busy(|| command.output());
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let output = output.unwrap();
    assert!(held.is_none());
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn direct_fd_63_stays_held() {
    if std::env::var_os(FD_63_TEST_CHILD).is_none() {
        let output = retry_executable_file_busy(|| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "release_lease::direct_fd_63_stays_held", "--nocapture"])
                .env(FD_63_TEST_CHILD, "1")
                .env(LAUNCHER_LEASE_FD_ENV, LAUNCHER_LEASE_MIN_FD.to_string())
                .output()
        })
        .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    create_managed_layout(&releases, "build");
    let executable = release.join(EXECUTABLE_NAME);
    fs::write(&executable, b"").unwrap();
    let held = hold_release(&executable).unwrap().unwrap();
    let held = if held.as_raw_fd() == LAUNCHER_LEASE_MIN_FD {
        held
    } else {
        let original = held.as_raw_fd();
        assert!(unsafe { libc::dup2(original, LAUNCHER_LEASE_MIN_FD) } >= 0);
        std::mem::forget(held);
        assert_eq!(unsafe { libc::close(original) }, 0);
        ReleaseLease::from(unsafe { File::from_raw_fd(LAUNCHER_LEASE_MIN_FD) })
    };
    let held = Some(held);
    close_launcher_lease(&executable, &held).unwrap();
    assert!(!try_exclusive(&release));
}

#[test]
fn launcher_preserves_occupied_fd_63() {
    if std::env::var_os(OCCUPIED_FD_TEST_CHILD).is_some() {
        let occupied = PathBuf::from(std::env::var_os(OCCUPIED_FD_PATH_ENV).unwrap());
        let occupied_metadata = fs::metadata(&occupied).unwrap();
        let fd_metadata = fs::metadata(format!("/dev/fd/{LAUNCHER_LEASE_MIN_FD}")).unwrap();
        assert_eq!(
            (fd_metadata.dev(), fd_metadata.ino()),
            (occupied_metadata.dev(), occupied_metadata.ino())
        );

        let inherited = std::env::var(LAUNCHER_LEASE_FD_ENV).unwrap().parse::<i32>().unwrap();
        assert!(inherited > LAUNCHER_LEASE_MIN_FD);
        let executable = std::env::current_exe().unwrap();
        let release = executable.parent().unwrap();
        let lease_metadata = fs::metadata(format!("/dev/fd/{inherited}")).unwrap();
        let release_metadata = fs::metadata(release).unwrap();
        assert_eq!(
            (lease_metadata.dev(), lease_metadata.ino()),
            (release_metadata.dev(), release_metadata.ino())
        );

        let held = hold_release(&executable).unwrap();
        close_launcher_lease(&executable, &held).unwrap();
        assert_eq!(unsafe { libc::fcntl(inherited, libc::F_GETFD) }, -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
        let fd_metadata = fs::metadata(format!("/dev/fd/{LAUNCHER_LEASE_MIN_FD}")).unwrap();
        assert_eq!(
            (fd_metadata.dev(), fd_metadata.ino()),
            (occupied_metadata.dev(), occupied_metadata.ino())
        );
        assert!(!try_exclusive(release));
        drop(held);
        assert!(try_exclusive(release));
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    fs::write(releases.join(INSTALL_LOCK_NAME), b"").unwrap();
    fs::copy(env!("CARGO_BIN_EXE_gv"), releases.join(LAUNCHER_NAME)).unwrap();
    fs::copy(std::env::current_exe().unwrap(), release.join(EXECUTABLE_NAME)).unwrap();
    std::os::unix::fs::symlink("build", releases.join(CURRENT_NAME)).unwrap();
    let occupied = root.path().join("occupied");
    fs::write(&occupied, b"occupied").unwrap();
    let occupied_file = File::open(&occupied).unwrap();
    let occupied_source = occupied_file.as_raw_fd();
    let mut command = Command::new(releases.join(LAUNCHER_NAME));
    command
        .args(["--exact", "release_lease::launcher_preserves_occupied_fd_63", "--nocapture"])
        .env(OCCUPIED_FD_TEST_CHILD, "1")
        .env(OCCUPIED_FD_PATH_ENV, &occupied);
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(occupied_source, LAUNCHER_LEASE_MIN_FD) < 0
                || libc::fcntl(LAUNCHER_LEASE_MIN_FD, libc::F_SETFD, 0) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = retry_executable_file_busy(|| command.output()).unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[test]
fn native_launcher_runs_without_python_on_path() {
    let root = tempfile::tempdir().unwrap();
    let releases = install_native_launcher(root.path());
    let output = retry_executable_file_busy(|| {
        Command::new(releases.join(LAUNCHER_NAME))
            .arg("--help")
            .env("GITVANE_DATA_DIR", root.path().join("data"))
            .env("PATH", "/nonexistent")
            .output()
    })
    .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("Standalone GitVane"));
}

#[test]
fn symlinked_releases_with_another_name_launches_current_and_resolves_helper() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(OTHER_RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    let launcher = releases.join(LAUNCHER_NAME);
    fs::copy(env!("CARGO_BIN_EXE_gv"), &launcher).unwrap();
    fs::write(releases.join(INSTALL_LOCK_NAME), b"").unwrap();
    std::os::unix::fs::symlink("build", releases.join(CURRENT_NAME)).unwrap();
    let executable = release.join(EXECUTABLE_NAME);
    fs::write(&executable, format!("#!/bin/sh\nprintf {LAUNCH_MARKER}")).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let helper = release.join(HELPER_NAME);
    fs::write(&helper, b"").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let alias = root.path().join(RELEASES_NAME);
    std::os::unix::fs::symlink(&releases, &alias).unwrap();

    let resolved =
        resolve_running_executable(&alias.join(CURRENT_NAME).join(EXECUTABLE_NAME)).unwrap();
    assert_eq!(resolved, fs::canonicalize(&executable).unwrap());
    assert_eq!(resolve_helper_path_for_executable(&resolved).unwrap(), helper);
    let vanished = releases.join("removed").join(EXECUTABLE_NAME);
    assert_eq!(resolve_running_executable(&vanished).unwrap(), vanished);
    let retired = releases
        .join(".retired-install")
        .join("removed")
        .join(format!("{EXECUTABLE_NAME}{REPLACED_EXECUTABLE_SUFFIX}"));
    assert_eq!(resolve_running_executable(&retired).unwrap(), vanished);
    assert!(!releases.join(HELPER_NAME).exists());
    let mut command = Command::new(alias.join(LAUNCHER_NAME));
    let output = retry_executable_file_busy(|| command.output()).unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout, LAUNCH_MARKER.as_bytes());
}
#[test]
fn directory_without_install_lock_is_not_a_managed_release() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(OTHER_RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    let launcher = releases.join(LAUNCHER_NAME);
    fs::write(&launcher, b"").unwrap();
    std::os::unix::fs::symlink("build", releases.join(CURRENT_NAME)).unwrap();
    let executable = release.join(EXECUTABLE_NAME);
    fs::write(&executable, b"").unwrap();

    assert!(launch_current(&launcher).is_ok());
    assert!(hold_release(&executable).unwrap().is_none());
    assert!(resolve_running_executable(&releases.join("removed").join(EXECUTABLE_NAME)).is_err());
    let retired = releases
        .join(".retired-install")
        .join("removed")
        .join(format!("{EXECUTABLE_NAME}{REPLACED_EXECUTABLE_SUFFIX}"));
    assert!(resolve_running_executable(&retired).is_err());
}
#[test]
fn managed_launcher_without_current_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(OTHER_RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    fs::write(releases.join(INSTALL_LOCK_NAME), b"").unwrap();
    let launcher = releases.join(LAUNCHER_NAME);
    fs::write(&launcher, b"").unwrap();
    let executable = release.join(EXECUTABLE_NAME);
    fs::write(&executable, b"").unwrap();

    assert!(launch_current(&launcher).is_err());
    assert!(hold_release(&executable).is_err());
}
#[test]
fn launcher_waits_for_rollback_to_restore_current() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(OTHER_RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    let launcher = releases.join(LAUNCHER_NAME);
    fs::copy(env!("CARGO_BIN_EXE_gv"), &launcher).unwrap();
    fs::write(releases.join(INSTALL_LOCK_NAME), b"").unwrap();
    let executable = release.join(EXECUTABLE_NAME);
    fs::write(&executable, format!("#!/bin/sh\nprintf {LAUNCH_MARKER}")).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let install_lock: OwnedFd =
        open(releases.join(INSTALL_LOCK_NAME), OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
            .unwrap();
    flock(&install_lock, FlockOperation::LockExclusive).unwrap();

    let mut running = retry_executable_file_busy(|| {
        Command::new(&launcher).arg("--help").stdout(Stdio::piped()).spawn()
    })
    .unwrap();
    std::thread::sleep(ROLLBACK_LOCK_WINDOW);
    assert!(running.try_wait().unwrap().is_none());
    std::os::unix::fs::symlink("build", releases.join(CURRENT_NAME)).unwrap();
    drop(install_lock);

    let output = running.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout, LAUNCH_MARKER.as_bytes());
}
#[test]
fn native_launcher_accepts_relative_and_nested_current_targets() {
    let root = tempfile::tempdir().unwrap();
    let releases = install_native_launcher(root.path());
    let original = releases.join(fs::read_link(releases.join(CURRENT_NAME)).unwrap());
    let release = releases.join("nested").join("build");
    fs::create_dir(release.parent().unwrap()).unwrap();
    fs::rename(original, &release).unwrap();
    for target in ["./nested/build", "nested/build"] {
        let current = releases.join(CURRENT_NAME);
        fs::remove_file(&current).unwrap();
        std::os::unix::fs::symlink(target, &current).unwrap();
        let output = retry_executable_file_busy(|| {
            Command::new(releases.join(LAUNCHER_NAME))
                .arg("--help")
                .env("GITVANE_DATA_DIR", root.path().join("data"))
                .output()
        })
        .unwrap();
        assert!(output.status.success(), "{target}: {}", String::from_utf8_lossy(&output.stderr));
    }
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
        let install = retry_executable_file_busy(|| {
            Command::new("python3").arg(&installer).arg(&source).arg(&destination).output()
        })
        .unwrap();
        assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
        let current = fs::read_link(releases.join(CURRENT_NAME)).unwrap();
        assert!(builds.insert(current.clone()));
        if version == 0 {
            let release = releases.join(&current);
            let child = retry_executable_file_busy(|| {
                Command::new(destination.join(EXECUTABLE_NAME))
                    .arg("mcp")
                    .env("GITVANE_DATA_DIR", root.path().join("data"))
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            })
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
    let helper =
        retry_executable_file_busy(|| Command::new(held.join(HELPER_NAME)).output()).unwrap();
    assert!(helper.status.success());
    assert_eq!(helper.stdout, b"version-0");

    drop(running.stdin.take());
    assert!(running.wait().unwrap().success());
    let helper = source.join(HELPER_NAME);
    fs::write(&helper, "#!/bin/sh\nprintf version-4\n").unwrap();
    let install = retry_executable_file_busy(|| {
        Command::new("python3").arg(&installer).arg(&source).arg(&destination).output()
    })
    .unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    assert!(!held.exists());
    let retained: Vec<_> = fs::read_dir(&releases)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir() && !path.is_symlink())
        .collect();
    assert_eq!(retained.len(), 2);
}

#[test]
fn replaced_launcher_resolves_to_its_replacement() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    create_managed_layout(&releases, "build");
    let launcher = releases.join(LAUNCHER_NAME);
    fs::write(&launcher, b"replacement").unwrap();
    let reported = releases.join(format!("{LAUNCHER_NAME}{REPLACED_EXECUTABLE_SUFFIX}"));
    assert!(!reported.exists());
    assert_eq!(
        resolve_running_executable(&reported).unwrap(),
        fs::canonicalize(&launcher).unwrap()
    );
}

#[test]
fn vanished_executable_is_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let candidates = [
        root.path().join(format!("{EXECUTABLE_NAME}{REPLACED_EXECUTABLE_SUFFIX}")),
        root.path().join(EXECUTABLE_NAME),
    ];
    assert_eq!(candidates.iter().filter(|candidate| !candidate.exists()).count(), 2);
    for candidate in &candidates {
        assert!(resolve_running_executable(candidate).is_err());
    }
}

#[test]
fn vanished_managed_executable_retains_its_release_path() {
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    create_managed_layout(&releases, "removed");
    let executable = releases.join("removed").join(EXECUTABLE_NAME);
    assert!(!executable.exists());
    assert_eq!(resolve_running_executable(&executable).unwrap(), executable);
    let retired = releases
        .join(".retired-install")
        .join("removed")
        .join(format!("{EXECUTABLE_NAME}{REPLACED_EXECUTABLE_SUFFIX}"));
    assert_eq!(resolve_running_executable(&retired).unwrap(), executable);
}

#[cfg(target_os = "linux")]
#[test]
fn direct_process_with_deleted_release_reexecs_current_before_helper_use() {
    if std::env::var_os(FORKED_INSTALL_TEST_CHILD).is_none() {
        let output = retry_executable_file_busy(|| {
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "release_lease::direct_process_with_deleted_release_reexecs_current_before_helper_use",
                    "--nocapture",
                ])
                .env(FORKED_INSTALL_TEST_CHILD, "1")
                .output()
        })
        .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    let old = releases.join("old");
    let new = releases.join("new");
    fs::create_dir_all(&old).unwrap();
    fs::create_dir(&new).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_gv"));
    fs::copy(executable, old.join(EXECUTABLE_NAME)).unwrap();
    fs::copy(executable, new.join(EXECUTABLE_NAME)).unwrap();
    create_managed_layout(&releases, "new");
    let install_lock: OwnedFd =
        open(releases.join(INSTALL_LOCK_NAME), OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
            .unwrap();
    flock(&install_lock, FlockOperation::LockExclusive).unwrap();
    let (lock_holder, finish_lock_holder) = fork_with_inherited_fds();
    let old_executable = fs::canonicalize(old.join(EXECUTABLE_NAME)).unwrap();
    let new_executable = fs::canonicalize(new.join(EXECUTABLE_NAME)).unwrap();
    let mut running = retry_executable_file_busy(|| {
        Command::new(&old_executable)
            .arg("mcp")
            .env("GITVANE_DATA_DIR", root.path().join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    })
    .unwrap();
    let process_executable = Path::new("/proc").join(running.id().to_string()).join("exe");
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    while fs::read_link(&process_executable).unwrap() != old_executable {
        assert!(Instant::now() < deadline, "direct gv did not start from the old release");
        assert!(running.try_wait().unwrap().is_none());
        std::thread::sleep(STARTUP_POLL_INTERVAL);
    }
    let retired = releases.join(".retired-old");
    fs::rename(&old, &retired).unwrap();
    fs::remove_dir_all(&retired).unwrap();
    flock(&install_lock, FlockOperation::Unlock).unwrap();
    drop(install_lock);
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    while fs::read_link(&process_executable).unwrap() != new_executable {
        assert!(Instant::now() < deadline, "direct gv did not move to the current release");
        assert!(running.try_wait().unwrap().is_none());
        std::thread::sleep(STARTUP_POLL_INTERVAL);
    }
    assert!(!try_exclusive(&new));
    drop(running.stdin.take());
    assert!(running.wait().unwrap().success());
    release_forked_fd_holder(lock_holder, finish_lock_holder);
}

#[cfg(target_os = "linux")]
#[test]
fn launcher_replaced_before_taking_the_install_lock_runs_the_current_release() {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;

    let root = tempfile::tempdir().unwrap();
    let releases = root.path().join(RELEASES_NAME);
    let release = releases.join("build");
    fs::create_dir_all(&release).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_gv"));
    fs::copy(executable, release.join(EXECUTABLE_NAME)).unwrap();
    let launcher = releases.join(LAUNCHER_NAME);
    fs::copy(executable, &launcher).unwrap();
    std::os::unix::fs::symlink("build", releases.join(CURRENT_NAME)).unwrap();
    fs::write(releases.join(INSTALL_LOCK_NAME), b"").unwrap();
    let install_lock: OwnedFd =
        open(releases.join(INSTALL_LOCK_NAME), OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
            .unwrap();
    flock(&install_lock, FlockOperation::LockExclusive).unwrap();
    let replaced: OwnedFd =
        open(&launcher, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()).unwrap();
    let replacement = releases.join(".launcher-replacement");
    fs::copy(executable, &replacement).unwrap();
    fs::rename(&replacement, &launcher).unwrap();

    let mut running = retry_executable_file_busy(|| {
        Command::new(format!("/proc/self/fd/{}", replaced.as_raw_fd()))
            .arg("mcp")
            .env("GITVANE_DATA_DIR", root.path().join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    })
    .unwrap();
    drop(replaced);
    let process_executable = Path::new("/proc").join(running.id().to_string()).join("exe");
    let reported = fs::canonicalize(&releases)
        .unwrap()
        .join(format!("{LAUNCHER_NAME}{REPLACED_EXECUTABLE_SUFFIX}"));
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    while fs::read_link(&process_executable).unwrap() != reported {
        assert!(Instant::now() < deadline, "launcher did not start from the replaced file");
        assert!(running.try_wait().unwrap().is_none());
        std::thread::sleep(STARTUP_POLL_INTERVAL);
    }
    assert!(
        fs::read_link(&process_executable)
            .unwrap()
            .as_os_str()
            .as_bytes()
            .ends_with(REPLACED_EXECUTABLE_SUFFIX.as_bytes())
    );
    assert!(try_exclusive(&release));

    drop(install_lock);
    let release_executable = fs::canonicalize(release.join(EXECUTABLE_NAME)).unwrap();
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    while fs::read_link(&process_executable).unwrap() != release_executable {
        assert!(Instant::now() < deadline, "replaced launcher did not run the current release");
        assert!(running.try_wait().unwrap().is_none());
        std::thread::sleep(STARTUP_POLL_INTERVAL);
    }
    assert!(!try_exclusive(&release));
    assert!(running.try_wait().unwrap().is_none());
    drop(running.stdin.take());
    assert!(running.wait().unwrap().success());
}
