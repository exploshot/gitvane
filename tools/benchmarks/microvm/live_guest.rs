use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use agents::microvm::backend::{
    BackendHandle, BackendSpec, DevicePlan, GuestArtifacts, GuestResources, MIN_MEMORY_BYTES,
    MIN_VCPUS,
};
use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::microvm::session::connect_worker_stream;
use agents::microvm::task_protocol::{GuestTaskProtocol, await_close, write_request};
use agents::{GuestTask, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile};
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, WorkerError, WorkerResult,
};
#[cfg(target_os = "macos")]
use shared_errors::{TeardownResidue, microvm::ResidueKind};
use shared_types::microvm::{GuestArchitecture, GuestExit, SessionEvent};
use tempfile::TempDir;

const KERNEL_ENVIRONMENT: &str = "NGG_MICROVM_BENCH_KERNEL";
const BASE_ENVIRONMENT: &str = "NGG_MICROVM_BENCH_ROOTFS";
#[cfg(target_os = "linux")]
const SIDECAR_ENVIRONMENT: &str = "NGG_MICROVM_BENCH_SIDECAR_DIR";
const SCRATCH_ENVIRONMENT: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
const KERNEL_DIGEST_ENVIRONMENT: &str = "NGG_MICROVM_BENCH_KERNEL_SHA256";
const BASE_DIGEST_ENVIRONMENT: &str = "NGG_MICROVM_BENCH_ROOTFS_SHA256";
const PYTHON: &str = "/bin/python3";
const GUEST_FIXTURE: &str = "/worktree/guest_filesystem.py";
const FIXTURE_BYTES: &str = include_str!("guest_filesystem.py");
const PACKAGE_BYTES: &str = "NAME = 'gitvane_guest_fixture'\nVALUE = 'installed'\n";
const SCRATCH_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RUNTIME: Duration = Duration::from_secs(120);
const STOP_GRACE: Duration = Duration::from_secs(5);
const OUTPUT_UPDATES: usize = agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES;
const SESSION_RANDOM_BYTES: usize = 16;

pub struct LiveGuest {
    _runtime: TempDir,
    backend: BackendHandle,
    layer: ScratchLayer,
    stopped: bool,
}

fn required(name: &str) -> String {
    std::env::var(name).expect("required native guest setting")
}

fn digest(name: &str) -> [u8; 32] {
    let value = required(name);
    assert_eq!(value.len(), 64);
    std::array::from_fn(|index| {
        u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).expect("digest byte")
    })
}

fn architecture() -> GuestArchitecture {
    #[cfg(target_arch = "aarch64")]
    {
        GuestArchitecture::Aarch64
    }
    #[cfg(target_arch = "x86_64")]
    {
        GuestArchitecture::X86_64
    }
}

pub fn external_scratch_root() -> ScratchRoot {
    let path = PathBuf::from(required(SCRATCH_ENVIRONMENT));
    ScratchRoot::new(path).expect("trusted external scratch root")
}

pub fn fresh_session_id() -> String {
    let mut bytes = [0_u8; SESSION_RANDOM_BYTES];
    getrandom::fill(&mut bytes).expect("session randomness");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn install_fixture(worktree: &Path) {
    fs::write(worktree.join("guest_filesystem.py"), FIXTURE_BYTES).expect("guest fixture");
    fs::write(worktree.join("gitvane_guest_fixture.py"), PACKAGE_BYTES).expect("guest package");
}

pub fn settle_boot<T>(layer: ScratchLayer, boot: Result<T>) -> Result<(T, ScratchLayer)> {
    match boot {
        Ok(backend) => Ok((backend, layer)),
        Err(error) => {
            let session_id = layer.session_id().clone();
            #[cfg(target_os = "macos")]
            agents::microvm::backend::stop_failed_macos_boot(&session_id).map_err(|_| {
                Error::MicroVmTeardown {
                    session_id: session_id.clone(),
                    residue: vec![
                        TeardownResidue {
                            kind: ResidueKind::VmProcess,
                            identifier: session_id.to_string(),
                        },
                        TeardownResidue {
                            kind: ResidueKind::Overlay,
                            identifier: layer.scratch_path().display().to_string(),
                        },
                    ],
                }
            })?;
            let residue = layer.discard()?;
            if !residue.is_empty() {
                return Err(Error::MicroVmTeardown { session_id, residue });
            }
            Err(error)
        }
    }
}

#[cfg(target_os = "macos")]
pub fn failed_session_start(
    worktree: &Path,
    root: &ScratchRoot,
    session: &str,
) -> (ScratchLayer, Result<BackendHandle>) {
    agents::microvm::backend::check_macos_virtualization_entitlement()
        .expect("virtualization entitlement");
    let session = MicroVmSessionId::try_from(session.to_owned()).expect("session id");
    let base_path = PathBuf::from(required(BASE_ENVIRONMENT));
    let kernel_path = PathBuf::from(required(KERNEL_ENVIRONMENT));
    let base_digest = digest(BASE_DIGEST_ENVIRONMENT);
    let kernel_digest = digest(KERNEL_DIGEST_ENVIRONMENT);
    let base_bytes = fs::metadata(&base_path).expect("base metadata").len();
    let kernel_bytes = fs::metadata(&kernel_path).expect("kernel metadata").len();
    let layer = ScratchLayer::create(
        &session,
        root,
        &BaseImage::new(base_path.clone(), base_digest),
        ScratchQuota::new(SCRATCH_BYTES).expect("scratch quota"),
    )
    .expect("scratch layer");
    let started = Instant::now();
    let spec = BackendSpec::new(
        session,
        architecture(),
        GuestArtifacts {
            kernel_bytes,
            kernel: kernel_path,
            kernel_sha256: kernel_digest,
            base_disk_bytes: base_bytes,
            base_disk: base_path,
            base_disk_sha256: base_digest,
            scratch_disk: layer.scratch_path(),
        },
        worktree.to_path_buf(),
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES,
        },
    )
    .expect("backend spec");
    let plan = DevicePlan::from_spec(&spec).expect("device plan");
    let boot = agents::microvm::backend::fail_macos_session_start_for_test(&plan, started);
    (layer, boot)
}

impl LiveGuest {
    pub fn start(worktree: &Path, root: &ScratchRoot, session: &str) -> Result<Self> {
        #[cfg(target_os = "macos")]
        agents::microvm::backend::check_macos_virtualization_entitlement()?;
        let runtime = tempfile::tempdir().expect("runtime directory");
        let session = MicroVmSessionId::try_from(session.to_owned()).expect("session id");
        let base_path = PathBuf::from(required(BASE_ENVIRONMENT));
        let kernel_path = PathBuf::from(required(KERNEL_ENVIRONMENT));
        let base_digest = digest(BASE_DIGEST_ENVIRONMENT);
        let kernel_digest = digest(KERNEL_DIGEST_ENVIRONMENT);
        let base_bytes = fs::metadata(&base_path).expect("base metadata").len();
        let kernel_bytes = fs::metadata(&kernel_path).expect("kernel metadata").len();
        #[cfg(target_os = "linux")]
        let sidecar_path = PathBuf::from(required(SIDECAR_ENVIRONMENT));
        let layer = ScratchLayer::create(
            &session,
            root,
            &BaseImage::new(base_path.clone(), base_digest),
            ScratchQuota::new(SCRATCH_BYTES).expect("scratch quota"),
        )
        .expect("scratch layer");
        #[cfg(target_os = "macos")]
        let launch_started = Instant::now();
        let backend = (|| -> Result<BackendHandle> {
            let spec = BackendSpec::new(
                session,
                architecture(),
                GuestArtifacts {
                    kernel_bytes,
                    kernel: kernel_path,
                    kernel_sha256: kernel_digest,
                    base_disk_bytes: base_bytes,
                    base_disk: base_path,
                    base_disk_sha256: base_digest,
                    scratch_disk: layer.scratch_path(),
                },
                worktree.to_path_buf(),
                GuestResources {
                    vcpus: MIN_VCPUS,
                    memory_bytes: MIN_MEMORY_BYTES,
                    scratch_bytes: SCRATCH_BYTES,
                },
            )?;
            let plan = DevicePlan::from_spec(&spec)?;
            #[cfg(target_os = "linux")]
            {
                let sidecars = agents::microvm::linux::LinuxSidecars::resolve_with_trusted_owner(
                    &sidecar_path,
                    architecture(),
                    agents::microvm::linux::SidecarOwnerPolicy::trusted_fixture_owner(unsafe {
                        libc::geteuid()
                    }),
                )?;
                agents::microvm::backend::start_linux(&plan, &sidecars, runtime.path())
            }
            #[cfg(target_os = "macos")]
            {
                agents::microvm::backend::start_macos(&plan, launch_started)
            }
        })();
        let (backend, layer) = settle_boot(layer, backend).expect("native boot");
        Ok(Self { _runtime: runtime, backend, layer, stopped: false })
    }

    pub fn scratch_path(&self) -> PathBuf {
        self.layer.scratch_path()
    }

    pub fn scratch_used_bytes(&self) -> shared_errors::Result<u64> {
        self.layer.used_bytes()
    }

    pub fn recovery_identity(&self) -> Option<String> {
        self.backend.recovery_identity().expect("native recovery identity")
    }

    #[cfg(target_os = "macos")]
    pub fn boot_trace(&self) -> agents::microvm::backend::BootTraceSnapshot {
        self.backend.boot_trace().expect("native boot trace").expect("macOS boot trace")
    }

    pub fn command(&self, phase: &str) -> WorkerResult<Vec<u8>> {
        let arguments = vec![OsString::from(GUEST_FIXTURE), OsString::from(phase)];
        let profile = WorkerProcessProfile::new(PathBuf::from(PYTHON), arguments, Vec::new())?;
        let task = GuestTask::new(WorkerProcessLaunch {
            profile: Arc::new(profile),
            input: None,
            limits: WorkerProcessLimits {
                max_runtime: MAX_RUNTIME,
                termination_grace: STOP_GRACE,
                drain_deadline: STOP_GRACE,
                output_updates: OUTPUT_UPDATES,
            },
        })?;
        let mut stream = connect_worker_stream(&self.backend, self.layer.session_id())
            .map_err(WorkerError::Operation)?;
        write_request(&mut stream, &task).map_err(WorkerError::Operation)?;
        let mut protocol = GuestTaskProtocol::new();
        protocol.acknowledge(&mut stream).map_err(WorkerError::Operation)?;
        let deadline = Instant::now() + MAX_RUNTIME + STOP_GRACE;
        let mut observed = 0;
        let mut stdout = Vec::new();
        loop {
            let (event, _) =
                protocol.next(&mut stream, deadline).map_err(WorkerError::Operation)?;
            observed += 1;
            if let SessionEvent::Stdout { bytes, .. } = &event {
                stdout.extend_from_slice(bytes.as_slice());
            }
            if let SessionEvent::Exited { outcome, .. } = event {
                if !matches!(outcome, GuestExit::Code { code: 0 }) {
                    return Err(WorkerError::Operation(Error::MicroVmRefused {
                        stage: MicroVmStage::Stream,
                        reason: MicroVmRefusal::InvalidGuestProtocol,
                    }));
                }
                await_close(&mut stream, deadline).map_err(WorkerError::Operation)?;
                break;
            }
        }
        assert!(observed > 0);
        Ok(stdout)
    }

    pub fn stop(mut self) -> PathBuf {
        self.backend.stop(STOP_GRACE).expect("stop native guest");
        let scratch = self.layer.scratch_path();
        let layer_entries =
            fs::read_dir(scratch.parent().expect("layer directory")).expect("layer files").count();
        assert!(layer_entries > 0);
        assert!(self.layer.clone().discard().expect("discard scratch").is_empty());
        assert!(!scratch.exists());
        self.stopped = true;
        scratch
    }
}

impl Drop for LiveGuest {
    fn drop(&mut self) {
        if self.stopped {
            return;
        }
        let guest_stopped = match self.backend.stop(STOP_GRACE) {
            Ok(_) => true,
            Err(_) => matches!(self.backend.probe_liveness(), Ok(false)),
        };
        if guest_stopped {
            match self.layer.clone().discard() {
                Ok(residue) if residue.is_empty() => {}
                Ok(residue) => eprintln!("guest scratch cleanup residue: {residue:?}"),
                Err(error) => eprintln!("guest scratch cleanup failed: {error}"),
            }
        } else {
            eprintln!("guest remains live; scratch layer retained for recovery");
        }
    }
}
