use std::{
    io::{Cursor, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream},
    sync::{Arc, Mutex},
    time::Duration,
};

use agents::microvm::backend::{
    BackendDriver, BackendHandle, BackendSpec, Device, DevicePlan, EGRESS_PORT, GuestArtifacts,
    GuestExitFuture, GuestResources, MAX_MEMORY_BYTES, MAX_SCRATCH_BYTES, MAX_VCPUS,
    MIN_MEMORY_BYTES, MIN_VCPUS, PREVIEW_PORT, RELAY_PORT, VmStream,
};
use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::microvm::preview::{
    PreviewForwarder, PreviewVmOwnership, preview_resources, recover_preview_vm,
};
use agents::microvm::task_protocol::MAX_PROCESS_CAP;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use shared_types::microvm::{GuestArchitecture, GuestExit};
use shared_types::preview::PreviewGuestLimits;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use tempfile::TempDir;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const KERNEL_BYTES: &[u8] = b"kernel image";
const BASE_BYTES: &[u8] = b"base";
const SCRATCH_BYTES: &[u8] = b"scratch";
const PREVIEW_TEST_SCRATCH_BYTES: u64 = 4096;
const PREVIEW_TEST_TRANSFER_LIMIT: usize = 8 * 1024 * 1024;
const PREVIEW_TEST_EXCESS_BYTES: usize = 1024;
const PREVIEW_TEST_WRITE_CHUNK: usize = 16 * 1024;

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
    let digest: [u8; 32] = Sha256::digest(KERNEL_BYTES).into();
    let spec = BackendSpec::new(
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        arch(),
        GuestArtifacts {
            kernel,
            kernel_sha256: digest,
            base_disk: base,
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            scratch_disk: scratch,
        },
        share,
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    )
    .expect("spec");
    (root, spec)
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

#[test]
fn preview_recovery_removes_recorded_share_after_vm_exit() {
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
        process_identity: None,
        launched: true,
    };
    drop(layer);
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
        process_identity: None,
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
        process_identity: None,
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
    assert!(matches!(
        preview_resources(PreviewGuestLimits { max_processes: 0, ..limits }),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
    assert!(matches!(
        preview_resources(PreviewGuestLimits {
            max_processes: u32::from(MAX_PROCESS_CAP) + 1,
            ..limits
        }),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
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
fn wrong_architecture_is_refused() {
    let (root, spec) = fixture();
    let wrong = match arch() {
        GuestArchitecture::Aarch64 => GuestArchitecture::X86_64,
        GuestArchitecture::X86_64 => GuestArchitecture::Aarch64,
    };
    let kernel = root.path().join("kernel");
    let digest: [u8; 32] = Sha256::digest(KERNEL_BYTES).into();
    let changed = BackendSpec::new(
        spec.session_id().clone(),
        wrong,
        GuestArtifacts {
            kernel,
            kernel_sha256: digest,
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            scratch_disk: root.path().join("scratch"),
        },
        root.path().join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    )
    .expect("spec");
    refusal(
        DevicePlan::from_spec(&changed).err().expect("wrong arch"),
        MicroVmStage::Preflight,
        MicroVmRefusal::WrongArchitecture,
    );
}

#[test]
fn digest_mismatch_and_symlinked_artifacts_are_refused() {
    let (root, spec) = fixture();
    let wrong_digest = BackendSpec::new(
        spec.session_id().clone(),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: [0; 32],
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            scratch_disk: root.path().join("scratch"),
        },
        root.path().join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    )
    .expect("spec");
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
        let changed = BackendSpec::new(
            spec.session_id().clone(),
            arch(),
            GuestArtifacts {
                kernel: if target == "kernel" { link.clone() } else { root.path().join("kernel") },
                kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
                base_disk: if target == "base" { link.clone() } else { root.path().join("base") },
                base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
                scratch_disk: if target == "scratch" { link } else { root.path().join("scratch") },
            },
            root.path().join("share"),
            GuestResources {
                vcpus: MIN_VCPUS,
                memory_bytes: MIN_MEMORY_BYTES,
                scratch_bytes: SCRATCH_BYTES.len() as u64,
            },
        )
        .expect("spec");
        assert!(DevicePlan::from_spec(&changed).is_err());
    }
    assert!(tested >= 1);
    let share_link = root.path().join("share-link");
    std::os::unix::fs::symlink(root.path().join("share"), &share_link).expect("share symlink");
    let changed = BackendSpec::new(
        spec.session_id().clone(),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            scratch_disk: root.path().join("scratch"),
        },
        share_link,
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    )
    .expect("spec");
    refusal(
        DevicePlan::from_spec(&changed).err().expect("share symlink"),
        MicroVmStage::Mount,
        MicroVmRefusal::UnsafeWorktree,
    );
    let parent_link = root.path().join("parent-link");
    std::os::unix::fs::symlink(root.path(), &parent_link).expect("parent symlink");
    let changed = BackendSpec::new(
        spec.session_id().clone(),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            scratch_disk: root.path().join("scratch"),
        },
        parent_link.join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES.len() as u64,
        },
    )
    .expect("spec");
    let plan = DevicePlan::from_spec(&changed).expect("resolved ancestor");
    let canonical = root.path().join("share").canonicalize().expect("canonical share");
    assert!(plan.devices().iter().any(
        |device| matches!(device, Device::Share { host_path, .. } if host_path == &canonical)
    ));
}

#[test]
fn missing_artifacts_and_share_are_typed_refusals() {
    let (root, spec) = fixture();
    let cases = [
        ("kernel", MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest),
        ("base", MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest),
        ("scratch", MicroVmStage::Mount, MicroVmRefusal::DiskLimit),
        ("share", MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree),
    ];
    let mut tested = 0;
    for (missing, stage, reason) in cases {
        let changed = BackendSpec::new(
            spec.session_id().clone(),
            arch(),
            GuestArtifacts {
                kernel: root.path().join(if missing == "kernel" { "missing" } else { "kernel" }),
                kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
                base_disk: root.path().join(if missing == "base" { "missing" } else { "base" }),
                base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
                scratch_disk: root.path().join(if missing == "scratch" {
                    "missing"
                } else {
                    "scratch"
                }),
            },
            root.path().join(if missing == "share" { "missing" } else { "share" }),
            GuestResources {
                vcpus: MIN_VCPUS,
                memory_bytes: MIN_MEMORY_BYTES,
                scratch_bytes: SCRATCH_BYTES.len() as u64,
            },
        )
        .expect("spec");
        refusal(DevicePlan::from_spec(&changed).err().expect("missing"), stage, reason);
        tested += 1;
    }
    assert!(tested >= 1);
}

#[test]
fn base_digest_and_scratch_size_are_checked() {
    let (root, spec) = fixture();
    std::fs::write(root.path().join("base"), b"tampered").expect("tamper base");
    refusal(
        DevicePlan::from_spec(&spec).err().expect("base digest"),
        MicroVmStage::Artifact,
        MicroVmRefusal::InvalidGuestDigest,
    );
    std::fs::write(root.path().join("base"), BASE_BYTES).expect("restore base");
    std::fs::write(root.path().join("scratch"), b"oversized scratch").expect("resize scratch");
    refusal(
        DevicePlan::from_spec(&spec).err().expect("scratch size"),
        MicroVmStage::Mount,
        MicroVmRefusal::DiskLimit,
    );
    let over_limit = BackendSpec::new(
        spec.session_id().clone(),
        arch(),
        GuestArtifacts {
            kernel: root.path().join("kernel"),
            kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
            base_disk: root.path().join("base"),
            base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
            scratch_disk: root.path().join("scratch"),
        },
        root.path().join("share"),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: MAX_SCRATCH_BYTES + 1,
        },
    );
    refusal(
        over_limit.err().expect("scratch bound"),
        MicroVmStage::Preflight,
        MicroVmRefusal::DiskLimit,
    );
}

#[test]
fn cpu_and_memory_bounds_are_refused() {
    let (root, spec) = fixture();
    let cases = [
        (MIN_VCPUS - 1, MIN_MEMORY_BYTES),
        (MAX_VCPUS + 1, MIN_MEMORY_BYTES),
        (MIN_VCPUS, MIN_MEMORY_BYTES - 1),
        (MIN_VCPUS, MAX_MEMORY_BYTES + 1),
    ];
    let mut tested = 0;
    for (vcpus, memory) in cases {
        tested += 1;
        let result = BackendSpec::new(
            spec.session_id().clone(),
            arch(),
            GuestArtifacts {
                kernel: root.path().join("kernel"),
                kernel_sha256: Sha256::digest(KERNEL_BYTES).into(),
                base_disk: root.path().join("base"),
                base_disk_sha256: Sha256::digest(BASE_BYTES).into(),
                scratch_disk: root.path().join("scratch"),
            },
            root.path().join("share"),
            GuestResources {
                vcpus,
                memory_bytes: memory,
                scratch_bytes: SCRATCH_BYTES.len() as u64,
            },
        );
        refusal(result.err().expect("bounds"), MicroVmStage::Preflight, MicroVmRefusal::DiskLimit);
    }
    assert!(tested >= 1);
}

struct FakeDriver {
    outcome: Mutex<Option<GuestExit>>,
}

impl BackendDriver for FakeDriver {
    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        let mut outcome = self.outcome.lock().expect("lock");
        let exit = GuestExit::Code { code: 0 };
        *outcome = Some(exit);
        Ok(exit)
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async move {
            let session_id = MicroVmSessionId::try_from(SESSION_ID.to_owned())?;
            let outcome = *self.outcome.lock().expect("lock");
            outcome.ok_or(Error::MicroVmFailed { stage: MicroVmStage::Stop, session_id })
        })
    }

    fn connect_vsock(&self, _port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }
}

#[tokio::test]
async fn handle_is_send_static_and_fake_stop_wait_round_trips() {
    fn assert_send_static<T: Send + 'static>() {}
    assert_send_static::<BackendHandle>();
    let handle = BackendHandle::from_driver(Box::new(FakeDriver { outcome: Mutex::new(None) }));
    assert_eq!(handle.stop(Duration::from_secs(1)).expect("stop"), GuestExit::Code { code: 0 });
    assert_eq!(handle.wait().await.expect("wait"), GuestExit::Code { code: 0 });
    let _: Box<dyn VmStream> = handle.connect_vsock(RELAY_PORT).expect("stream");
    let _: Box<dyn VmStream> = handle.connect_vsock(EGRESS_PORT).expect("egress stream");
    let _: Box<dyn VmStream> = handle.connect_vsock(PREVIEW_PORT).expect("preview stream");
    refusal(
        handle.connect_vsock(RELAY_PORT + 1).err().expect("unapproved port"),
        MicroVmStage::Stream,
        MicroVmRefusal::InvalidGuestProtocol,
    );
}

struct PreviewProxyDriver {
    seen: Arc<Mutex<Vec<(u32, u16, String)>>>,
    status: u16,
    response_bytes: usize,
}

impl BackendDriver for PreviewProxyDriver {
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
        std::thread::spawn(move || {
            let mut declared = [0; 2];
            guest.read_exact(&mut declared).expect("declared guest port");
            let mut request = [0; 512];
            let count = guest.read(&mut request).expect("request");
            let route = String::from_utf8_lossy(&request[..count]).to_string();
            seen.lock().expect("observations").push((port, u16::from_be_bytes(declared), route));
            write!(guest, "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\n\r\n").expect("response");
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

#[test]
fn preview_forwarding_binds_loopback_routes_declared_port_and_tears_down() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen: Arc::clone(&seen),
        status: 200,
        response_bytes: 0,
    })));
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
    forwarder.stop().expect("stop forwarder");
    assert!(TcpStream::connect(address).is_err());
}

#[test]
fn preview_forwarding_rejects_invalid_port_and_guest_readiness_claim() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen: Arc::clone(&seen),
        status: 503,
        response_bytes: 0,
    })));
    assert!(PreviewForwarder::start(Arc::clone(&backend), 0).is_err());
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    assert!(forwarder.probe_once("/ready").is_err());
    let observed = seen.lock().expect("observations");
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].1, 3000);
}

#[test]
fn preview_forwarding_caps_response_bytes() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(BackendHandle::from_driver(Box::new(PreviewProxyDriver {
        seen,
        status: 200,
        response_bytes: PREVIEW_TEST_TRANSFER_LIMIT + PREVIEW_TEST_EXCESS_BYTES,
    })));
    let forwarder = PreviewForwarder::start(backend, 3000).expect("forwarder");
    let address: SocketAddr =
        forwarder.endpoint().strip_prefix("http://").expect("scheme").parse().expect("address");
    let mut client = TcpStream::connect(address).expect("connect");
    client.write_all(b"GET /large HTTP/1.1\r\n\r\n").expect("request");
    client.shutdown(Shutdown::Write).expect("request end");
    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("bounded response");
    assert!(!response.is_empty());
    assert!(response.len() <= PREVIEW_TEST_TRANSFER_LIMIT);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_backend_entry_retains_the_typed_send_handle_contract() {
    fn assert_entry(_: fn(&DevicePlan) -> shared_errors::Result<BackendHandle>) {}
    fn assert_send_static<T: Send + 'static>() {}
    assert_entry(agents::microvm::backend::start_macos);
    assert_send_static::<BackendHandle>();
}
