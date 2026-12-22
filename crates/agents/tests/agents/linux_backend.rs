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
        CHILD_SIDECAR_FAILURE_ERRNO, ChildCloseRange, ChildSetupStep, LinuxBackend, LinuxHost,
        LinuxSidecars, SESSION_DIRECTORY_ID_BYTES, SidecarOwnerPolicy, child_setup_steps,
        child_spawn_error,
    },
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::GuestArchitecture;
use shared_types::sidecar_manifest::SidecarName;
use tempfile::TempDir;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";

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

const KERNEL: &[u8] = b"linux kernel fixture";
const BASE: &[u8] = b"base image fixture";
const SCRATCH: &[u8] =
    b"scratch image fixture scratch image fixture scratch image fixture scratch image fixture";

const SHARE_IDENTITY_FILE: &str = "share.identity";
const VIRTIO_SHARE_IDENTITY_FILE: &str = "virtiofsd.share-identity";
const PROBE_EXIT_DEADLINE: Duration = Duration::from_secs(2);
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
fn parent_apparmor_label_must_be_gitvane_enforce_before_launch() {
    let fixture = fixture();
    let plan = fixture.plan();
    let sidecars = fixture_sidecars(&fixture.sidecars, arch()).expect("sidecars");
    let rejected = [UNCONFINED_PARENT_PROFILE, COMPLAIN_PARENT_PROFILE, DIFFERENT_PARENT_PROFILE];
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
    }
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
fn template_launch_error_survives_pid_lock_cleanup_failure() {
    const VIRTIO_PID_LOCK: &str = "virtiofs.sock.pid";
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
    assert_eq!(executed, 3);
}
