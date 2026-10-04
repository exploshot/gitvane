use std::{io::Cursor, sync::Mutex, time::Duration};

use agents::microvm::backend::{
    BackendDriver, BackendHandle, BackendSpec, Device, DevicePlan, GuestArtifacts, GuestExitFuture,
    GuestResources, MAX_MEMORY_BYTES, MAX_VCPUS, MIN_MEMORY_BYTES, MIN_VCPUS, VmStream,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use shared_types::microvm::{GuestArchitecture, GuestExit};
use tempfile::TempDir;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const KERNEL_BYTES: &[u8] = b"kernel image";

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
    std::fs::write(&base, b"base").expect("base");
    std::fs::write(&scratch, b"scratch").expect("scratch");
    std::fs::create_dir(&share).expect("share");
    let digest: [u8; 32] = Sha256::digest(KERNEL_BYTES).into();
    let spec = BackendSpec::new(
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        arch(),
        GuestArtifacts { kernel, kernel_sha256: digest, base_disk: base, scratch_disk: scratch },
        share,
        GuestResources { vcpus: MIN_VCPUS, memory_bytes: MIN_MEMORY_BYTES },
    )
    .expect("spec");
    (root, spec)
}

fn refusal(error: Error, stage: MicroVmStage, reason: MicroVmRefusal) {
    assert!(
        matches!(error, Error::MicroVmRefused { stage: found_stage, reason: found_reason } if found_stage == stage && found_reason == reason)
    );
}

#[test]
fn device_plan_has_one_vsock_no_network_and_correct_disk_access() {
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
            scratch_disk: root.path().join("scratch"),
        },
        root.path().join("share"),
        GuestResources { vcpus: MIN_VCPUS, memory_bytes: MIN_MEMORY_BYTES },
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
            scratch_disk: root.path().join("scratch"),
        },
        root.path().join("share"),
        GuestResources { vcpus: MIN_VCPUS, memory_bytes: MIN_MEMORY_BYTES },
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
                scratch_disk: if target == "scratch" { link } else { root.path().join("scratch") },
            },
            root.path().join("share"),
            GuestResources { vcpus: MIN_VCPUS, memory_bytes: MIN_MEMORY_BYTES },
        )
        .expect("spec");
        assert!(DevicePlan::from_spec(&changed).is_err());
    }
    assert_eq!(tested, 3);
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
                scratch_disk: root.path().join("scratch"),
            },
            root.path().join("share"),
            GuestResources { vcpus: vcpus, memory_bytes: memory },
        );
        refusal(result.err().expect("bounds"), MicroVmStage::Preflight, MicroVmRefusal::DiskLimit);
    }
    assert_eq!(tested, 4);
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
            outcome.ok_or_else(|| Error::MicroVmFailed { stage: MicroVmStage::Stop, session_id })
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
    let _: Box<dyn VmStream> = handle.connect_vsock(1024).expect("stream");
}
