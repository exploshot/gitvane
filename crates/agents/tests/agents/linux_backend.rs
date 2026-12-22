#![cfg(target_os = "linux")]

use std::{
    ffi::CString,
    fs, io,
    os::unix::{ffi::OsStrExt, process::CommandExt},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};

use agents::microvm::{
    backend::{
        BackendSpec, DevicePlan, GuestArtifacts, GuestLayerDisk, GuestResources, MIN_MEMORY_BYTES,
        MIN_VCPUS, RELAY_PORT, SnapshotFallbackReason, VmStartKind,
    },
    linux::{
        CHILD_APPARMOR_FAILURE_ERRNO, CHILD_SIDECAR_FAILURE_ERRNO,
        CHILD_USER_NAMESPACE_FAILURE_ERRNO, ChildCloseRange, ChildSetupStep, LinuxBackend,
        LinuxHost, LinuxSidecars, MAX_UNIX_SOCKET_PATH_BYTES, SESSION_DIRECTORY_ID_BYTES,
        SidecarOwnerPolicy, child_setup_steps, child_spawn_error,
    },
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::GuestArchitecture;
use shared_types::sidecar_manifest::SidecarName;
use tempfile::TempDir;

#[cfg(target_arch = "x86_64")]
use agents::microvm::backend::{
    LinuxApiStatusFailure, LinuxApiTransportCause, LinuxApiTransportStage, LinuxRestoreOperation,
    RestoreFailureReason,
};
#[cfg(target_arch = "x86_64")]
use std::sync::Barrier;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn child_exit_before_pidfd_registration_is_retained() {
    let mut child = Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap();
    assert!(
        rustix::process::waitid(
            rustix::process::WaitId::Pid(rustix::process::Pid::from_child(&child)),
            rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT,
        )
        .unwrap()
        .is_some()
    );
    let observed =
        agents::microvm::linux::wait_child_for_test(&mut child, Instant::now()).unwrap().unwrap();
    assert_eq!(observed, child.wait().unwrap());
}

#[test]
fn child_exit_wait_keeps_deadline_and_can_be_retried() {
    let mut child = Command::new("sleep").arg("1").spawn().unwrap();
    let started = Instant::now();
    let result = agents::microvm::linux::wait_child_for_test(
        &mut child,
        started + Duration::from_millis(10),
    );
    child.kill().unwrap();
    assert!(result.unwrap().is_none());
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(
        agents::microvm::linux::wait_child_for_test(
            &mut child,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap()
        .is_some()
    );
}

#[test]
fn child_exit_wakes_pidfd_wait() {
    let mut child = Command::new("sh").args(["-c", "sleep 0.05; exit 7"]).spawn().unwrap();
    let status = agents::microvm::linux::wait_child_for_test(
        &mut child,
        Instant::now() + Duration::from_secs(1),
    )
    .unwrap()
    .unwrap();
    assert_eq!(status.code(), Some(7));
}
#[tokio::test]
async fn handle_wait_reacts_to_vm_exit() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).unwrap();
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .unwrap();
    let vm = pid(fixture.root.path(), "cloud-hypervisor");
    use std::future::Future;
    use std::task::Poll;

    tokio::time::pause();
    let wait = handle.wait();
    tokio::pin!(wait);
    std::future::poll_fn(|cx| {
        assert!(wait.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    assert_eq!(unsafe { libc::kill(vm as i32, libc::SIGKILL) }, 0);
    let deadline = Instant::now() + Duration::from_secs(2);
    let exit = tokio::select! {
        result = wait => result.unwrap(),
        () = async {
            while Instant::now() < deadline {
                tokio::task::yield_now().await;
            }
        } => panic!("exit event did not wake the VM wait while Tokio time was paused"),
    };
    assert_eq!(exit, shared_types::microvm::GuestExit::Signal { signal: libc::SIGKILL });
    handle.stop(Duration::ZERO).unwrap();
}

#[test]
fn recovery_waits_for_non_child_and_accepts_echild() {
    use rustix::process::{Pid, PidfdFlags, WaitId, WaitIdOptions, pidfd_open, waitid};
    use std::os::fd::AsFd;

    let pid = orphan_process();
    let fd = pidfd_open(Pid::from_raw(pid as i32).unwrap(), PidfdFlags::empty()).unwrap();
    agents::microvm::linux::recover_process_for_test(
        pid,
        &SESSION_ID.to_owned().try_into().unwrap(),
        Instant::now() + Duration::from_secs(2),
    )
    .unwrap();
    let mut poll = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    assert_eq!(unsafe { libc::poll(&mut poll, 1, 0) }, 1);
    assert_ne!(poll.revents & libc::POLLIN, 0);
    assert!(matches!(
        waitid(WaitId::PidFd(fd.as_fd()), WaitIdOptions::EXITED | WaitIdOptions::NOHANG),
        Err(rustix::io::Errno::CHILD)
    ));
}

#[test]
fn recovery_wait_keeps_expired_deadline() {
    let pid = orphan_process();
    let result = agents::microvm::linux::recover_process_for_test(
        pid,
        &SESSION_ID.to_owned().try_into().unwrap(),
        Instant::now(),
    );
    assert!(matches!(result, Err(Error::MicroVmFailed { stage: MicroVmStage::Reconcile, .. })));
}

fn orphan_process() -> u32 {
    let output = Command::new("python3")
        .args([
            "-c",
            "import os,time
if os.fork():
 os.wait(); os._exit(0)
if os.fork(): os._exit(0)
print(os.getpid(),flush=True)
os.close(1); os.close(2)
time.sleep(30)",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().parse().unwrap()
}

#[test]
fn exited_child_kills_surviving_process_group() {
    use std::io::BufRead;
    use std::process::Stdio;

    let mut child = Command::new("sh")
        .args(["-c", "sleep 30 & echo $!; exit 0"])
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let survivor: i32 = line.trim().parse().unwrap();
    let fd = rustix::process::pidfd_open(
        rustix::process::Pid::from_raw(survivor).unwrap(),
        rustix::process::PidfdFlags::empty(),
    )
    .unwrap();
    assert!(
        rustix::process::waitid(
            rustix::process::WaitId::Pid(rustix::process::Pid::from_child(&child)),
            rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT,
        )
        .unwrap()
        .is_some()
    );
    let result = agents::microvm::linux::reap_child_for_test(child);
    let mut poll = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let ready = unsafe { libc::poll(&mut poll, 1, 1000) };
    assert!(result);
    assert_eq!(ready, 1);
    assert_ne!(poll.revents & libc::POLLIN, 0);
}

#[cfg(target_arch = "x86_64")]
const SECOND_SESSION_ID: &str = "fedcba9876543210fedcba9876543210";
const KERNEL: &[u8] = b"linux kernel fixture";
const BASE: &[u8] = b"base image fixture";
const SCRATCH: &[u8] =
    b"scratch image fixture scratch image fixture scratch image fixture scratch image fixture";
#[cfg(target_arch = "x86_64")]
const DENSE_SETUP_BYTES: usize = 4 * 1024 * 1024;
#[cfg(target_arch = "x86_64")]
const MODIFIED_SCRATCH_BYTE: u8 = 1;
#[cfg(target_arch = "x86_64")]
const EXT4_MAGIC_OFFSET: usize = 1080;
#[cfg(target_arch = "x86_64")]
const EXT4_MAGIC: [u8; 2] = [0x53, 0xef];
const SHARE_IDENTITY_FILE: &str = "share.identity";
const VIRTIO_SHARE_IDENTITY_FILE: &str = "virtiofsd.share-identity";
const VIRTIO_DIRECT_IO_FLAG: &str = "--allow-direct-io";
const VIRTIO_PID_LOCK: &str = "virtiofs.sock.pid";
const PROBE_EXIT_DEADLINE: Duration = Duration::from_secs(2);
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(10);
const CHILD_STDIO_DESCRIPTORS: usize = 3;
const OWNED_DATA_LOCK_FILE: &str = ".data-lock";
const SIGNAL_SUCCESS: i32 = 0;
const CLOSE_RANGE_FAILURE: &str = "close_range";
const HELD_SHARE_DIR: &str = "held-share";
const SHARE_ARG: &str = ".";
const CLOUD_CHILD_PROFILE: &[u8] = b"changeprofile gitvane-cloud-hypervisor";

const VIRTIO_CHILD_PROFILE: &[u8] = b"changeprofile gitvane-virtiofsd";

const MISSING_CHILD_PROFILE: &[u8] = b"changeprofile gitvane-missing-child-profile-test";
const ENFORCED_PARENT_PROFILE: &str = "gitvane (enforce)";
const UNCONFINED_PARENT_PROFILE: &str = "unconfined";
const COMPLAIN_PARENT_PROFILE: &str = "gitvane (complain)";
const DIFFERENT_PARENT_PROFILE: &str = "another-profile (enforce)";
const SNAPSHOT_MARKER: &str = "snapshot-enabled";
const LATE_TEMPLATE_CHANGE: &str = "late-template-change";
const SNAPSHOT_REQUEST_LOG: &str = "snapshot-request";
const RESTORE_EXIT_MARKER: &str = "restore-exit";
const RESTORE_EXIT_CODE: i32 = 42;
const RESTORE_RESUME_FAILURE_MARKER: &str = "restore-resume-failure";
const RESTORE_ATTACH_LOG: &str = "restore-attach";
const RESTORE_ATTACH_FAILURE_MARKER: &str = "restore-attach-failure";
const RESTORE_ATTACH_MALFORMED_MARKER: &str = "restore-attach-malformed";
const RESTORE_RESUME_MALFORMED_MARKER: &str = "restore-resume-malformed";
const RESTORE_RESUME_EOF_MARKER: &str = "restore-resume-eof";
const RESTORE_RESUME_EOF_EXIT_MARKER: &str = "restore-resume-eof-exit";
const RESTORE_RESUME_CONNECT_MARKER: &str = "restore-resume-connect";
const RESTORE_RESUME_TIMEOUT_MARKER: &str = "restore-resume-timeout";
#[cfg(target_arch = "x86_64")]
const INCOMPLETE_API_STATUS: &str = "HTTP/1.1 5";
#[cfg(target_arch = "x86_64")]
const RESTORE_ATTACH_FAILURE_DETAIL: &str = "share backend rejected";
#[cfg(target_arch = "x86_64")]
const RESTORE_RESUME_FAILURE_DETAIL: &str = "restore state rejected";
#[cfg(target_arch = "x86_64")]
const SNAPSHOT_SECRET: &[u8] = b"snapshot-profile-secret";
#[cfg(target_arch = "x86_64")]
const SNAPSHOT_NONCE: &[u8] = b"snapshot-challenge-nonce";
#[cfg(target_arch = "x86_64")]
const EXPECTED_CACHE_ENTRIES: usize = 2;
#[cfg(target_arch = "x86_64")]
const EXPECTED_STATE_FILES: usize = 3;
const UNTRUSTED_TEST_UID: libc::uid_t = 1;
#[cfg(target_arch = "x86_64")]
const SNAPSHOT_FILES: [&str; 4] =
    ["scratch.raw", "snapshot/config.json", "snapshot/state.json", "snapshot/memory-ranges"];
const FAKE_PROCESS: &str = r##"#!/bin/sh
printf '%s\n' "$0" > '@EXEC_PATH@'
exec python3 - "$@" <<'PY'
import fcntl, json, os, select, socket, sys, time
from pathlib import Path
from urllib.parse import unquote, urlparse

def option(name):
    index = sys.argv.index(name)
    return sys.argv[index + 1]

API_STATUS_STALL_SECONDS = 6
INCOMPLETE_STATUS = b'HTTP/1.1 5'

Path('@ARGS@').write_text('\n'.join(sys.argv[1:]))
if '--restore' in sys.argv and Path('@RESTORE_EXIT_MARKER@').exists():
    print('restore setup failure', file=sys.stderr, flush=True)
    sys.exit(@RESTORE_EXIT_CODE@)
if '--restore' in sys.argv:
    Path('@RESTORE_ATTACH_LOG@').unlink(missing_ok=True)
late_change = Path('@LATE_TEMPLATE_CHANGE@')
if late_change.exists():
    target = Path(late_change.read_text())
    image = bytearray(target.read_bytes())
    image[0] ^= 1
    target.write_bytes(image)
    late_change.unlink()
if '--shared-dir' in sys.argv:
    shared = option('--shared-dir')
    assert shared == '.'
    actual = os.stat(shared)
    if Path.cwd().name != 'empty-share':
        expected = tuple(map(int, Path('@EXPECTED_SHARE_IDENTITY@').read_text().split()))
        assert (actual.st_dev, actual.st_ino) == expected
    Path('@VIRTIO_SHARE_IDENTITY@').write_text(f'{actual.st_dev} {actual.st_ino}')
Path('@PID@').write_text(str(os.getpid()))
if '--kernel' in sys.argv:
    if '--fs' in sys.argv:
        print('gitvane-service: task listening', flush=True)
    else:
        print('gitvane-init: awaiting worktree virtiofs', flush=True)
listeners = []
if '--socket-path' in sys.argv:
    paths = [option('--socket-path')]
    pid_lock = open(paths[0] + '.pid', 'w')
    fcntl.flock(pid_lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    pid_lock.write(str(os.getpid()))
    pid_lock.flush()
elif '--restore' in sys.argv:
    source = Path(unquote(urlparse(option('--restore').split('source_url=', 1)[1]).path))
    config = json.loads((source / 'config.json').read_text())
    assert config['fs'] is None
    paths = [option('--api-socket'), config['vsock']['socket']]
else:
    paths = [option('--api-socket'), option('--vsock').split('socket=', 1)[1]]
for path in paths:
    server = socket.socket(socket.AF_UNIX)
    server.bind(path)
    server.listen(4)
    listeners.append(server)
while True:
    ready, _, _ = select.select(listeners, [], [], 1)
    for server in ready:
        client, _ = server.accept()
        message = client.recv(4096)
        if b'CONNECT ' in message:
            Path('@HANDSHAKE@').write_bytes(message)
            client.sendall(b'OK 3\n')
            client.close()
        elif b'vm.power-button' in message:
            client.sendall(b'HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n')
            client.close()
            sys.exit(0)
        elif Path('@SNAPSHOT_MARKER@').exists() and b'vm.pause' in message:
            client.sendall(b'HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n')
            client.close()
        elif Path('@SNAPSHOT_MARKER@').exists() and b'vm.snapshot' in message:
            assert '--fs' not in sys.argv
            Path('@SNAPSHOT_REQUEST_LOG@').write_bytes(message)
            body = message.split(b'\r\n\r\n', 1)[1]
            destination = Path(unquote(urlparse(json.loads(body)['destination_url']).path))
            assert destination.is_dir()
            assert destination.stat().st_mode & 0o777 == 0o700
            disks = [argument.split(',')[0].split('=', 1)[1]
                     for index, argument in enumerate(sys.argv[1:])
                     if sys.argv[index] == '--disk']
            configuration = {
                'payload': {'kernel': option('--kernel')},
                'disks': [{'path': path, 'sparse': True} for path in disks],
                'fs': None,
                'vsock': {'socket': option('--vsock').split('socket=', 1)[1]}
            }
            (destination / 'config.json').write_text(json.dumps(configuration))
            (destination / 'state.json').write_bytes(b'pristine-vmm-state')
            (destination / 'memory-ranges').write_bytes(b'pristine-guest-memory')
            client.sendall(b'HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n')
            client.close()
        elif Path('@SNAPSHOT_MARKER@').exists() and b'vm.add-fs' in message:
            assert '--restore' in sys.argv
            assert '--fs' not in sys.argv
            body = json.loads(message.split(b'\r\n\r\n', 1)[1])
            assert body['tag'] == 'gitvane-worktree'
            assert Path(body['socket']).is_socket()
            if Path('@RESTORE_ATTACH_FAILURE_MARKER@').exists():
                reply = b'["Error from API","The VM could not add FS","share backend rejected"]'
                client.sendall(b'HTTP/1.1 500 Internal Server Error\r\nContent-Length: ' + str(len(reply)).encode() + b'\r\n\r\n' + reply)
            elif Path('@RESTORE_ATTACH_MALFORMED_MARKER@').exists():
                client.sendall(b'\n')
            else:
                Path('@RESTORE_ATTACH_LOG@').write_text(json.dumps(body))
                reply = b'{}'
                if Path('@RESTORE_RESUME_CONNECT_MARKER@').exists():
                    listeners.remove(server)
                    server.close()
                    Path(option('--api-socket')).unlink()
                client.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n' + reply)
            client.close()
        elif Path('@SNAPSHOT_MARKER@').exists() and b'vm.resume' in message:
            assert Path('@RESTORE_ATTACH_LOG@').exists()
            if Path('@RESTORE_RESUME_FAILURE_MARKER@').exists():
                body = b'["Error from API","The VM could not resume","restore state rejected"]'
                client.sendall(b'HTTP/1.1 500 Internal Server Error\r\nContent-Length: ' + str(len(body)).encode() + b'\r\n\r\n' + body)
                client.close()
                sys.exit(@RESTORE_EXIT_CODE@)
            elif Path('@RESTORE_RESUME_MALFORMED_MARKER@').exists():
                client.sendall(b'\n')
            elif Path('@RESTORE_RESUME_EOF_MARKER@').exists():
                client.sendall(INCOMPLETE_STATUS)
            elif Path('@RESTORE_RESUME_EOF_EXIT_MARKER@').exists():
                client.sendall(INCOMPLETE_STATUS)
                client.close()
                sys.exit(@RESTORE_EXIT_CODE@)
            elif Path('@RESTORE_RESUME_TIMEOUT_MARKER@').exists():
                client.sendall(INCOMPLETE_STATUS)
                time.sleep(API_STATUS_STALL_SECONDS)
            else:
                client.sendall(b'HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n')
                print('gitvane-service: task listening', flush=True)
            client.close()
        else:
            client.close()
PY
"##;

struct FakeHost {
    calls: Mutex<Vec<&'static str>>,
    profile_requests: Mutex<usize>,
    fails_at: Option<&'static str>,
    missing_child_profile: Option<&'static [u8]>,
    apparmor_enabled: Option<bool>,
    parent_profile: &'static str,
    runtime_child_lock: Option<fs::File>,
}

impl FakeHost {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            profile_requests: Mutex::new(0),
            fails_at: None,
            missing_child_profile: None,
            apparmor_enabled: Some(true),
            parent_profile: ENFORCED_PARENT_PROFILE,
            runtime_child_lock: None,
        }
    }

    fn failing(stage: &'static str) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            profile_requests: Mutex::new(0),
            fails_at: Some(stage),
            missing_child_profile: None,
            apparmor_enabled: Some(true),
            parent_profile: ENFORCED_PARENT_PROFILE,
            runtime_child_lock: None,
        }
    }

    fn missing_child_profile(profile: &'static [u8]) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            profile_requests: Mutex::new(0),
            fails_at: None,
            missing_child_profile: Some(profile),
            apparmor_enabled: Some(true),
            parent_profile: ENFORCED_PARENT_PROFILE,
            runtime_child_lock: None,
        }
    }

    fn with_parent_profile(parent_profile: &'static str) -> Self {
        Self { parent_profile, ..Self::new() }
    }

    fn with_runtime_child_lock(lock: fs::File) -> Self {
        Self { runtime_child_lock: Some(lock), ..Self::new() }
    }
}

impl LinuxHost for FakeHost {
    fn check_architecture(&self, _plan: &DevicePlan) -> Result<()> {
        self.calls.lock().expect("calls").push("arch");
        if self.fails_at == Some("arch") {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::WrongArchitecture,
            });
        }
        Ok(())
    }
    fn check_kvm(&self) -> Result<()> {
        self.calls.lock().expect("calls").push("kvm");
        if self.fails_at == Some("kvm") {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::MissingKvm,
            });
        }
        Ok(())
    }
    fn check_user_namespace(&self) -> Result<()> {
        self.calls.lock().expect("calls").push("userns");
        if self.fails_at == Some("userns") {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::UserNamespaceDenied,
            });
        }
        Ok(())
    }
    fn enter_user_namespace(&self) -> bool {
        false
    }
    fn child_close_range(&self) -> ChildCloseRange {
        if self.fails_at == Some(CLOSE_RANGE_FAILURE) {
            ChildCloseRange::Fail(libc::ENOSYS)
        } else {
            ChildCloseRange::System
        }
    }
    fn apparmor_enabled(&self) -> Result<bool> {
        self.apparmor_enabled.ok_or(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation,
        })
    }
    fn current_apparmor_label(&self) -> Result<String> {
        Ok(self.parent_profile.to_owned())
    }
    fn require_apparmor_profile(&self, profile: &'static [u8]) -> Result<bool> {
        Ok(self.missing_child_profile == Some(profile))
    }
    fn child_profile(&self, profile: &'static [u8]) -> &'static [u8] {
        *self.profile_requests.lock().expect("profile requests") += 1;
        if self.missing_child_profile == Some(profile) { MISSING_CHILD_PROFILE } else { profile }
    }
    fn runtime_child_lock(&self) -> Option<&fs::File> {
        self.runtime_child_lock.as_ref()
    }
}

struct Fixture {
    root: TempDir,
    spec: BackendSpec,
    sidecars: PathBuf,
    runtime: PathBuf,
}

impl Fixture {
    fn plan(&self) -> DevicePlan {
        let plan = DevicePlan::from_spec(&self.spec).expect("plan");
        self.record_share_identity(plan.share_file());
        plan
    }

    fn record_share_identity(&self, share: &fs::File) {
        let metadata = share.metadata().expect("held share metadata");
        fs::write(
            self.root.path().join(SHARE_IDENTITY_FILE),
            format!("{} {}", metadata.dev(), metadata.ino()),
        )
        .expect("held share identity");
    }
}

fn arch() -> GuestArchitecture {
    #[cfg(target_arch = "aarch64")]
    {
        GuestArchitecture::Aarch64
    }
    #[cfg(target_arch = "x86_64")]
    {
        GuestArchitecture::X86_64
    }
}

fn manifest_arch() -> &'static str {
    #[cfg(target_arch = "aarch64")]
    {
        "aarch64-linux"
    }
    #[cfg(target_arch = "x86_64")]
    {
        "x86_64-linux"
    }
}

fn session_directory_name() -> &'static str {
    &SESSION_ID[..SESSION_DIRECTORY_ID_BYTES]
}

fn fixture_sidecars(directory: &Path, architecture: GuestArchitecture) -> Result<LinuxSidecars> {
    LinuxSidecars::resolve_with_trusted_owner(
        directory,
        architecture,
        SidecarOwnerPolicy::trusted_fixture_owner(unsafe { libc::geteuid() }),
    )
}

fn fixture() -> Fixture {
    fixture_with_scratch(SCRATCH)
}

fn fixture_with_scratch(scratch: &[u8]) -> Fixture {
    let root = tempfile::tempdir().expect("root");
    let sidecars = root.path().join("sidecars");
    let runtime = root.path().join("runtime");
    let share = root.path().join("share");
    fs::create_dir(&sidecars).expect("sidecars");
    fs::create_dir(&runtime).expect("runtime");
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).expect("runtime mode");
    fs::create_dir(&share).expect("share");
    fs::write(root.path().join("kernel"), KERNEL).expect("kernel");
    fs::write(root.path().join("base"), BASE).expect("base");
    fs::write(root.path().join("scratch"), scratch).expect("scratch");
    for name in ["cloud-hypervisor", "virtiofsd"] {
        let script = FAKE_PROCESS
            .replace("@ARGS@", &root.path().join(format!("{name}.args")).display().to_string())
            .replace("@EXEC_PATH@", &root.path().join(format!("{name}.exec")).display().to_string())
            .replace("@PID@", &root.path().join(format!("{name}.pid")).display().to_string())
            .replace("@HANDSHAKE@", &root.path().join("handshake").display().to_string())
            .replace("@SNAPSHOT_MARKER@", &root.path().join(SNAPSHOT_MARKER).display().to_string())
            .replace(
                "@RESTORE_EXIT_MARKER@",
                &root.path().join(RESTORE_EXIT_MARKER).display().to_string(),
            )
            .replace("@RESTORE_EXIT_CODE@", &RESTORE_EXIT_CODE.to_string())
            .replace(
                "@RESTORE_RESUME_FAILURE_MARKER@",
                &root.path().join(RESTORE_RESUME_FAILURE_MARKER).display().to_string(),
            )
            .replace(
                "@RESTORE_RESUME_MALFORMED_MARKER@",
                &root.path().join(RESTORE_RESUME_MALFORMED_MARKER).display().to_string(),
            )
            .replace(
                "@RESTORE_RESUME_EOF_MARKER@",
                &root.path().join(RESTORE_RESUME_EOF_MARKER).display().to_string(),
            )
            .replace(
                "@RESTORE_RESUME_EOF_EXIT_MARKER@",
                &root.path().join(RESTORE_RESUME_EOF_EXIT_MARKER).display().to_string(),
            )
            .replace(
                "@RESTORE_RESUME_CONNECT_MARKER@",
                &root.path().join(RESTORE_RESUME_CONNECT_MARKER).display().to_string(),
            )
            .replace(
                "@RESTORE_RESUME_TIMEOUT_MARKER@",
                &root.path().join(RESTORE_RESUME_TIMEOUT_MARKER).display().to_string(),
            )
            .replace(
                "@RESTORE_ATTACH_LOG@",
                &root.path().join(RESTORE_ATTACH_LOG).display().to_string(),
            )
            .replace(
                "@RESTORE_ATTACH_FAILURE_MARKER@",
                &root.path().join(RESTORE_ATTACH_FAILURE_MARKER).display().to_string(),
            )
            .replace(
                "@RESTORE_ATTACH_MALFORMED_MARKER@",
                &root.path().join(RESTORE_ATTACH_MALFORMED_MARKER).display().to_string(),
            )
            .replace(
                "@LATE_TEMPLATE_CHANGE@",
                &root.path().join(LATE_TEMPLATE_CHANGE).display().to_string(),
            )
            .replace(
                "@SNAPSHOT_REQUEST_LOG@",
                &root.path().join(SNAPSHOT_REQUEST_LOG).display().to_string(),
            )
            .replace(
                "@EXPECTED_SHARE_IDENTITY@",
                &root.path().join(SHARE_IDENTITY_FILE).display().to_string(),
            )
            .replace(
                "@VIRTIO_SHARE_IDENTITY@",
                &root.path().join(VIRTIO_SHARE_IDENTITY_FILE).display().to_string(),
            );
        let path = sidecars.join(name);
        fs::write(&path, script).expect("script");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("mode");
    }
    write_manifest(&sidecars);
    let spec = BackendSpec::new(
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL).into(),
            kernel_bytes: KERNEL.len() as u64,
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE).into(),
            base_disk_bytes: BASE.len() as u64,
            scratch_disk: root.path().join("scratch"),
        },
        share,
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: scratch.len() as u64,
        },
    )
    .expect("spec");
    Fixture { root, spec, sidecars, runtime }
}

fn fixture_with_layer(scratch: &[u8]) -> Fixture {
    let Fixture { root, spec, sidecars, runtime } = fixture_with_scratch(scratch);
    let layer = b"layer image fixture";
    let path = root.path().join("layer");
    fs::write(&path, layer).expect("layer image");
    let spec = spec
        .with_layers(vec![GuestLayerDisk::new(
            "codex".to_owned(),
            path,
            Sha256::digest(layer).into(),
            layer.len() as u64,
        )])
        .expect("layer spec");
    Fixture { root, spec, sidecars, runtime }
}

fn write_manifest(dir: &Path) {
    let binaries: Vec<_> = ["cloud-hypervisor", "virtiofsd"]
        .iter()
        .map(|name| {
            let bytes = fs::read(dir.join(name)).expect("binary");
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "byteLength": bytes.len(),
                "sha256": format!("{:x}", Sha256::digest(&bytes)),
            })
        })
        .collect();
    let manifest =
        serde_json::json!({ "schemaVersion": 1, "arch": manifest_arch(), "binaries": binaries });
    fs::write(dir.join("manifest.json"), serde_json::to_vec(&manifest).expect("json"))
        .expect("manifest");
    for name in ["cloud-hypervisor", "virtiofsd"] {
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o555))
            .expect("read-only sidecar");
    }
}

fn make_sidecar_writable(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("writable sidecar");
}

fn refused(error: Error, reason: MicroVmRefusal) {
    assert!(
        matches!(error, Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason: found } if found == reason)
    );
}

fn pid(root: &Path, name: &str) -> i32 {
    fs::read_to_string(root.join(format!("{name}.pid"))).expect("pid").parse().expect("pid number")
}

fn gone(pid: i32) -> bool {
    (unsafe { libc::kill(pid, 0) }) == -1
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[test]
fn missing_tampered_and_symlinked_sidecars_are_refused() {
    let mut executed = 0;
    for case in ["missing", "tampered", "symlink", "writable"] {
        let fixture = fixture();
        let cloud = fixture.sidecars.join("cloud-hypervisor");
        match case {
            "missing" => fs::remove_file(&cloud).expect("remove"),
            "tampered" => {
                make_sidecar_writable(&cloud);
                fs::write(&cloud, b"changed").expect("tamper");
            }
            "symlink" => {
                fs::rename(&cloud, fixture.sidecars.join("real")).expect("rename");
                symlink(fixture.sidecars.join("real"), &cloud).expect("link");
            }
            "writable" => {
                fs::set_permissions(&cloud, fs::Permissions::from_mode(0o775))
                    .expect("group-writable sidecar");
            }
            _ => unreachable!(),
        }
        let error = fixture_sidecars(&fixture.sidecars, arch()).err().expect("refusal");
        refused(
            error,
            if case == "tampered" || case == "writable" {
                MicroVmRefusal::SidecarDigestMismatch
            } else {
                MicroVmRefusal::MissingSidecar
            },
        );
        executed += 1;
    }
    assert!(executed > 0);
    assert_eq!(executed, 4);
}

#[test]
fn user_owned_read_only_sidecar_is_refused() {
    let owner = unsafe { libc::geteuid() };
    let fixture = fixture();
    for name in ["cloud-hypervisor", "virtiofsd"] {
        fs::set_permissions(fixture.sidecars.join(name), fs::Permissions::from_mode(0o555))
            .expect("read only sidecar");
    }
    if owner == 0 {
        let path = CString::new(fixture.sidecars.join("cloud-hypervisor").as_os_str().as_bytes())
            .expect("sidecar path");
        assert_eq!(unsafe { libc::chown(path.as_ptr(), UNTRUSTED_TEST_UID, libc::getegid()) }, 0);
    }
    let error = LinuxSidecars::resolve_with_trusted_owner(
        &fixture.sidecars,
        arch(),
        SidecarOwnerPolicy::trusted_fixture_directories(owner),
    )
    .err()
    .expect("user owned sidecar refusal");
    refused(error, MicroVmRefusal::SidecarDigestMismatch);
    let error = LinuxSidecars::resolve(&fixture.sidecars, arch())
        .err()
        .expect("untrusted ancestor refusal");
    refused(error, MicroVmRefusal::SidecarDigestMismatch);
}

#[test]
fn mapped_root_sidecar_owner_is_refused() {
    let error = SidecarOwnerPolicy::validate_root_caller_for_test(0, "0 1000 1\n")
        .expect_err("mapped root must be refused");
    refused(error, MicroVmRefusal::SidecarDigestMismatch);
    let error = SidecarOwnerPolicy::validate_root_caller_for_test(0, "0 0 1\n")
        .expect_err("identity-mapped root must be refused");
    refused(error, MicroVmRefusal::SidecarDigestMismatch);
    let error = SidecarOwnerPolicy::validate_root_caller_for_test(0, "0 0 4294967295\n")
        .expect_err("initial-namespace root must be refused");
    refused(error, MicroVmRefusal::SidecarDigestMismatch);
    SidecarOwnerPolicy::validate_root_caller_for_test(1000, "0 0 4294967295\n")
        .expect("initial-namespace non-root caller");
}

#[test]
fn missing_required_child_profile_refuses_and_cleans_runtime() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::missing_child_profile(VIRTIO_CHILD_PROFILE);
    let error = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .err()
        .expect("missing profile refusal");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        }
    ));
    let calls = host.calls.lock().expect("calls");
    assert!(!calls.is_empty());
    assert_eq!(calls.as_slice(), &["arch", "kvm", "userns"]);
    assert!(!fixture.runtime.join(session_directory_name()).exists());
    assert!(!fixture.root.path().join("virtiofsd.pid").exists());
    assert!(!fixture.root.path().join("cloud-hypervisor.pid").exists());
}

#[test]
fn child_profile_switch_precedes_namespace_setup() {
    let host = FakeHost::new();
    let virtio = child_setup_steps(true, Some(host.child_profile(VIRTIO_CHILD_PROFILE)));
    assert_eq!(
        virtio,
        [ChildSetupStep::ChangeProfile(VIRTIO_CHILD_PROFILE), ChildSetupStep::UserNamespace]
    );
    let cloud = child_setup_steps(false, Some(host.child_profile(CLOUD_CHILD_PROFILE)));
    assert_eq!(cloud, [ChildSetupStep::ChangeProfile(CLOUD_CHILD_PROFILE)]);
    let without_apparmor = child_setup_steps(true, None);
    assert_eq!(without_apparmor, [ChildSetupStep::UserNamespace]);
}

#[test]

fn child_pre_exec_isolation_failures_have_typed_refusals() {
    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session");
    let cases = [
        (CHILD_APPARMOR_FAILURE_ERRNO, MicroVmRefusal::InsufficientIsolation),
        (CHILD_USER_NAMESPACE_FAILURE_ERRNO, MicroVmRefusal::UserNamespaceDenied),
    ];
    let mut checked = 0;
    for (errno, reason) in cases {
        let mut command = Command::new("/bin/true");
        unsafe {
            command.pre_exec(move || Err(io::Error::from_raw_os_error(errno)));
        }
        let error = command.spawn().expect_err("child setup must fail");
        assert_eq!(error.raw_os_error(), Some(errno));
        assert!(matches!(
            child_spawn_error(&error, MicroVmStage::Mount, &session_id),
            Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: found
            } if found == reason
        ));
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, cases.len());
    let ordinary_error = io::Error::from_raw_os_error(libc::ENOENT);
    assert!(matches!(
        child_spawn_error(&ordinary_error, MicroVmStage::Mount, &session_id),
        Error::MicroVmFailed { stage: MicroVmStage::Mount, .. }
    ));
}

#[test]
fn close_range_unavailable_refuses_child_isolation() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::failing(CLOSE_RANGE_FAILURE);
    let error = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .err()
        .expect("close_range must refuse child isolation");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        }
    ));
    assert!(!fixture.runtime.join(session_directory_name()).exists());
    assert!(!fixture.root.path().join("virtiofsd.pid").exists());
    assert!(!fixture.root.path().join("cloud-hypervisor.pid").exists());
}

#[test]
fn virtiofsd_command_executes_verified_sidecar_descriptor() {
    let fixture = fixture();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let (command, executable) =
        sidecars.command(SidecarName::Virtiofsd).expect("virtiofsd command");
    let program = Path::new(command.get_program());
    assert!(program.is_absolute());
    assert!(program.starts_with("/proc/self/fd"));
    assert_eq!(
        fs::read_link(program).expect("held descriptor"),
        fixture.sidecars.join("virtiofsd")
    );
    let descriptor = executable.as_raw_fd().to_string();
    assert_eq!(program.file_name().and_then(|name| name.to_str()), Some(descriptor.as_str()));
    assert!(command.get_args().next().is_none());
    let plan = fixture.plan();
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("start");
    let executed =
        fs::read_to_string(fixture.root.path().join("virtiofsd.exec")).expect("exec path");
    assert!(Path::new(executed.trim_end()).starts_with("/proc/self/fd"));
    handle.stop(Duration::from_secs(1)).expect("stop");
}

#[test]
fn denied_virtiofsd_exec_is_typed_isolation_refusal() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    fs::set_permissions(fixture.sidecars.join("virtiofsd"), fs::Permissions::from_mode(0o444))
        .expect("remove execute permission");
    assert!(matches!(
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new()),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        })
    ));
    assert!(!fixture.root.path().join("virtiofsd.pid").exists());
}

#[test]
fn parent_apparmor_label_must_be_gitvane_enforce_before_launch() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let rejected = [UNCONFINED_PARENT_PROFILE, COMPLAIN_PARENT_PROFILE, DIFFERENT_PARENT_PROFILE];
    let mut checked = 0;
    for label in rejected {
        let host = FakeHost::with_parent_profile(label);
        assert!(matches!(
            LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host),
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::InsufficientIsolation
            })
        ));
        assert!(!fixture.runtime.join(session_directory_name()).exists());
        assert!(!fixture.root.path().join("virtiofsd.pid").exists());
        assert!(!fixture.root.path().join("cloud-hypervisor.pid").exists());
        checked += 1;
    }
    assert!(checked > 0);
    let mut unconfined_without_kvm = FakeHost::with_parent_profile(UNCONFINED_PARENT_PROFILE);
    unconfined_without_kvm.fails_at = Some("kvm");
    assert!(matches!(
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &unconfined_without_kvm,),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        })
    ));
    assert_eq!(unconfined_without_kvm.calls.lock().expect("calls").as_slice(), &["arch"]);
    let host = FakeHost::with_parent_profile(ENFORCED_PARENT_PROFILE);
    let handle = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("enforced parent launches");
    handle.stop(Duration::from_secs(1)).expect("stop");
}

#[test]
fn absent_or_disabled_apparmor_refuses_before_spawning_sidecars() {
    let mut checked = 0;
    for apparmor_enabled in [None, Some(false)] {
        let fixture = fixture();
        let plan = fixture.plan();
        let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
        let host = FakeHost { apparmor_enabled, ..FakeHost::new() };
        assert!(matches!(
            LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host),
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::InsufficientIsolation
            })
        ));
        assert_eq!(host.calls.lock().expect("calls").as_slice(), &["arch"]);
        assert_eq!(*host.profile_requests.lock().expect("profile requests"), 0);
        assert!(!fixture.runtime.join(session_directory_name()).exists());
        assert!(!fixture.root.path().join("virtiofsd.pid").exists());
        assert!(!fixture.root.path().join("cloud-hypervisor.pid").exists());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]

fn user_namespace_refusal_requires_enforced_parent_profile() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let mut host = FakeHost::with_parent_profile(UNCONFINED_PARENT_PROFILE);
    host.fails_at = Some("userns");
    assert!(matches!(
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        })
    ));
    assert_eq!(host.calls.lock().expect("calls").as_slice(), &["arch"]);
    assert!(!fixture.runtime.join(session_directory_name()).exists());
    assert!(!fixture.root.path().join("virtiofsd.pid").exists());
    assert!(!fixture.root.path().join("cloud-hypervisor.pid").exists());

    let mut host = FakeHost::new();
    host.fails_at = Some("userns");
    assert!(matches!(
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::UserNamespaceDenied
        })
    ));
    assert_eq!(host.calls.lock().expect("calls").as_slice(), &["arch", "kvm", "userns"]);
    assert!(!fixture.runtime.join(session_directory_name()).exists());
    assert!(!fixture.root.path().join("virtiofsd.pid").exists());
    assert!(!fixture.root.path().join("cloud-hypervisor.pid").exists());
}

#[test]
fn missing_vm_child_profile_reaps_virtiofsd_and_cleans_runtime() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::missing_child_profile(CLOUD_CHILD_PROFILE);
    let error = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .err()
        .expect("missing VM profile refusal");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        }
    ));
    let virtio_pid = pid(fixture.root.path(), "virtiofsd");
    assert!(gone(virtio_pid));
    assert!(!fixture.runtime.join(session_directory_name()).exists());
    assert!(!fixture.root.path().join("cloud-hypervisor.pid").exists());
}

#[test]
fn owned_data_lock_reaches_only_the_vm_child_as_a_regular_file() {
    let fixture = fixture();
    let locked = tempfile::tempdir().expect("locked directory");
    let lock_path = locked.path().join(OWNED_DATA_LOCK_FILE);
    let lock = fs::File::create(&lock_path).expect("lock file");
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        SIGNAL_SUCCESS
    );
    let host = FakeHost::with_runtime_child_lock(lock);
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host).expect("start");
    let target = fs::canonicalize(&lock_path).expect("canonical lock file");
    let vm = descriptors_of(pid(fixture.root.path(), "cloud-hypervisor"));
    let virtiofsd = descriptors_of(pid(fixture.root.path(), "virtiofsd"));
    assert!(vm.len() > CHILD_STDIO_DESCRIPTORS);
    assert!(virtiofsd.len() >= CHILD_STDIO_DESCRIPTORS);
    let inherited: Vec<&(PathBuf, PathBuf)> =
        vm.iter().filter(|(_, destination)| *destination == target).collect();
    assert_eq!(inherited.len(), 1);
    assert!(fs::metadata(&inherited[0].0).expect("inherited descriptor").is_file());
    assert_eq!(virtiofsd.iter().filter(|(_, destination)| *destination == target).count(), 0);
    handle.stop(PROBE_EXIT_DEADLINE).expect("cleanup");
}

fn descriptors_of(pid: i32) -> Vec<(PathBuf, PathBuf)> {
    fs::read_dir(format!("/proc/{pid}/fd"))
        .expect("child descriptors")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let destination = fs::read_link(&path).ok()?;
            Some((path, destination))
        })
        .collect()
}

#[test]
fn linux_liveness_probe_observes_exited_vm_before_wait() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("start");
    assert!(handle.probe_liveness().expect("running probe"));
    let vm = pid(fixture.root.path(), "cloud-hypervisor");
    assert_eq!(unsafe { libc::kill(vm, libc::SIGKILL) }, SIGNAL_SUCCESS);
    let deadline = Instant::now() + PROBE_EXIT_DEADLINE;
    loop {
        if !handle.probe_liveness().expect("exit probe") {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(PROBE_POLL_INTERVAL);
    }
    assert!(!handle.probe_liveness().expect("settled exit probe"));
    handle.stop(PROBE_EXIT_DEADLINE).expect("cleanup");
}

#[test]
fn launch_has_one_vsock_no_network_and_two_disk_modes() {
    let fixture = fixture_with_layer(SCRATCH);
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host).expect("start");
    let reason = if cfg!(target_arch = "aarch64") {
        SnapshotFallbackReason::Unsupported
    } else {
        SnapshotFallbackReason::CaptureFailed
    };
    assert_eq!(handle.start_timing().expect("timing").kind, VmStartKind::ColdBootFallback(reason));
    assert_eq!(host.calls.lock().expect("calls").as_slice(), &["arch", "kvm", "userns"]);
    let args = fs::read_to_string(fixture.root.path().join("cloud-hypervisor.args")).expect("args");
    let lines: Vec<_> = args.lines().collect();
    assert!(!lines.is_empty());
    assert_eq!(lines.iter().filter(|line| **line == "--vsock").count(), 1);
    assert_eq!(lines.iter().filter(|line| **line == "--fs").count(), 1);
    assert_eq!(lines.iter().filter(|line| line.starts_with("--net")).count(), 0);
    assert_eq!(
        lines.iter().filter(|line| line.contains("readonly=on")).count(),
        1 + plan.layer_files().len()
    );
    assert_eq!(lines.iter().filter(|line| line.contains("readonly=off")).count(), 1);
    let disk_args: Vec<_> =
        lines.windows(2).filter_map(|pair| (pair[0] == "--disk").then_some(pair[1])).collect();
    assert!(disk_args.len() >= 2);
    assert_eq!(disk_args.len(), plan.layer_files().len() + 2);
    for disk in disk_args {
        assert!(disk.contains("image_type=raw"));
        assert!(disk.contains("sparse=off"));
        assert!(!disk.contains("sparse=on"));
    }
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("readonly=off,_disable_io_uring=on,_disable_aio=on"))
            .count(),
        1
    );
    assert!(lines.windows(2).any(|pair| pair == ["--seccomp", "true"]));
    assert_eq!(lines.windows(2).filter(|pair| *pair == ["--rng", "src=/dev/urandom"]).count(), 1);
    let virtio_args = fs::read_to_string(fixture.root.path().join("virtiofsd.args")).expect("args");
    let virtio_lines: Vec<_> = virtio_args.lines().collect();
    assert!(virtio_lines.windows(2).any(|pair| pair == ["--sandbox", "namespace"]));
    assert_eq!(virtio_lines.iter().filter(|line| **line == "--shared-dir").count(), 1);
    assert!(virtio_lines.windows(2).any(|pair| pair == ["--shared-dir", SHARE_ARG]));
    assert_eq!(
        fs::read_to_string(fixture.root.path().join(VIRTIO_SHARE_IDENTITY_FILE))
            .expect("bound share identity"),
        fs::read_to_string(fixture.root.path().join(SHARE_IDENTITY_FILE))
            .expect("held share identity")
    );
    assert_eq!(
        fs::metadata(fixture.runtime.join(session_directory_name()))
            .expect("runtime")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    handle.stop(Duration::from_secs(1)).expect("stop");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn snapshot_request_and_published_files_exclude_task_material() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let task_material = [SNAPSHOT_SECRET, SNAPSHOT_NONCE, SESSION_ID.as_bytes()].concat();
    assert!(SCRATCH.len() >= task_material.len());
    let mut task_scratch = vec![0_u8; SCRATCH.len()];
    task_scratch[..task_material.len()].copy_from_slice(&task_material);
    fs::write(fixture.root.path().join("scratch"), &task_scratch).expect("task scratch");
    fs::write(fixture.root.path().join("share").join("task-material"), &task_material)
        .expect("task share");
    assert!(
        fs::read(fixture.root.path().join("scratch"))
            .expect("task scratch contents")
            .windows(SNAPSHOT_SECRET.len())
            .any(|window| window == SNAPSHOT_SECRET)
    );
    assert!(
        fs::read(fixture.root.path().join("share").join("task-material"))
            .expect("task share contents")
            .windows(SNAPSHOT_NONCE.len())
            .any(|window| window == SNAPSHOT_NONCE)
    );
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("template snapshot and first restore");
    assert_eq!(first.start_timing().expect("timing").kind, VmStartKind::Restore);
    let snapshot = fixture.runtime.join("snapshots").join(sidecars.snapshot_key(&plan));
    assert_eq!(fs::read(snapshot.join("scratch.raw")).expect("pinned scratch").as_slice(), SCRATCH);
    let cache_entries = fs::read_dir(&snapshot).expect("snapshot cache").count();
    let state_entries = fs::read_dir(snapshot.join("snapshot")).expect("state directory").count();
    assert_eq!(cache_entries, EXPECTED_CACHE_ENTRIES);
    assert_eq!(state_entries, EXPECTED_STATE_FILES);
    let mut inspected = 0;
    for path in SNAPSHOT_FILES
        .iter()
        .map(|name| snapshot.join(name))
        .chain(std::iter::once(fixture.root.path().join(SNAPSHOT_REQUEST_LOG)))
    {
        let bytes = fs::read(&path).expect("snapshot material");
        assert!(!bytes.is_empty(), "empty snapshot material: {}", path.display());
        for forbidden in [SNAPSHOT_SECRET, SNAPSHOT_NONCE, SESSION_ID.as_bytes()] {
            assert!(!bytes.windows(forbidden.len()).any(|window| window == forbidden));
        }
        inspected += 1;
    }
    assert_eq!(inspected, SNAPSHOT_FILES.len() + 1);
    first.stop(Duration::from_secs(1)).expect("first stop");
    let second = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cached restore");
    assert_eq!(second.start_timing().expect("timing").kind, VmStartKind::Restore);
    second.stop(Duration::from_secs(1)).expect("second stop");
    fs::write(snapshot.join("snapshot/state.json"), b"").expect("invalidate cached state");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("invalid cache falls back to cold boot");
    assert_eq!(
        fallback.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::Invalid)
    );
    fallback.stop(Duration::from_secs(1)).expect("fallback stop");
}

#[test]
fn guest_init_waits_for_share_hotplug_before_starting_services() {
    let image = include_str!("../../../../nix/agent-guest-image.nix");
    let init = image
        .split_once("  init = pkgs.writeScript \"gitvane-guest-init\"")
        .expect("guest init")
        .1
        .split_once("  startService = pkgs.writeScript")
        .expect("end of guest init")
        .0;
    let ready = init.find("gitvane-init: awaiting worktree virtiofs").expect("template marker");
    let mount = init
        .find("until ${busybox}/bin/mount -t virtiofs gitvane-worktree /worktree")
        .expect("mount retry after hotplug");
    let service = init.find("step services").expect("services after mount");
    assert!(ready < mount && mount < service);
    assert!(init[mount..service].contains("${busybox}/bin/sleep ${worktreeMountRetryDelay}"));
    assert!(init[mount..service].contains("${toString worktreeMountAttempts}"));
    let x86 = image
        .split_once("if system == \"x86_64-linux\" then ''")
        .expect("x86 kernel config")
        .1
        .split_once("'' else ''")
        .expect("end of x86 kernel config")
        .0;
    assert!(x86.contains("CONFIG_ACPI=y"));
    assert!(x86.contains("CONFIG_HOTPLUG_PCI=y"));
    assert!(x86.contains("CONFIG_HOTPLUG_PCI_ACPI=y"));
}

#[cfg(target_arch = "aarch64")]
#[test]
fn aarch64_cold_boots_with_share_instead_of_hotplugging_after_restore() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshots");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let backend =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("cold boot with attached share");
    assert_eq!(
        backend.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::Unsupported)
    );
    let args = fs::read_to_string(fixture.root.path().join("cloud-hypervisor.args"))
        .expect("VMM arguments");
    assert!(args.lines().any(|arg| arg == "--fs"));
    assert!(!args.lines().any(|arg| arg == "--restore"));
    assert!(!fixture.runtime.join("snapshots").exists());
    backend.stop(Duration::from_secs(1)).expect("stop");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn template_snapshot_attaches_virtiofs_after_restore() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("capture and restore template");
    assert_eq!(first.start_timing().expect("first timing").kind, VmStartKind::Restore);
    let snapshot = fixture.runtime.join("snapshots").join(sidecars.snapshot_key(&plan));
    let config: serde_json::Value = serde_json::from_slice(
        &fs::read(snapshot.join("snapshot/config.json")).expect("snapshot config"),
    )
    .expect("snapshot json");
    assert!(config["fs"].is_null());
    let attach: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.root.path().join(RESTORE_ATTACH_LOG)).expect("share attach request"),
    )
    .expect("share attach json");
    assert_eq!(attach["tag"], "gitvane-worktree");
    assert_eq!(
        attach["socket"],
        fixture
            .runtime
            .join(session_directory_name())
            .join("virtiofs.sock")
            .to_str()
            .expect("socket path")
    );
    first.stop(Duration::from_secs(1)).expect("first stop");
    let second = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("restore cached template");
    assert_eq!(second.start_timing().expect("cached timing").kind, VmStartKind::Restore);
    assert!(fixture.root.path().join(RESTORE_ATTACH_LOG).exists());
    second.stop(Duration::from_secs(1)).expect("second stop");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn late_template_scratch_change_restores_source_before_cold_boot() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    let template = fixture.runtime.join("snapshots").join(sidecars.snapshot_key(&plan));
    let image = template.join("scratch.raw");
    assert_eq!(fs::read(&image).expect("original template"), SCRATCH);
    fs::write(
        fixture.root.path().join(LATE_TEMPLATE_CHANGE),
        image.to_str().expect("template path"),
    )
    .expect("schedule change after digest check");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after late template change");
    assert_eq!(
        fallback.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxLaunchFailed { stage: MicroVmStage::Boot }
        ))
    );
    assert_eq!(fs::read(fixture.root.path().join("scratch")).expect("attached scratch"), SCRATCH);
    assert_ne!(fs::read(image).expect("changed template"), SCRATCH);
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn restore_vm_exit_is_typed_and_its_console_is_retained() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_EXIT_MARKER), b"").expect("exit restored VM");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after restore exit");
    assert_eq!(
        fallback.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxVmExited {
                exit: shared_types::microvm::GuestExit::Code { code: RESTORE_EXIT_CODE },
            }
        ))
    );
    let console = fallback.console_tail().expect("console tail").expect("captured console");
    assert!(
        console
            .windows(b"restore setup failure".len())
            .any(|part| part == b"restore setup failure")
    );
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn restore_share_attach_rejection_surfaces_api_cause() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_ATTACH_FAILURE_MARKER), b"")
        .expect("reject share attach");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after share rejection");
    match fallback.start_timing().expect("timing").kind {
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxApiRejected { operation, status, response },
        )) => {
            assert_eq!(operation, LinuxRestoreOperation::AttachShare);
            assert_eq!(status, "HTTP/1.1 500 Internal Server Error");
            assert!(response.contains(RESTORE_ATTACH_FAILURE_DETAIL));
        }
        kind => panic!("unexpected restore failure: {kind:?}"),
    }
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn malformed_share_attach_status_is_typed_without_panicking() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_ATTACH_MALFORMED_MARKER), b"")
        .expect("send malformed share attach status");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after malformed status");
    match fallback.start_timing().expect("timing").kind {
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxApiRejected { operation, status, .. },
        )) => {
            assert_eq!(operation, LinuxRestoreOperation::AttachShare);
            assert!(status.is_empty());
        }
        kind => panic!("unexpected restore failure: {kind:?}"),
    }
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn malformed_resume_status_is_typed_without_panicking() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_RESUME_MALFORMED_MARKER), b"")
        .expect("send malformed resume status");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after malformed status");
    match fallback.start_timing().expect("timing").kind {
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxApiRejected { operation, status, .. },
        )) => {
            assert_eq!(operation, LinuxRestoreOperation::Resume);
            assert!(status.is_empty());
        }
        kind => panic!("unexpected restore failure: {kind:?}"),
    }
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn incomplete_resume_status_eof_surfaces_transport_cause() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_RESUME_EOF_MARKER), b"")
        .expect("close incomplete resume status");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after incomplete status");
    assert_eq!(
        fallback.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxApiStatusIncomplete {
                operation: LinuxRestoreOperation::Resume,
                status: INCOMPLETE_API_STATUS.to_owned(),
                cause: LinuxApiStatusFailure::Eof,
            }
        ))
    );
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn incomplete_resume_status_survives_vm_exit() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_RESUME_EOF_EXIT_MARKER), b"")
        .expect("exit after incomplete resume status");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after incomplete status and VMM exit");
    assert_eq!(
        fallback.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxApiStatusIncomplete {
                operation: LinuxRestoreOperation::Resume,
                status: INCOMPLETE_API_STATUS.to_owned(),
                cause: LinuxApiStatusFailure::Eof,
            }
        ))
    );
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn resume_connect_failure_surfaces_transport_cause() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_RESUME_CONNECT_MARKER), b"")
        .expect("remove resume API socket");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after resume connect failure");
    match fallback.start_timing().expect("timing").kind {
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxApiTransportFailed { operation, stage, cause, detail },
        )) => {
            assert_eq!(operation, LinuxRestoreOperation::Resume);
            assert_eq!(stage, LinuxApiTransportStage::Connect);
            assert_eq!(cause, LinuxApiTransportCause::NotFound);
            assert!(!detail.is_empty());
        }
        kind => panic!("unexpected restore failure: {kind:?}"),
    }
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn incomplete_resume_status_timeout_surfaces_transport_cause() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_RESUME_TIMEOUT_MARKER), b"")
        .expect("stall incomplete resume status");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after status timeout");
    assert_eq!(
        fallback.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxApiStatusIncomplete {
                operation: LinuxRestoreOperation::Resume,
                status: INCOMPLETE_API_STATUS.to_owned(),
                cause: LinuxApiStatusFailure::Timeout,
            }
        ))
    );
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn restore_resume_rejection_surfaces_api_cause() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("publish template");
    first.stop(Duration::from_secs(1)).expect("stop first launch");
    fs::write(fixture.root.path().join(RESTORE_RESUME_FAILURE_MARKER), b"")
        .expect("reject restore resume");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("cold launch after resume rejection");
    match fallback.start_timing().expect("timing").kind {
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
            RestoreFailureReason::LinuxApiRejected { operation, status, response },
        )) => {
            assert_eq!(operation, LinuxRestoreOperation::Resume);
            assert_eq!(status, "HTTP/1.1 500 Internal Server Error");
            assert!(response.contains(RESTORE_RESUME_FAILURE_DETAIL));
        }
        kind => panic!("unexpected restore failure: {kind:?}"),
    }
    let console = fallback.console_tail().expect("console tail").expect("captured response");
    let console = String::from_utf8(console).expect("text response");
    assert!(console.contains("500 Internal Server Error"));
    assert!(console.contains(RESTORE_RESUME_FAILURE_DETAIL));
    fallback.stop(Duration::from_secs(1)).expect("stop fallback");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn snapshot_capture_exposes_task_material_rejection() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    assert!(SCRATCH.len() >= SESSION_ID.len());
    let mut scratch = vec![0_u8; SCRATCH.len()];
    scratch[..SESSION_ID.len()].copy_from_slice(SESSION_ID.as_bytes());
    fs::write(fixture.root.path().join("scratch"), scratch).expect("scratch before plan");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("cold launch after rejected capture");
    assert_eq!(
        handle.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::TaskMaterial)
    );
    assert!(!fixture.runtime.join("snapshots").join(sidecars.snapshot_key(&plan)).exists());
    handle.stop(Duration::from_secs(1)).expect("stop");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn restored_setup_skips_linux_snapshot_allocation_and_preserves_source() {
    let restored: Vec<u8> = (0..DENSE_SETUP_BYTES).map(|index| index as u8).collect();
    let fixture = fixture_with_scratch(&restored);
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let scratch_path = fixture.root.path().join("scratch");
    let source_path = fixture.root.path().join("published.img");
    fs::write(&source_path, &restored).expect("published setup image");
    let source = fs::File::open(&source_path).expect("open published setup image");
    let share = fs::File::open(fixture.root.path().join("share")).expect("open share");
    let restored_plan = DevicePlan::from_spec_with_restored_source(&fixture.spec, &share, &source)
        .expect("restored setup plan");
    fixture.record_share_identity(restored_plan.share_file());
    let setup_template =
        fixture.runtime.join("snapshots").join(sidecars.snapshot_key(&restored_plan));
    assert!(source.metadata().expect("source allocation").blocks() > 0);
    assert!(fs::metadata(&scratch_path).expect("scratch allocation").blocks() > 0);
    let first = LinuxBackend::start_with_host(&restored_plan, &sidecars, &fixture.runtime, &host)
        .expect("restored setup startup");
    assert_eq!(
        first.start_timing().expect("startup timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoredSetup)
    );
    let setup_blocks = match fs::metadata(setup_template.join("scratch.raw")) {
        Ok(metadata) => metadata.blocks(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
        Err(error) => panic!("snapshot allocation: {error}"),
    };
    assert_eq!(setup_blocks, 0);
    assert!(!setup_template.exists());
    assert_eq!(fs::read(&scratch_path).expect("launch disk"), restored);
    first.stop(Duration::from_secs(1)).expect("restored setup stop");
    fs::write(&scratch_path, vec![0_u8; restored.len()]).expect("mutate run disk");
    let second = LinuxBackend::start_with_host(&restored_plan, &sidecars, &fixture.runtime, &host)
        .expect("restored setup relaunch");
    assert_eq!(
        second.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoredSetup)
    );
    assert_eq!(fs::read(&scratch_path).expect("launch disk"), restored);
    second.stop(Duration::from_secs(1)).expect("restored setup stop");
    fs::write(&source_path, vec![0_u8; restored.len()]).expect("change published image");
    let late_change =
        LinuxBackend::start_with_host(&restored_plan, &sidecars, &fixture.runtime, &host)
            .expect("changed published source cold boots");
    assert_eq!(
        late_change.start_timing().expect("late change timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoredSetup)
    );
    assert_eq!(fs::read(&scratch_path).expect("cold launch disk"), restored);
    late_change.stop(Duration::from_secs(1)).expect("late change stop");
    let changed_scratch = vec![0_u8; restored.len()];
    fs::write(&scratch_path, &changed_scratch).expect("change scratch after source mutation");
    assert!(matches!(
        LinuxBackend::start_with_host(&restored_plan, &sidecars, &fixture.runtime, &host),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Boot, .. })
    ));
    assert_eq!(fs::read(&scratch_path).expect("rejected launch disk"), changed_scratch);
}

#[cfg(target_arch = "x86_64")]
#[test]
fn guest_scratch_format_does_not_invalidate_linux_snapshot_restore() {
    let blank = vec![0_u8; DENSE_SETUP_BYTES];
    let fixture = fixture_with_layer(&blank);
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let scratch_path = fixture.root.path().join("scratch");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::new();
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("capture blank template");
    assert_eq!(first.start_timing().expect("capture timing").kind, VmStartKind::Restore);
    first.stop(Duration::from_secs(1)).expect("capture stop");
    let template = fixture.runtime.join("snapshots").join(sidecars.snapshot_key(&plan));
    assert_eq!(fs::read(template.join("scratch.raw")).expect("template image"), blank);
    let template_config: serde_json::Value = serde_json::from_slice(
        &fs::read(template.join("snapshot/config.json")).expect("template config"),
    )
    .expect("template json");
    let template_disks = template_config["disks"].as_array().expect("template disks");
    assert!(template_disks.len() >= 2);
    assert_eq!(template_disks.len(), plan.layer_files().len() + 2);
    for disk in template_disks {
        assert_eq!(disk["sparse"], true);
        assert!(disk.get("image_type").is_none());
    }
    let mut formatted = blank.clone();
    formatted[EXT4_MAGIC_OFFSET..EXT4_MAGIC_OFFSET + EXT4_MAGIC.len()].copy_from_slice(&EXT4_MAGIC);
    fs::write(&scratch_path, &formatted).expect("guest-formatted task scratch");
    assert_eq!(fs::read(template.join("scratch.raw")).expect("cached image"), blank);
    let restored = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("restore after task scratch format");
    assert_eq!(restored.start_timing().expect("restore timing").kind, VmStartKind::Restore);
    let config_path = fixture.runtime.join(session_directory_name()).join("restore/config.json");
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(config_path).expect("restored config")).expect("json");
    let disks = config["disks"].as_array().expect("restored disks");
    assert!(disks.len() >= 2);
    assert_eq!(disks.len(), plan.layer_files().len() + 2);
    for disk in disks {
        assert_eq!(disk["image_type"], "Raw");
        assert_eq!(disk["sparse"], false);
    }
    let scratch_disk = &config["disks"][1];
    assert_eq!(scratch_disk["disable_io_uring"], true);
    assert_eq!(scratch_disk["disable_aio"], true);
    assert_eq!(fs::read(&scratch_path).expect("attached scratch"), blank);
    restored.stop(Duration::from_secs(1)).expect("restore stop");
    let mut different = blank.clone();
    different[0] = MODIFIED_SCRATCH_BYTE;
    fs::write(template.join("scratch.raw"), &different).expect("change template image");
    fs::write(&scratch_path, &blank).expect("fresh blank scratch");
    let fallback = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
        .expect("different digest cold start");
    assert_eq!(
        fallback.start_timing().expect("fallback timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::BlankScratchDigestMismatch)
    );
    fallback.stop(Duration::from_secs(1)).expect("fallback stop");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn snapshot_capture_profile_switch_refusal_does_not_retry_cold_launch() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let host = FakeHost::missing_child_profile(VIRTIO_CHILD_PROFILE);
    assert!(matches!(
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        })
    ));
    assert_eq!(*host.profile_requests.lock().expect("profile requests"), 1);
    assert!(!fixture.runtime.join(session_directory_name()).exists());
    assert!(!fixture.root.path().join("virtiofsd.pid").exists());
    assert!(!fixture.root.path().join("cloud-hypervisor.pid").exists());
}

#[cfg(target_arch = "x86_64")]
#[test]
fn snapshot_template_and_session_remove_reaped_virtio_pid_locks() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("snapshot and session launch");
    let snapshots = fixture.runtime.join("snapshots");
    let cache = snapshots.join(sidecars.snapshot_key(&plan));
    assert!(cache.is_dir());
    assert_eq!(fs::read_dir(&snapshots).expect("snapshot entries").count(), 1);
    let session_lock = fixture.runtime.join(session_directory_name()).join(VIRTIO_PID_LOCK);
    assert!(session_lock.is_file());
    handle.stop(Duration::from_secs(1)).expect("session teardown");
    assert!(!session_lock.exists());
    assert!(!fixture.runtime.join(session_directory_name()).exists());
}

#[test]
fn held_virtio_pid_lock_remains_residue_until_released() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("session launch");
    let lock_path = fixture.runtime.join(session_directory_name()).join(VIRTIO_PID_LOCK);
    let lock = fs::File::open(&lock_path).expect("pid lock");
    let virtio = pid(fixture.root.path(), "virtiofsd");
    assert_eq!(unsafe { libc::kill(virtio, libc::SIGKILL) }, SIGNAL_SUCCESS);
    let deadline = Instant::now() + PROBE_EXIT_DEADLINE;
    loop {
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(PROBE_POLL_INTERVAL);
    }
    let error = handle.stop(Duration::from_secs(1)).expect_err("held pid lock residue");
    let Error::MicroVmTeardown { residue, .. } = error else {
        panic!("held lock must leave teardown residue");
    };
    assert!(!residue.is_empty());
    assert!(residue.iter().any(|item| item.identifier == lock_path.display().to_string()));
    assert!(lock_path.is_file());
    drop(lock);
    handle.stop(Duration::from_secs(1)).expect("retry teardown");
    assert!(!fixture.runtime.join(session_directory_name()).exists());
}

#[cfg(target_arch = "x86_64")]
#[test]
fn template_launch_error_survives_pid_lock_cleanup_failure() {
    let fixture = fixture();
    let sidecar = fixture.sidecars.join("virtiofsd");
    let script = fs::read_to_string(&sidecar).expect("virtiofsd script");
    let changed = script.replace(
        "pid_lock = open(paths[0] + '.pid', 'w')",
        "os.mkdir(paths[0] + '.pid')\n    sys.exit(1)",
    );
    assert_ne!(changed, script);
    make_sidecar_writable(&sidecar);
    fs::write(&sidecar, changed).expect("virtiofsd script");
    write_manifest(&fixture.sidecars);
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let error = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
        .err()
        .expect("template launch error");
    assert!(matches!(error, Error::MicroVmFailed { stage: MicroVmStage::Boot, .. }));
    let templates: Vec<_> = fs::read_dir(&fixture.runtime)
        .expect("runtime entries")
        .map(|entry| entry.expect("runtime entry").path())
        .filter(|path| {
            path.file_name().expect("runtime name").to_string_lossy().starts_with("template-")
        })
        .collect();
    assert_eq!(templates.len(), 1);
    assert!(templates[0].join(VIRTIO_PID_LOCK).is_dir());
}

#[cfg(target_arch = "x86_64")]
#[test]
fn snapshot_capture_io_failure_falls_back_to_cold_launch() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot");
    let cloud = fixture.sidecars.join("cloud-hypervisor");
    let script = fs::read_to_string(&cloud).expect("cloud script");
    let changed = script.replace(
        "(destination / 'config.json').write_text(json.dumps(configuration))",
        "raise OSError('snapshot write failed')",
    );
    assert_ne!(changed, script);
    make_sidecar_writable(&cloud);
    fs::write(&cloud, changed).expect("cloud script");
    write_manifest(&fixture.sidecars);
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("cold launch after snapshot failure");
    assert_eq!(
        handle.start_timing().expect("timing").kind,
        VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed)
    );
    assert!(fixture.root.path().join(SNAPSHOT_REQUEST_LOG).exists());
    assert!(fixture.root.path().join("cloud-hypervisor.pid").exists());
    handle.stop(Duration::from_secs(1)).expect("stop");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn snapshot_restore_profile_switch_refusal_does_not_retry_cold_launch() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot");
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let first = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
        .expect("capture snapshot");
    first.stop(Duration::from_secs(1)).expect("stop first");
    let host = FakeHost::missing_child_profile(VIRTIO_CHILD_PROFILE);
    assert!(matches!(
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        })
    ));
    assert_eq!(*host.profile_requests.lock().expect("profile requests"), 1);
    assert!(!fixture.runtime.join(session_directory_name()).exists());
}

#[cfg(target_arch = "x86_64")]
#[test]
fn concurrent_template_builds_publish_one_cache_entry_without_losing_startup() {
    let fixture = fixture();
    fs::write(fixture.root.path().join(SNAPSHOT_MARKER), b"enabled").expect("enable snapshot API");
    let second_scratch = fixture.root.path().join("second-scratch");
    fs::write(&second_scratch, SCRATCH).expect("second scratch");
    let first = fixture.plan();
    let second_spec = BackendSpec::new(
        MicroVmSessionId::try_from(SECOND_SESSION_ID.to_owned()).expect("second session"),
        arch(),
        GuestArtifacts {
            kernel: fixture.root.path().join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL).into(),
            kernel_bytes: KERNEL.len() as u64,
            base_disk: fixture.root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE).into(),
            base_disk_bytes: BASE.len() as u64,
            scratch_disk: second_scratch,
        },
        fixture.root.path().join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH.len() as u64,
        },
    )
    .expect("second spec");
    let second = DevicePlan::from_spec(&second_spec).expect("second plan");
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    assert_eq!(sidecars.snapshot_key(&first), sidecars.snapshot_key(&second));
    let host = FakeHost::new();
    let barrier = Barrier::new(2);
    std::thread::scope(|scope| {
        let first_start = scope.spawn(|| {
            barrier.wait();
            let handle = LinuxBackend::start_with_host(&first, &sidecars, &fixture.runtime, &host)
                .expect("first startup");
            let kind = handle.start_timing().expect("first timing").kind;
            handle.stop(Duration::from_secs(1)).expect("first stop");
            kind
        });
        let second_start = scope.spawn(|| {
            barrier.wait();
            let handle = LinuxBackend::start_with_host(&second, &sidecars, &fixture.runtime, &host)
                .expect("second startup");
            let kind = handle.start_timing().expect("second timing").kind;
            handle.stop(Duration::from_secs(1)).expect("second stop");
            kind
        });
        assert!(matches!(
            first_start.join().expect("first thread"),
            VmStartKind::ColdBoot | VmStartKind::Restore | VmStartKind::ColdBootFallback(_)
        ));
        assert!(matches!(
            second_start.join().expect("second thread"),
            VmStartKind::ColdBoot | VmStartKind::Restore | VmStartKind::ColdBootFallback(_)
        ));
    });
    let entries = fs::read_dir(fixture.runtime.join("snapshots")).expect("snapshot root").count();
    assert_eq!(entries, 1);
}

#[test]
fn virtiofsd_launch_honors_guest_direct_reads() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("start");
    let args = fs::read_to_string(fixture.root.path().join("virtiofsd.args")).expect("args");
    let lines: Vec<_> = args.lines().collect();
    assert!(lines.len() >= 5);
    assert_eq!(lines.iter().filter(|line| **line == VIRTIO_DIRECT_IO_FLAG).count(), 1);
    handle.stop(Duration::from_secs(1)).expect("stop");
}

#[test]
fn share_launch_uses_held_directory_after_visible_path_swap() {
    let fixture = fixture();
    let plan = fixture.plan();
    let visible = fixture.root.path().join("share");
    fs::rename(&visible, fixture.root.path().join(HELD_SHARE_DIR)).expect("move held share");
    fs::create_dir(&visible).expect("replacement share");
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("start from held share");
    assert_eq!(
        fs::read_to_string(fixture.root.path().join(VIRTIO_SHARE_IDENTITY_FILE))
            .expect("virtio share identity"),
        fs::read_to_string(fixture.root.path().join(SHARE_IDENTITY_FILE))
            .expect("held share identity")
    );
    let replacement = fs::metadata(&visible).expect("replacement metadata");
    let held = plan.share_file().metadata().expect("held metadata");
    assert_ne!((replacement.dev(), replacement.ino()), (held.dev(), held.ino()));
    handle.stop(Duration::from_secs(1)).expect("stop");
}

#[test]
fn resolved_sidecars_refuse_in_place_replacement() {
    let mut checked = 0;
    for name in ["cloud-hypervisor", "virtiofsd"] {
        let fixture = fixture();
        let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
        let sidecar = if name == "cloud-hypervisor" {
            SidecarName::CloudHypervisor
        } else {
            SidecarName::Virtiofsd
        };
        let (mut command, executable) = sidecars.command(sidecar).expect("verified command");
        let path = fixture.sidecars.join(name);
        make_sidecar_writable(&path);
        fs::write(&path, b"#!/bin/sh\nexit 99\n").expect("replace bytes");
        let error = command.spawn().expect_err("modified descriptor must refuse");
        assert_eq!(error.raw_os_error(), Some(CHILD_SIDECAR_FAILURE_ERRNO));
        assert!(matches!(
            child_spawn_error(&error, MicroVmStage::Mount, &fixture.plan().session_id().clone()),
            Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::SidecarDigestMismatch
            }
        ));
        drop(executable);
        checked += 1;
    }
    assert_eq!(checked, 2);
    let fixture = fixture();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let (mut command, executable) =
        sidecars.command(SidecarName::Virtiofsd).expect("verified command");
    let descriptor = executable.as_raw_fd();
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(descriptor, libc::F_SETFD, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let original = fixture.sidecars.join("virtiofsd");
    fs::rename(&original, fixture.sidecars.join("verified-virtiofsd")).expect("move verified file");
    let marker = fixture.root.path().join("swapped-executed");
    fs::write(&original, format!("#!/bin/sh\ntouch '{}'\n", marker.display()))
        .expect("replacement script");
    fs::set_permissions(&original, fs::Permissions::from_mode(0o555)).expect("replacement mode");
    let _ = command.output();
    assert!(!marker.exists());
}

#[test]
fn stop_reaps_children_removes_runtime_and_handshake_works() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("start");
    let stream = handle.connect_vsock(RELAY_PORT).expect("vsock");
    drop(stream);
    assert_eq!(
        fs::read(fixture.root.path().join("handshake")).expect("handshake"),
        format!("CONNECT {RELAY_PORT}\n").as_bytes()
    );
    let vm = pid(fixture.root.path(), "cloud-hypervisor");
    let virtio = pid(fixture.root.path(), "virtiofsd");
    handle.stop(Duration::from_secs(1)).expect("stop");
    assert!(gone(vm));
    assert!(gone(virtio));
    assert!(!fixture.runtime.join(session_directory_name()).exists());
}

#[test]
fn malformed_vsock_acknowledgements_are_refused() {
    let mut executed = 0;
    for reply in [
        "OK 4294967296\\n",
        "OK 0\\n",
        "OK x\\n",
        "OK 1234567890123456789012345678901234567890123456789012345678901234\\n",
    ] {
        let fixture = fixture();
        let cloud = fixture.sidecars.join("cloud-hypervisor");
        let script = fs::read_to_string(&cloud).expect("script");
        let changed = script.replace("b'OK 3\\n'", &format!("b'{reply}'"));
        assert_ne!(changed, script);
        make_sidecar_writable(&cloud);
        fs::write(&cloud, changed).expect("script");
        write_manifest(&fixture.sidecars);
        let plan = fixture.plan();
        let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
        let handle =
            LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
                .expect("start");
        assert!(matches!(
            handle.connect_vsock(RELAY_PORT),
            Err(Error::MicroVmFailed { stage: MicroVmStage::Stream, .. })
        ));
        handle.stop(Duration::from_secs(1)).expect("stop");
        executed += 1;
    }
    assert_eq!(executed, 4);
}

#[test]
fn failed_power_button_response_is_not_clean_stop() {
    let fixture = fixture();
    let cloud = fixture.sidecars.join("cloud-hypervisor");
    let script = fs::read_to_string(&cloud).expect("script");
    let changed = script.replace("HTTP/1.1 204 No Content", "HTTP/1.1 500 Internal Error");
    assert_ne!(changed, script);
    make_sidecar_writable(&cloud);
    fs::write(&cloud, changed).expect("script");
    write_manifest(&fixture.sidecars);
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("start");
    assert!(matches!(
        handle.stop(Duration::from_secs(1)),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Stop, .. })
    ));
    assert!(!fixture.runtime.join(session_directory_name()).exists());
}

#[test]
fn drop_without_stop_reaps_children() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("start");
    let vm = pid(fixture.root.path(), "cloud-hypervisor");
    let virtio = pid(fixture.root.path(), "virtiofsd");
    drop(handle);
    assert!(gone(vm));
    assert!(gone(virtio));
    assert!(!fixture.runtime.join(session_directory_name()).exists());
}

#[test]
fn deep_runtime_root_limits_session_socket_paths() {
    let mut fixture = fixture();
    let acceptance = tempfile::Builder::new()
        .prefix("gitvane-guest-accept-xx")
        .tempdir_in("/tmp")
        .expect("acceptance root");
    let scratch_root = acceptance.path().join("scratch");
    fs::create_dir(&scratch_root).expect("scratch root");
    let scratch = tempfile::tempdir_in(&scratch_root).expect("scratch directory");
    let runtime = scratch.path().join("runtime");
    fs::create_dir(&runtime).expect("runtime");
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).expect("runtime mode");
    let legacy_socket = runtime.join(SESSION_ID).join("virtiofs.sock");
    let session_socket = runtime.join(session_directory_name()).join("virtiofs.sock");
    assert!(legacy_socket.as_os_str().as_bytes().len() > MAX_UNIX_SOCKET_PATH_BYTES);
    assert!(session_socket.as_os_str().as_bytes().len() <= MAX_UNIX_SOCKET_PATH_BYTES);
    fixture.runtime = runtime;
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let handle =
        LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
            .expect("session launch under acceptance root");
    assert!(session_socket.exists());
    handle.stop(Duration::from_secs(1)).expect("session stop");
    assert!(!session_socket.exists());

    let overflow_runtime = scratch.path().join("nested-runtime-directory").join("runtime");
    fs::create_dir_all(&overflow_runtime).expect("overflow runtime");
    fs::set_permissions(&overflow_runtime, fs::Permissions::from_mode(0o700))
        .expect("overflow runtime mode");
    let overflow_socket = overflow_runtime.join(session_directory_name()).join("virtiofs.sock");
    assert!(overflow_socket.as_os_str().as_bytes().len() > MAX_UNIX_SOCKET_PATH_BYTES);
    let error =
        LinuxBackend::start_with_host(&plan, &sidecars, &overflow_runtime, &FakeHost::new())
            .err()
            .expect("socket path refusal");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::SocketPathTooLong
        }
    ));
    assert!(!overflow_runtime.join(session_directory_name()).exists());
}

#[test]
fn existing_runtime_directory_is_refused() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    fs::create_dir(fixture.runtime.join(session_directory_name())).expect("existing");
    let error = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &FakeHost::new())
        .err()
        .expect("refusal");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        }
    ));
}

#[test]
fn preflight_refuses_in_order_before_creating_runtime() {
    let mut executed = 0;
    for (failure, reason, expected_calls) in [
        ("arch", MicroVmRefusal::WrongArchitecture, &["arch"][..]),
        ("kvm", MicroVmRefusal::MissingKvm, &["arch", "kvm"][..]),
        ("userns", MicroVmRefusal::UserNamespaceDenied, &["arch", "kvm", "userns"][..]),
    ] {
        let fixture = fixture();
        let plan = fixture.plan();
        let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
        let host = FakeHost::failing(failure);
        let error = LinuxBackend::start_with_host(&plan, &sidecars, &fixture.runtime, &host)
            .err()
            .expect("preflight refusal");
        assert!(
            matches!(error, Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason: found } if found == reason)
        );
        assert_eq!(host.calls.lock().expect("calls").as_slice(), expected_calls);
        assert!(!fixture.runtime.join(session_directory_name()).exists());
        executed += 1;
    }
    assert!(executed > 0);
    assert_eq!(executed, 3);
}
