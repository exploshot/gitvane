use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use agents::microvm::backend::{
    BackendDriver, BackendHandle, BackendSpec, Device, DevicePlan, GuestArtifacts, GuestExitFuture,
    GuestLayerDisk, GuestResources, MAX_MEMORY_BYTES, MAX_SCRATCH_BYTES, MAX_VCPUS,
    MIN_MEMORY_BYTES, MIN_VCPUS, PREVIEW_PORT, VmStream,
};
use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::microvm::preview::{
    GuestOutput, PreviewExposure, PreviewForwarder, PreviewVmOwnership, preview_resources,
    recover_preview_vm,
};
use agents::microvm::preview_services::PreviewServicePort;
use agents::microvm::task_protocol::MAX_PROCESS_CAP;
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use shared_types::microvm::{GuestArchitecture, GuestExit};
use shared_types::preview::{GuestLiveness, PreviewGuestLimits};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use tempfile::TempDir;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const KERNEL_BYTES: &[u8] = b"kernel image";
const BASE_BYTES: &[u8] = b"base";
const LAYER_BYTES: &[u8] = b"cached layer";
const SCRATCH_BYTES: &[u8] = b"scratch";
const CHANGED_SCRATCH_BYTES: &[u8] = b"scratcx";
const CHANGED_LAYER_BYTES: &[u8] = b"changed cached layer";

#[test]
fn snapshot_key_changes_with_layer_digest_and_ignores_task_paths() {
    let (root, spec) = fixture();
    let original = DevicePlan::from_spec(&spec).expect("base plan").snapshot_key();
    let (_other_root, other_spec) = fixture();
    assert_eq!(
        original,
        DevicePlan::from_spec(&other_spec).expect("other task plan").snapshot_key()
    );
    let layer_path = root.path().join("layer");
    fs::write(&layer_path, LAYER_BYTES).expect("layer");
    let layered = spec
        .with_layers(vec![GuestLayerDisk::new(
            "codex".to_owned(),
            layer_path.clone(),
            Sha256::digest(LAYER_BYTES).into(),
            LAYER_BYTES.len() as u64,
        )])
        .expect("layered spec");
    let first = DevicePlan::from_spec(&layered).expect("first layer plan").snapshot_key();
    assert_ne!(first, original);
    fs::write(&layer_path, CHANGED_LAYER_BYTES).expect("changed layer");
    let changed = layered
        .with_layers(vec![GuestLayerDisk::new(
            "codex".to_owned(),
            layer_path,
            Sha256::digest(CHANGED_LAYER_BYTES).into(),
            CHANGED_LAYER_BYTES.len() as u64,
        )])
        .expect("changed spec");
    let second = DevicePlan::from_spec(&changed).expect("changed layer plan").snapshot_key();
    assert_ne!(second, first);
    let read_only = DevicePlan::from_spec(&changed.read_only_share())
        .expect("read-only share plan")
        .snapshot_key();
    assert_ne!(read_only, second);
}

#[test]
fn changed_published_source_after_scratch_copy_is_unavailable_for_restore() {
    let (root, spec) = fixture();
    let published = root.path().join("published.img");
    fs::write(&published, SCRATCH_BYTES).expect("published image");
    let source = fs::File::open(&published).expect("open published image");
    let share = fs::File::open(root.path().join("share")).expect("open share");
    fs::write(&published, CHANGED_SCRATCH_BYTES).expect("change published image after copy");
    let error = DevicePlan::from_spec_with_restored_source(&spec, &share, &source)
        .err()
        .expect("changed source must refuse restore");
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::EnvironmentRestoreUnavailable }
    ));
    assert_eq!(fs::read(root.path().join("scratch")).expect("copied image"), SCRATCH_BYTES);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_staging_rejects_layer_growth_after_verification() {
    let (root, spec) = fixture();
    let path = root.path().join("layer");
    fs::write(&path, LAYER_BYTES).expect("layer");
    let spec = spec
        .with_layers(vec![GuestLayerDisk::new(
            "codex".to_owned(),
            path.clone(),
            Sha256::digest(LAYER_BYTES).into(),
            LAYER_BYTES.len() as u64,
        )])
        .expect("layer spec");
    let share = fs::File::open(root.path().join("share")).expect("share");
    let source = fs::File::open(root.path().join("scratch")).expect("restored source");
    let plan =
        DevicePlan::from_spec_with_restored_source(&spec, &share, &source).expect("verified plan");
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("opened layer")
        .write_all(b"extra")
        .expect("grown layer");
    refusal(
        agents::microvm::backend::start_macos(&plan, std::time::Instant::now())
            .err()
            .expect("grown layer refused"),
        MicroVmStage::Artifact,
        MicroVmRefusal::InvalidGuestDigest,
    );
}
const PREVIEW_TEST_SCRATCH_BYTES: u64 = 4096;
const OVERSIZED_PROCESS_IDENTITY_BYTES: usize = 1024;

#[test]
fn preview_owner_identity_proves_live_process_and_rejects_stale_boot() {
    let current = agents::current_process_identity_json().expect("current identity");
    assert!(agents::process_identity_live_json(&current).expect("live owner"));
    let mut stale: serde_json::Value = serde_json::from_str(&current).expect("identity JSON");
    stale["boot_id"] = serde_json::json!("00000000-0000-0000-0000-000000000001");
    let stale = serde_json::to_string(&stale).expect("stale identity");
    assert!(!agents::process_identity_live_json(&stale).expect("stale owner"));
    assert!(agents::process_identity_live_json("invalid").is_err());
    assert!(
        agents::process_identity_live_json(&"x".repeat(OVERSIZED_PROCESS_IDENTITY_BYTES)).is_err()
    );
}

const PREVIEW_TEST_EXCESS_BYTES: usize = 1024;
const PREVIEW_TEST_MAX_CONNECTIONS: usize = 16;
const PREVIEW_TEST_RESPONSE_HEAD_BYTES: usize = 4096;
const PREVIEW_TEST_STOP_TIMEOUT: Duration = Duration::from_secs(1);
const PREVIEW_TEST_WRITE_CHUNK: usize = 16 * 1024;
const PREVIEW_TEST_OVERSIZED_HEAD_STATUS: u16 = 431;
const PREVIEW_TEST_OVERSIZED_HEAD_BYTES: usize = 64 * 1024;
const PREVIEW_TEST_REQUEST_HEAD_BYTES: usize = 1024;
const PREVIEW_TEST_INTERIM_STATUS: u16 = 100;
const PREVIEW_TEST_EARLY_HINTS_STATUS: u16 = 103;
const PREVIEW_TEST_CHUNKED_BODY: &[u8] = b"4\r\nWiki\r\n0\r\nX-Preview: yes\r\n\r\n";
const PREVIEW_TEST_DELAYED_BODY: Duration = Duration::from_millis(300);
const PREVIEW_TEST_GUEST_PORT: u16 = 3000;
const PREVIEW_TEST_OK_STATUS: u16 = 200;
const PREVIEW_TEST_LARGE_BYTES: usize = 4 * 1024 * 1024;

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

fn fixture() -> (TempDir, BackendSpec) {
    let root = tempfile::tempdir().expect("fixture");
    let kernel = root.path().join("kernel");
    let base = root.path().join("base");
    let scratch = root.path().join("scratch");
    let share = root.path().join("share");
    std::fs::write(&kernel, KERNEL_BYTES).expect("kernel");
    std::fs::write(&base, BASE_BYTES).expect("base");
    std::fs::write(&scratch, SCRATCH_BYTES).expect("scratch");
    std::fs::create_dir(&share).expect("share");
    let spec = fixture_spec(&root, SCRATCH_BYTES.len() as u64);
    (root, spec)
}

fn fixture_spec(root: &TempDir, scratch_bytes: u64) -> BackendSpec {
    configured_spec(root, scratch_bytes, |_, _| {})
}

fn configured_spec(
    root: &TempDir,
    scratch_bytes: u64,
    configure: impl FnOnce(&mut GuestArtifacts, &mut std::path::PathBuf),
) -> BackendSpec {
    let mut artifacts = GuestArtifacts {
        kernel: root.path().join("kernel"),
        kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
        kernel_bytes: KERNEL_BYTES.len() as u64,
        base_disk: root.path().join("base"),
        base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
        base_disk_bytes: BASE_BYTES.len() as u64,
        scratch_disk: root.path().join("scratch"),
    };
    let mut share = root.path().join("share");
    configure(&mut artifacts, &mut share);
    BackendSpec::new(
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        arch(),
        artifacts,
        share,
        GuestResources { vcpus: MIN_VCPUS, memory_bytes: MIN_MEMORY_BYTES, scratch_bytes },
    )
    .expect("spec")
}

#[test]
fn preview_share_is_read_only_in_device_plan() {
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec.read_only_share()).expect("preview plan");
    let shares: Vec<_> = plan
        .devices()
        .iter()
        .filter_map(|device| match device {
            Device::Share { read_only, .. } => Some(*read_only),
            _ => None,
        })
        .collect();
    assert_eq!(shares.len(), 1);
    assert_eq!(shares, vec![true]);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_staged_scratch_rejects_path_replacement_after_validation() {
    let (root, spec) = fixture();
    let share = fs::File::open(root.path().join("share")).expect("share");
    let source = fs::File::open(root.path().join("scratch")).expect("restored source");
    let plan =
        DevicePlan::from_spec_with_restored_source(&spec, &share, &source).expect("validated plan");
    let scratch = plan
        .devices()
        .iter()
        .find_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.clone()),
            _ => None,
        })
        .expect("scratch device");
    let held = scratch.with_extension("held");
    fs::rename(&scratch, &held).expect("move validated scratch");
    fs::write(&scratch, b"replaced").expect("replacement scratch");
    assert!(matches!(
        agents::microvm::backend::start_macos(&plan, std::time::Instant::now()),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Mount, .. })
    ));
    assert_eq!(fs::read(&scratch).expect("replacement remains"), b"replaced");
    assert_eq!(fs::read(&held).expect("validated scratch remains"), SCRATCH_BYTES);
}

#[test]
fn guest_kernel_supports_the_agent_cli_sandbox() {
    let image = include_str!("../../../../nix/agent-guest-image.nix");
    let lines: Vec<&str> = image.lines().map(str::trim).collect();
    let required = [
        "CONFIG_USER_NS=y",
        "CONFIG_PID_NS=y",
        "CONFIG_UTS_NS=y",
        "CONFIG_NET_NS=y",
        "CONFIG_SYSVIPC=y",
        "CONFIG_POSIX_MQUEUE=y",
        "CONFIG_IPC_NS=y",
        "CONFIG_SECCOMP=y",
        "CONFIG_SECCOMP_FILTER=y",
    ];
    assert_eq!(required.len(), 9);
    for option in required {
        assert!(lines.contains(&option), "{option}");
    }
}

#[test]
fn preview_recovery_requires_proven_exit_before_removing_share() {
    let root = tempfile::tempdir().expect("scratch root");
    let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let scratch_root_path = root.path().join("scratch");
    std::fs::create_dir(&scratch_root_path).expect("scratch directory");
    std::fs::set_permissions(&scratch_root_path, std::fs::Permissions::from_mode(0o700))
        .expect("scratch permissions");
    let scratch_root = ScratchRoot::new(scratch_root_path.clone()).expect("scratch root");
    let base_path = root.path().join("base.img");
    std::fs::write(&base_path, BASE_BYTES).expect("base image");
    std::fs::set_permissions(&base_path, std::fs::Permissions::from_mode(0o444))
        .expect("base permissions");
    let base = BaseImage::new(base_path, Sha256::digest(BASE_BYTES).into());
    let layer = ScratchLayer::create(
        &session_id,
        &scratch_root,
        &base,
        ScratchQuota::new(PREVIEW_TEST_SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch layer");
    let scratch_path = layer.scratch_path();
    let share_path = scratch_root_path.join(format!("gitvane-preview-{SESSION_ID}"));
    std::fs::create_dir(&share_path).expect("share");
    std::fs::set_permissions(&share_path, std::fs::Permissions::from_mode(0o700))
        .expect("share permissions");
    std::fs::write(share_path.join("index.html"), b"snapshot").expect("share file");
    let ownership = PreviewVmOwnership {
        session_id,
        share_path: share_path.clone(),
        scratch_path: scratch_path.clone(),
        liveness: GuestLiveness::Unknown,
        launched: true,
    };
    drop(layer);
    #[cfg(target_os = "linux")]
    let ownership = {
        assert!(matches!(
            recover_preview_vm(&ownership),
            Err(Error::MicroVmTeardown { ref residue, .. })
                if residue.iter().any(|item| item.kind == shared_errors::microvm::ResidueKind::VmProcess)
        ));
        assert!(share_path.exists());
        assert!(scratch_path.exists());
        PreviewVmOwnership { launched: false, ..ownership }
    };
    recover_preview_vm(&ownership).expect("recover share");
    assert!(!share_path.exists());
    assert!(!scratch_path.exists());
}

#[test]
fn preview_recovery_refuses_an_unowned_share_path() {
    let root = tempfile::tempdir().expect("scratch root");
    let unrelated = tempfile::tempdir().expect("unrelated directory");
    let sentinel = unrelated.path().join("keep");
    std::fs::write(&sentinel, b"keep").expect("sentinel");
    let ownership = PreviewVmOwnership {
        session_id: MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id"),
        share_path: unrelated.path().to_path_buf(),
        scratch_path: root.path().join(SESSION_ID).join("scratch.raw"),
        liveness: GuestLiveness::Unknown,
        launched: true,
    };
    assert!(recover_preview_vm(&ownership).is_err());
    assert_eq!(std::fs::read(&sentinel).expect("sentinel remains"), b"keep");
}

#[test]
fn preview_recovery_refuses_a_replaced_share_symlink() {
    let root = tempfile::tempdir().expect("scratch root");
    let unrelated = tempfile::tempdir().expect("unrelated directory");
    let sentinel = unrelated.path().join("keep");
    std::fs::write(&sentinel, b"keep").expect("sentinel");
    let share_path = root.path().join(format!("gitvane-preview-{SESSION_ID}"));
    symlink(unrelated.path(), &share_path).expect("replacement symlink");
    let ownership = PreviewVmOwnership {
        session_id: MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id"),
        share_path,
        scratch_path: root.path().join(SESSION_ID).join("scratch.raw"),
        liveness: GuestLiveness::Unknown,
        launched: true,
    };
    assert!(recover_preview_vm(&ownership).is_err());
    assert_eq!(std::fs::read(&sentinel).expect("sentinel remains"), b"keep");
}

fn refusal(error: Error, stage: MicroVmStage, reason: MicroVmRefusal) {
    assert!(
        matches!(error, Error::MicroVmRefused { stage: found_stage, reason: found_reason } if found_stage == stage && found_reason == reason)
    );
}

#[test]
fn device_plan_has_one_vsock_no_network_and_correct_disk_access() {
    let limits = PreviewGuestLimits {
        vcpus: MAX_VCPUS,
        memory_bytes: MAX_MEMORY_BYTES,
        disk_bytes: MAX_SCRATCH_BYTES,
        max_processes: u32::from(MAX_PROCESS_CAP),
    };
    let (resources, cap) = preview_resources(limits).expect("mapped limits");
    assert_eq!(resources.vcpus, limits.vcpus);
    assert_eq!(resources.memory_bytes, limits.memory_bytes);
    assert_eq!(resources.scratch_bytes, limits.disk_bytes);
    assert_eq!(cap, MAX_PROCESS_CAP);
    assert_refused!(
        preview_resources(PreviewGuestLimits { max_processes: 0, ..limits }),
        Preflight,
        InvalidGuestProtocol
    );
    assert_refused!(
        preview_resources(PreviewGuestLimits {
            max_processes: u32::from(MAX_PROCESS_CAP) + 1,
            ..limits
        }),
        Preflight,
        InvalidGuestProtocol
    );
    let (_root, spec) = fixture();
    let plan = DevicePlan::from_spec(&spec).expect("plan");
    let devices = plan.devices();
    assert!(!devices.is_empty());
    assert_eq!(devices.iter().filter(|device| matches!(device, Device::Vsock { .. })).count(), 1);
    assert_eq!(devices.iter().filter(|device| matches!(device, Device::Share { .. })).count(), 1);
    assert_eq!(
        devices
            .iter()
            .filter(|device| matches!(device, Device::BaseDisk { read_only: true, .. }))
            .count(),
        1
    );
    assert_eq!(
        devices
            .iter()
            .filter(|device| matches!(device, Device::ScratchDisk { read_only: false, .. }))
            .count(),
        1
    );
    assert_eq!(devices.iter().filter(|device| matches!(device, Device::Kernel { .. })).count(), 1);
    assert_eq!(devices.iter().filter(|device| matches!(device, Device::Console)).count(), 1);
    let known_device_count = devices
        .iter()
        .filter(|device| {
            matches!(
                device,
                Device::Kernel { .. }
                    | Device::BaseDisk { .. }
                    | Device::ScratchDisk { .. }
                    | Device::Share { .. }
                    | Device::Vsock { .. }
                    | Device::Console
            )
        })
        .count();
    let network_device_count = devices.len() - known_device_count;
    assert_eq!(network_device_count, 0);
    assert_eq!(devices.len(), 6);
}

#[test]
fn held_share_descriptor_rejects_replacement_root() {
    let (root, spec) = fixture();
    let share = root.path().join("share");
    let held = fs::File::open(&share).expect("held share");
    let identity = held.metadata().expect("held identity");
    let moved = root.path().join("moved-share");
    fs::rename(&share, &moved).expect("move share");
    fs::create_dir(&share).expect("replacement share");
    refusal(
        DevicePlan::from_spec_with_share(&spec, &held).err().expect("replacement refused"),
        MicroVmStage::Mount,
        MicroVmRefusal::ShareMountMismatch,
    );
    fs::remove_dir(&share).expect("remove replacement");
    fs::rename(&moved, &share).expect("restore share");
    let plan = DevicePlan::from_spec_with_share(&spec, &held).expect("held share accepted");
    let selected = plan.share_file().metadata().expect("selected identity");
    assert_eq!((selected.dev(), selected.ino()), (identity.dev(), identity.ino()));
}

#[test]
fn digest_mismatch_and_symlinked_artifacts_are_refused() {
    let (root, _spec) = fixture();
    let wrong_digest = configured_spec(&root, SCRATCH_BYTES.len() as u64, |artifacts, _| {
        artifacts.kernel_sha256 = [0; 32];
    });
    refusal(
        DevicePlan::from_spec(&wrong_digest).err().expect("digest"),
        MicroVmStage::Artifact,
        MicroVmRefusal::InvalidGuestDigest,
    );
    let targets = ["kernel", "base", "scratch"];
    let mut tested = 0;
    for target in targets {
        tested += 1;
        let link = root.path().join(format!("{target}-link"));
        std::os::unix::fs::symlink(root.path().join(target), &link).expect("symlink");
        let changed =
            configured_spec(&root, SCRATCH_BYTES.len() as u64, |artifacts, _| match target {
                "kernel" => artifacts.kernel = link,
                "base" => artifacts.base_disk = link,
                "scratch" => artifacts.scratch_disk = link,
                _ => panic!("unknown artifact: {target}"),
            });
        assert!(DevicePlan::from_spec(&changed).is_err());
    }
    assert!(tested >= 1);
    let share_link = root.path().join("share-link");
    std::os::unix::fs::symlink(root.path().join("share"), &share_link).expect("share symlink");
    let changed = configured_spec(&root, SCRATCH_BYTES.len() as u64, |_, share| {
        *share = share_link;
    });
    refusal(
        DevicePlan::from_spec(&changed).err().expect("share symlink"),
        MicroVmStage::Mount,
        MicroVmRefusal::UnsafeWorktree,
    );
    let parent_link = root.path().join("parent-link");
    std::os::unix::fs::symlink(root.path(), &parent_link).expect("parent symlink");
    let changed = configured_spec(&root, SCRATCH_BYTES.len() as u64, |_, share| {
        *share = parent_link.join("share");
    });
    let plan = DevicePlan::from_spec(&changed).expect("resolved ancestor");
    let canonical = root.path().join("share").canonicalize().expect("canonical share");
    assert!(plan.devices().iter().any(
        |device| matches!(device, Device::Share { host_path, .. } if host_path == &canonical)
    ));
}

struct PreviewProxyDriver {
    seen: Arc<Mutex<Vec<(u32, u16, String)>>>,
    status: u16,
    response_bytes: usize,
    body_delay: Duration,
    idle_response: bool,
}

impl BackendDriver for PreviewProxyDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: 0 }) })
    }

    fn connect_vsock(&self, port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        let (host, mut guest) =
            std::os::unix::net::UnixStream::pair().map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })?;
        let seen = Arc::clone(&self.seen);
        let status = self.status;
        let response_bytes = self.response_bytes;
        let body_delay = self.body_delay;
        let idle_response = self.idle_response;
        std::thread::spawn(move || {
            let mut declared = [0; 2];
            guest.read_exact(&mut declared).expect("declared guest port");
            let mut request = Vec::new();
            loop {
                let mut byte = [0_u8];
                guest.read_exact(&mut byte).expect("request");
                request.push(byte[0]);
                assert!(request.len() <= PREVIEW_TEST_REQUEST_HEAD_BYTES);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let route = String::from_utf8(request).expect("request head");
            seen.lock().expect("observations").push((port, u16::from_be_bytes(declared), route));
            if status == PREVIEW_TEST_OVERSIZED_HEAD_STATUS {
                guest.write_all(b"HTTP/1.1 200 OK\r\nX-Oversized: ").expect("response head");
                guest
                    .write_all(&vec![b'x'; PREVIEW_TEST_OVERSIZED_HEAD_BYTES])
                    .expect("oversized response head");
                guest.write_all(b"\r\n\r\n").expect("response head end");
                return;
            }
            if status == PREVIEW_TEST_EARLY_HINTS_STATUS {
                guest.write_all(b"HTTP/1.1 103 Early Hints\r\nLink: <https://external.invalid>; rel=preload\r\n\r\n")
                    .expect("early hints");
                return;
            }
            if status == PREVIEW_TEST_INTERIM_STATUS {
                guest.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").expect("interim response");
            }
            let final_status = if status == PREVIEW_TEST_INTERIM_STATUS { 200 } else { status };
            write!(guest, "HTTP/1.1 {final_status} Test\r\nSet-Cookie: sid=guest; Path=/\r\nCache-Control: max-age=60, immutable\r\nClear-Site-Data: \"cookies\"\r\nContent-Security-Policy: default-src 'none'\r\nContent-Length: {response_bytes}\r\n\r\n").expect("response");
            if idle_response {
                let mut byte = [0; 1];
                while guest.read(&mut byte).is_ok_and(|read| read > 0) {}
                return;
            }
            std::thread::sleep(body_delay);
            let chunk = [b'x'; PREVIEW_TEST_WRITE_CHUNK];
            let mut remaining = response_bytes;
            while remaining > 0 {
                let count = remaining.min(chunk.len());
                if guest.write_all(&chunk[..count]).is_err() {
                    break;
                }
                remaining -= count;
            }
        });
        Ok(Box::new(host))
    }
}

fn preview_guest_head(guest: &mut std::os::unix::net::UnixStream) -> String {
    let mut declared = [0; 2];
    guest.read_exact(&mut declared).expect("declared guest port");
    let mut request = Vec::new();
    loop {
        let mut byte = [0];
        guest.read_exact(&mut byte).expect("request head byte");
        request.push(byte[0]);
        assert!(request.len() <= PREVIEW_TEST_REQUEST_HEAD_BYTES);
        if request.ends_with(b"\r\n\r\n") {
            return String::from_utf8(request).expect("request head");
        }
    }
}

struct PreviewChunkedDriver {
    body: Arc<Mutex<Vec<u8>>>,
}

impl BackendDriver for PreviewChunkedDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: 0 }) })
    }

    fn connect_vsock(&self, _port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        let (host, mut guest) = std::os::unix::net::UnixStream::pair().expect("guest pair");
        let body = Arc::clone(&self.body);
        std::thread::spawn(move || {
            let head = preview_guest_head(&mut guest);
            if head.starts_with("POST /chunked ") {
                let mut received = vec![0; PREVIEW_TEST_CHUNKED_BODY.len()];
                guest.read_exact(&mut received).expect("chunked body");
                *body.lock().expect("body") = received;
            }
            guest
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .expect("guest response");
        });
        Ok(Box::new(host))
    }
}

struct PreviewActivityDriver {
    active_guest: Arc<Mutex<Option<std::os::unix::net::UnixStream>>>,
    idle_closed: Arc<AtomicUsize>,
}

struct PreviewUnavailableDriver {
    attempts: Arc<AtomicUsize>,
}

impl BackendDriver for PreviewUnavailableDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: 0 }) })
    }

    fn connect_vsock(&self, _port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        self.attempts.fetch_add(1, Ordering::AcqRel);
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    }
}

impl BackendDriver for PreviewActivityDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: 0 }) })
    }

    fn connect_vsock(&self, _port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        let (host, mut guest) = std::os::unix::net::UnixStream::pair().expect("guest pair");
        let active_guest = Arc::clone(&self.active_guest);
        let idle_closed = Arc::clone(&self.idle_closed);
        std::thread::spawn(move || {
            let head = preview_guest_head(&mut guest);
            if head.starts_with("GET /active ") {
                *active_guest.lock().expect("active guest") =
                    Some(guest.try_clone().expect("active guest clone"));
                guest
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                    .expect("active response head");
            } else if head.starts_with("GET /idle ") {
                guest
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                    .expect("idle response head");
                let mut byte = [0];
                while guest.read(&mut byte).is_ok_and(|read| read > 0) {}
                idle_closed.fetch_add(1, Ordering::AcqRel);
            } else {
                guest
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .expect("fresh response");
            }
        });
        Ok(Box::new(host))
    }
}

fn preview_address(forwarder: &PreviewForwarder) -> SocketAddr {
    forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address")
}

fn preview_authorize(forwarder: &PreviewForwarder) -> (SocketAddr, String) {
    let address = preview_address(forwarder);
    let bootstrap = forwarder.bootstrap_url().expect("bootstrap URL");
    let endpoint = forwarder.endpoint();
    let route = bootstrap.strip_prefix(&endpoint).expect("bootstrap route");
    (address, preview_cookie(&preview_request(address, route, "")))
}

fn preview_backend(
    seen: Arc<Mutex<Vec<(u32, u16, String)>>>,
    status: u16,
    response_bytes: usize,
    body_delay: Duration,
    idle_response: bool,
) -> Arc<BackendHandle> {
    Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen,
        status,
        response_bytes,
        body_delay,
        idle_response,
    })))
}

fn preview_request(address: SocketAddr, route: &str, headers: &str) -> Vec<u8> {
    let mut client = TcpStream::connect(address).expect("connect preview");
    write!(client, "GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\n{headers}\r\n")
        .expect("write preview request");
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("read preview response");
    response
}

fn preview_named_request(address: SocketAddr, route: &str, host: &str) -> Vec<u8> {
    let mut client = TcpStream::connect(address).expect("connect preview");
    write!(client, "GET {route} HTTP/1.1\r\nHost: {host}\r\n\r\n").expect("write preview request");
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("read preview response");
    response
}

fn preview_cookie(response: &[u8]) -> String {
    let response = String::from_utf8(response.to_vec()).expect("bootstrap response");
    assert!(response.contains("HttpOnly; SameSite=Strict; Path=/"));
    assert!(response.contains("Location: /\r\n"));
    let cookies: Vec<_> =
        response.lines().filter_map(|line| line.strip_prefix("Set-Cookie: ")).collect();
    assert_eq!(cookies.len(), 1);
    let cookie = cookies[0].split(';').next().expect("capability cookie");
    assert!(cookie.starts_with("__gitvane_preview_capability_"));
    format!("Cookie: {cookie}\r\n")
}

fn preview_open_stream(address: SocketAddr, cookie: &str, route: &str) -> (TcpStream, Vec<u8>) {
    let mut client = TcpStream::connect(address).expect("connect idle preview");
    client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("idle response timeout");
    write!(client, "GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
        .expect("write idle preview request");
    let response = preview_read_response_head(&mut client);
    (client, response)
}

fn preview_read_response_head(client: &mut TcpStream) -> Vec<u8> {
    let mut response = Vec::new();
    loop {
        let mut byte = [0; 1];
        client.read_exact(&mut byte).expect("idle response head");
        response.push(byte[0]);
        assert!(response.len() <= PREVIEW_TEST_RESPONSE_HEAD_BYTES);
        if response.ends_with(b"\r\n\r\n") {
            return response;
        }
    }
}

fn preview_open_idle_response(address: SocketAddr, cookie: &str) -> (TcpStream, Vec<u8>) {
    preview_open_stream(address, cookie, "/idle")
}

#[test]
fn preview_forwarding_binds_loopback_routes_declared_port_and_tears_down() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(Arc::clone(&seen), 200, 0, Duration::ZERO, false);
    let mut forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let endpoint = forwarder.endpoint();
    let address: SocketAddr =
        endpoint.strip_prefix("http://").expect("scheme").parse().expect("address");
    assert_eq!(address.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_ne!(address.port(), 0);
    forwarder.probe_once("/ready").expect("host probe");
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].0, PREVIEW_PORT);
    assert_eq!(observed[0].1, 3000);
    assert!(observed[0].2.starts_with("GET /ready HTTP/1.1"));
    drop(observed);
    let unauthorized = preview_request(address, "/private", "");
    assert!(unauthorized.starts_with(b"HTTP/1.1 403"));
    assert_eq!(seen.lock().expect("observations").len(), 1);
    let bootstrap = forwarder.bootstrap_url().expect("bootstrap URL");
    let route = bootstrap.strip_prefix(&endpoint).expect("bootstrap route");
    let bootstrap_response = preview_request(address, route, "");
    assert!(bootstrap_response.starts_with(b"HTTP/1.1 302"));
    let cookie = preview_cookie(&bootstrap_response);
    assert!(preview_request(address, route, "").starts_with(b"HTTP/1.1 403"));
    assert!(
        preview_request(address, "/private", "Cookie: __gitvane_preview_capability=wrong\r\n")
            .starts_with(b"HTTP/1.1 403")
    );
    assert!(preview_request(address, "/private", "Bad Header\r\n").starts_with(b"HTTP/1.1 403"));
    let response = preview_request(address, "/app", &cookie);
    let response = String::from_utf8(response).expect("forwarded response");
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(!response.contains("Content-Security-Policy: default-src 'none'"));
    assert_eq!(response.matches("Content-Security-Policy:").count(), 1);
    assert!(response.contains(&format!("connect-src 'self' {endpoint} ws://{address}")));
    assert!(response.contains("form-action 'self'"));
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 2);
    assert!(observed[1].2.starts_with("GET /app HTTP/1.1"));
    assert!(!observed[1].2.contains("__gitvane_preview_capability"));
    drop(observed);
    let next_bootstrap = forwarder.bootstrap_url().expect("next bootstrap URL");
    assert_ne!(bootstrap, next_bootstrap);
    assert!(preview_request(address, route, "").starts_with(b"HTTP/1.1 403"));
    let next_route = next_bootstrap.strip_prefix(&endpoint).expect("next bootstrap route");
    let next_response = preview_request(address, next_route, "");
    assert!(next_response.starts_with(b"HTTP/1.1 302"));
    assert_eq!(preview_cookie(&next_response), cookie);
    forwarder.stop().expect("stop forwarder");
    assert!(!forwarder.is_available());
    assert!(TcpStream::connect(address).is_err());
}

#[test]
fn two_previews_in_one_browser_keep_their_own_cookie() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let start = || {
        let backend = preview_backend(Arc::clone(&seen), 200, 0, Duration::ZERO, false);
        PreviewForwarder::start(backend, 3000).expect("forwarder")
    };
    let [first, second] = [start(), start()];
    let (first_address, first_cookie) = preview_authorize(&first);
    let (second_address, second_cookie) = preview_authorize(&second);
    let name = |cookie: &str| cookie.split('=').next().expect("name").to_owned();
    assert_ne!(name(&first_cookie), name(&second_cookie));
    let both = format!("{}; {}", first_cookie.trim_end(), &second_cookie["Cookie: ".len()..]);
    for address in [first_address, second_address] {
        assert!(preview_request(address, "/app", &both).starts_with(b"HTTP/1.1 200"));
    }
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 2);
    assert!(observed.iter().all(|entry| !entry.2.contains("__gitvane_preview_capability")));
}

#[test]
fn preview_services_answer_on_their_own_ports_to_this_preview_only() {
    let free = || {
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .expect("free port")
            .port()
    };
    let (frontend, service) = (free(), free());
    let ports = [PreviewServicePort { service: "api".to_owned(), port: service }];
    let held = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, service)).expect("other program");
    assert!(matches!(
        PreviewExposure::expected(frontend, &ports),
        Err(Error::PreviewPortUnavailable { port, service: name })
            if port == service && name == "api"
    ));
    drop(held);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(Arc::clone(&seen), 200, 0, Duration::ZERO, false);
    let forwarders = PreviewExposure::expected(frontend, &ports)
        .expect("exposure")
        .serve(&backend, frontend)
        .expect("forwarders");
    let origin = format!("http://localhost:{frontend}");
    assert_eq!(forwarders.frontend.endpoint(), origin);
    let bootstrap = forwarders.frontend.bootstrap_url().expect("bootstrap URL");
    let route = bootstrap.strip_prefix(&origin).expect("bootstrap route");
    let ipv4 = SocketAddr::from((Ipv4Addr::LOCALHOST, frontend));
    let cookie = preview_cookie(&preview_request(ipv4, route, ""));
    for loopback in [IpAddr::from(Ipv4Addr::LOCALHOST), IpAddr::from(Ipv6Addr::LOCALHOST)] {
        let address = SocketAddr::new(loopback, frontend);
        let answered = preview_request(address, "/data", &format!("Cookie: {cookie}\r\n"));
        assert!(answered.starts_with(b"HTTP/1.1 200"));
    }
    let numeric = preview_named_request(
        SocketAddr::from((Ipv4Addr::LOCALHOST, frontend)),
        "/callback?code=1",
        &format!("127.0.0.1:{frontend}"),
    );
    assert!(numeric.starts_with(b"HTTP/1.1 307"));
    let location = format!("Location: {origin}/callback?code=1\r\n");
    assert!(String::from_utf8_lossy(&numeric).contains(&location));
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, service));
    let own = preview_request(address, "/data", &format!("Origin: {origin}\r\n"));
    assert!(own.starts_with(b"HTTP/1.1 200"));
    let other = preview_request(address, "/data", "Origin: http://localhost:1\r\n");
    assert!(other.starts_with(b"HTTP/1.1 403"));
    assert!(preview_request(address, "/data", "").starts_with(b"HTTP/1.1 403"));
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 3);
    assert_eq!(observed[0].1, frontend);
    assert_eq!(observed[2].1, service);
}

#[test]
fn preview_forwarding_rejects_invalid_port_and_guest_readiness_claim() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(Arc::clone(&seen), 503, 0, Duration::ZERO, false);
    assert!(PreviewForwarder::start(Arc::clone(&backend), 0).is_err());
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    assert!(forwarder.probe_once("/ready").is_err());
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].1, 3000);
    drop(observed);
    preview_forwarding_keeps_idle_response_open_after_head();
    preview_forwarding_refuses_malformed_guest_status_head();
    preview_forwarding_handles_interim_heads();
    preview_forwarding_finishes_chunked_request_without_client_eof();
    preview_forwarding_relays_delayed_body_after_client_write_half_close();
    preview_forwarding_rejects_unsupported_request_framing();
    preview_forwarding_relays_body_of_a_guest_that_already_closed();
    preview_forwarding_keeps_every_byte_for_a_late_client();
}

#[test]
fn preview_forwarding_releases_idle_stream_slots_and_stops_promptly() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(Arc::clone(&seen), 200, 0, Duration::ZERO, true);
    let mut forwarder = PreviewForwarder::start(backend, 3000).expect("idle forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let mut clients = Vec::with_capacity(PREVIEW_TEST_MAX_CONNECTIONS);
    for _ in 0..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        clients.push(client);
    }
    let observed_population = seen
        .lock()
        .expect("observations")
        .iter()
        .filter(|entry| entry.2.starts_with("GET /idle HTTP/1.1"))
        .count();
    assert!(observed_population > 0);
    assert_eq!(clients.len(), observed_population);
    assert!(preview_request(address, "/unauthorized", "").starts_with(b"HTTP/1.1 403"));
    let mut byte = [0];
    clients[0].set_nonblocking(true).expect("oldest client nonblocking");
    assert!(matches!(
        clients[0].peek(&mut byte),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
    clients[0].set_nonblocking(false).expect("oldest client blocking");
    let (replacement, response) = preview_open_idle_response(address, &cookie);
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert_eq!(clients[0].read(&mut byte).expect("oldest idle client closed"), 0);
    drop(replacement);
    clients.clear();
    let deadline = std::time::Instant::now() + PREVIEW_TEST_STOP_TIMEOUT;
    let mut served = false;
    while !served && std::time::Instant::now() < deadline {
        let (client, response) = preview_open_idle_response(address, &cookie);
        if response.starts_with(b"HTTP/1.1 200") {
            served = true;
            drop(client);
        } else {
            assert!(response.starts_with(b"HTTP/1.1 502"));
            drop(client);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(served);
    forwarder.stop().expect("stop first forwarder");

    let backend = preview_backend(seen, 200, 0, Duration::ZERO, true);
    let mut forwarder = PreviewForwarder::start(backend, 3000).expect("stop forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let (client, response) = preview_open_idle_response(address, &cookie);
    assert!(response.starts_with(b"HTTP/1.1 200"));
    let started = std::time::Instant::now();
    forwarder.stop().expect("stop with idle response");
    assert!(started.elapsed() < PREVIEW_TEST_STOP_TIMEOUT);
    drop(client);
    preview_forwarding_keeps_active_stream_when_evicting_idle_slot();
}

fn preview_forwarding_finishes_chunked_request_without_client_eof() {
    let body = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewChunkedDriver {
        body: Arc::clone(&body),
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let mut client = TcpStream::connect(address).expect("chunked client");
    client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("chunked response timeout");
    write!(
        client,
        "POST /chunked HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}Transfer-Encoding: chunked\r\n\r\n"
    )
    .expect("chunked request head");
    client.write_all(PREVIEW_TEST_CHUNKED_BODY).expect("chunked request body");
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("response without client EOF");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert!(response.ends_with(b"\r\n\r\nok"));
    let received = body.lock().expect("forwarded body");
    assert!(!received.is_empty());
    assert_eq!(&*received, PREVIEW_TEST_CHUNKED_BODY);
    drop(received);
    assert!(preview_request(address, "/after", &cookie).starts_with(b"HTTP/1.1 200"));
}

fn preview_forwarding_keeps_active_stream_when_evicting_idle_slot() {
    let active_guest = Arc::new(Mutex::new(None));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewActivityDriver {
        active_guest: Arc::clone(&active_guest),
        idle_closed: Arc::new(AtomicUsize::new(0)),
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let (mut active, response) = preview_open_stream(address, &cookie, "/active");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    let mut idle = Vec::new();
    for _ in 1..PREVIEW_TEST_MAX_CONNECTIONS {
        let (client, response) = preview_open_idle_response(address, &cookie);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        idle.push(client);
    }
    assert_eq!(idle.len() + 1, PREVIEW_TEST_MAX_CONNECTIONS);
    active_guest
        .lock()
        .expect("active guest")
        .as_mut()
        .expect("active guest ready")
        .write_all(b"x")
        .expect("active event");
    let mut byte = [0];
    active.read_exact(&mut byte).expect("active event received");
    assert_eq!(byte, *b"x");
    assert!(preview_request(address, "/fresh", &cookie).starts_with(b"HTTP/1.1 200"));
    assert_eq!(idle[0].read(&mut byte).expect("oldest idle stream closed"), 0);
    active_guest
        .lock()
        .expect("active guest")
        .as_mut()
        .expect("active guest retained")
        .write_all(b"y")
        .expect("second active event");
    active.read_exact(&mut byte).expect("second active event received");
    assert_eq!(byte, *b"y");
}

fn preview_forwarding_keeps_idle_response_open_after_head() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend =
        preview_backend(seen, 200, PREVIEW_TEST_EXCESS_BYTES, Duration::from_secs(6), false);
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let response = preview_request(address, "/events", &cookie);
    assert_eq!(response.iter().filter(|byte| **byte == b'x').count(), PREVIEW_TEST_EXCESS_BYTES);
}

fn preview_forwarding_relays_delayed_body_after_client_write_half_close() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(
        seen,
        PREVIEW_TEST_OK_STATUS,
        PREVIEW_TEST_EXCESS_BYTES,
        PREVIEW_TEST_DELAYED_BODY,
        false,
    );
    let forwarder = PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let mut client = TcpStream::connect(address).expect("half-closed client");
    client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("response timeout");
    write!(client, "GET /delayed HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{cookie}\r\n")
        .expect("write request");
    client.shutdown(Shutdown::Write).expect("half-close request");
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("delayed response");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert!(response.len() > PREVIEW_TEST_EXCESS_BYTES);
    assert_eq!(response.iter().filter(|byte| **byte == b'x').count(), PREVIEW_TEST_EXCESS_BYTES);
}

fn preview_forwarding_relays_body_of_a_guest_that_already_closed() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(
        seen,
        PREVIEW_TEST_OK_STATUS,
        PREVIEW_TEST_EXCESS_BYTES,
        Duration::ZERO,
        false,
    );
    let forwarder = PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let headers = format!("Connection: close\r\n{cookie}");
    let response = preview_request(address, "/closed", &headers);
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert_eq!(response.iter().filter(|byte| **byte == b'x').count(), PREVIEW_TEST_EXCESS_BYTES);
}

fn preview_forwarding_keeps_every_byte_for_a_late_client() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(
        seen,
        PREVIEW_TEST_OK_STATUS,
        PREVIEW_TEST_LARGE_BYTES,
        Duration::ZERO,
        false,
    );
    let forwarder = PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let mut client = TcpStream::connect(address).expect("late client");
    client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("response timeout");
    std::thread::sleep(PREVIEW_TEST_DELAYED_BODY);
    write!(client, "GET /large HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}\r\n")
        .expect("write request");
    std::thread::sleep(PREVIEW_TEST_DELAYED_BODY);
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("large response");
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert_eq!(response.iter().filter(|byte| **byte == b'x').count(), PREVIEW_TEST_LARGE_BYTES);
}

fn preview_forwarding_rejects_unsupported_request_framing() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewUnavailableDriver {
        attempts: Arc::clone(&attempts),
    })));
    let forwarder = PreviewForwarder::start(backend, PREVIEW_TEST_GUEST_PORT).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let cases = [
        "Content-Length: 1\r\nTransfer-Encoding: chunked\r\n",
        "Transfer-Encoding: gzip\r\n",
        "Content-Length: 1\r\nContent-Length: 2\r\n",
    ];
    let responses: Vec<_> = cases
        .iter()
        .map(|framing| {
            let mut client = TcpStream::connect(address).expect("framing client");
            client.set_read_timeout(Some(PREVIEW_TEST_STOP_TIMEOUT)).expect("framing timeout");
            write!(client, "GET /framing HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie}{framing}\r\n")
                .expect("framing request");
            client.shutdown(Shutdown::Write).expect("framing request complete");
            let mut response = Vec::new();
            client.read_to_end(&mut response).expect("framing response");
            response
        })
        .collect();
    assert_eq!(responses.len(), cases.len());
    assert!(!responses.is_empty());
    assert!(responses.iter().all(|response| response.starts_with(b"HTTP/1.1 400")));
    assert_eq!(attempts.load(Ordering::Acquire), 0);
}

fn preview_forwarding_refuses_malformed_guest_status_head() {
    for status in [0, PREVIEW_TEST_OVERSIZED_HEAD_STATUS, PREVIEW_TEST_EARLY_HINTS_STATUS] {
        assert_bad_gateway_response(status);
    }
}

fn preview_forwarding_handles_interim_heads() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(seen, PREVIEW_TEST_INTERIM_STATUS, 0, Duration::ZERO, false);
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let response =
        String::from_utf8(preview_request(address, "/interim", &cookie)).expect("interim response");
    assert!(response.starts_with("HTTP/1.1 100"));
    assert!(response.contains("HTTP/1.1 200"));
    assert_eq!(response.matches("Content-Security-Policy:").count(), 2);
    assert!(!response.contains("Content-Security-Policy: default-src 'none'"));
}

fn assert_bad_gateway_response(status: u16) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(seen, status, 0, Duration::ZERO, false);
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    assert!(preview_request(address, "/invalid", &cookie).starts_with(b"HTTP/1.1 502"));
}

#[test]
fn a_preview_leaves_nothing_in_the_browser_that_outlives_it() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(Arc::clone(&seen), 200, 0, Duration::ZERO, false);
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let worker = format!("{cookie}Service-Worker: script\r\n");
    assert!(preview_request(address, "/sw.js", &worker).starts_with(b"HTTP/1.1 403"));
    assert!(seen.lock().expect("observations").is_empty());
    let answer = String::from_utf8(preview_request(address, "/", &cookie)).expect("response");
    assert_eq!(answer.matches("Cache-Control:").count(), 1);
    assert!(answer.contains("Cache-Control: no-store\r\n"));
    assert!(!answer.contains("Clear-Site-Data"));
}

#[test]
fn the_guest_sees_only_the_cookies_it_has_set() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = preview_backend(Arc::clone(&seen), 200, 0, Duration::ZERO, false);
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let (address, cookie) = preview_authorize(&forwarder);
    let capability = cookie.trim_end();
    let sent = format!("{capability}; sid=guest; sid=other; session=foreign; bare\r\n");
    for _ in 0..2 {
        assert!(preview_request(address, "/", &sent).starts_with(b"HTTP/1.1 200"));
    }
    let seen = seen.lock().expect("observations");
    assert_eq!(seen.len(), 2);
    assert!(!seen[0].2.contains("Cookie:"));
    assert!(seen[1].2.contains("Cookie: sid=guest\r\n"));
}

#[test]
fn build_and_preview_output_cannot_pass_for_a_line_of_the_host() {
    let mut guest = GuestOutput::default();
    let shown = [b"gitva".as_slice(), b"ne: ready\n"].map(|bytes| guest.marked(bytes)).concat();
    assert_eq!(shown, b"gitvane (preview output): ready\n");
}
