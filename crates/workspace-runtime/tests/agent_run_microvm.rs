use agents::microvm::session::ResourceLimits;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use store::guest_layer_cache::{
    BaseViewInstall, GUEST_DISK_FILE_MODE, GuestLayerCache, GuestLayerStaging,
    guest_disk_is_read_only,
};
use workspace_runtime::agent_run_microvm::{MicroVmBundle, configured_resource_limits};

#[cfg(target_os = "linux")]
use agents::microvm::backend::{
    BackendDriver, BackendHandle, GuestExitFuture, RELAY_PORT, VmStream,
};
#[cfg(target_os = "linux")]
use agents::microvm::linux::SidecarOwnerPolicy;
#[cfg(target_os = "linux")]
use agents::{GuestTask, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile};
#[cfg(target_os = "linux")]
use shared_errors::MicroVmSessionId;
#[cfg(target_os = "linux")]
use shared_types::microvm::GuestExit;
#[cfg(target_os = "linux")]
use std::io::{Cursor, Read, Write};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(target_os = "linux")]
use std::time::Instant;
#[cfg(target_os = "linux")]
use workspace_runtime::agent_run_microvm::probe_linux_guest_task;

const KERNEL_BYTES: &[u8] = b"fixture-kernel";
const NIXPKGS_REVISION: &str = "11707dc2f618dd54ca8739b309ec4fc024de578b";
#[cfg(target_os = "linux")]
const BASE_VIEW_LOCK_PATH: &str = "guest-layers/.guest-base-view.lock";
#[cfg(target_os = "linux")]
const BASE_VIEW_RELEASE_DEADLINE: Duration = Duration::from_secs(5);

#[test]
fn builder_tempdir_clone_coerces_to_session_artifact_lease() {
    let root = Arc::new(tempfile::tempdir().expect("builder root"));
    let lease: Arc<dyn std::any::Any + Send + Sync> = root.clone();
    assert!(lease.downcast_ref::<tempfile::TempDir>().is_some());
}
const DISK_BYTES: &[u8] = b"fixture-rootfs";
const SUBSTITUTED_KERNEL_BYTES: &[u8] = b"substituted-kernel";
const SUBSTITUTED_DISK_BYTES: &[u8] = b"substituted-rootfs";
#[cfg(target_os = "linux")]
const SIDECAR_BYTES: &[u8] = b"#!/bin/sh\nexit 0\n";
#[cfg(target_os = "linux")]
const PROBE_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
#[cfg(target_os = "linux")]
const PROBE_EXECUTABLE: &str = "/bin/sh";
#[cfg(target_os = "linux")]
const READINESS_FAILURES: usize = 2;
#[cfg(target_os = "linux")]
const PROBE_TASK_TIMEOUT: Duration = Duration::from_secs(1);
#[cfg(target_os = "linux")]
const PROBE_OUTPUT_UPDATES: usize = agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES;
#[cfg(target_os = "linux")]
const PROBE_SUCCESS_CODE: i32 = 0;
#[cfg(target_os = "linux")]
const PROBE_RESPONSE: &[u8] = b"\0\0\0\x04ACK1\0\0\0\x06\x03\0\0\0\0\0";
#[cfg(target_os = "linux")]
const SILENT_RESPONSE: &[u8] = b"";
#[cfg(target_os = "linux")]
const NO_READINESS_FAILURES: usize = 0;
#[cfg(target_os = "linux")]
const NO_STALLED_READS: usize = 0;
#[cfg(target_os = "linux")]
const STALLED_READS: usize = 10;
#[cfg(target_os = "linux")]
const STALLED_READ_DELAY: Duration = Duration::from_millis(10);
#[cfg(target_os = "linux")]
const ACK_DEADLINE: Duration = Duration::from_millis(30);

#[test]
fn uninstalled_published_guest_image_is_typed_unavailable() {
    let root = tempfile::tempdir().expect("root");
    const EXPECTED_PUBLISHED_PINS: usize = 10;
    assert_eq!(
        include_str!("../src/guest_image_pins.txt").lines().count(),
        EXPECTED_PUBLISHED_PINS
    );
    let result = MicroVmBundle::locate_with_limits(
        root.path(),
        root.path(),
        configured_resource_limits().expect("limits"),
    );
    assert!(matches!(
        &result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    let error = result.err().expect("uninstalled image");
    assert_eq!(error.code(), "microvm_guest_layer_unavailable");
    assert_eq!(error.class(), shared_errors::ErrorClass::Unavailable);
}

#[cfg(target_os = "linux")]
struct ProbeDriver {
    session: MicroVmSessionId,
    attempts: Arc<AtomicUsize>,
    readiness_failures: usize,
    response: &'static [u8],
    stalled_reads: usize,
}

#[cfg(target_os = "linux")]
impl BackendDriver for ProbeDriver {
    fn probe_liveness(&self) -> shared_errors::Result<bool> {
        Ok(true)
    }

    fn stop(&self, _grace: Duration) -> shared_errors::Result<GuestExit> {
        Ok(GuestExit::Code { code: PROBE_SUCCESS_CODE })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Code { code: PROBE_SUCCESS_CODE }) })
    }

    fn connect_vsock(&self, port: u32) -> shared_errors::Result<Box<dyn VmStream>> {
        assert_eq!(port, RELAY_PORT);
        if self.attempts.fetch_add(1, Ordering::SeqCst) < self.readiness_failures {
            return Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stream,
                session_id: self.session.clone(),
                cause: None,
            });
        }
        Ok(Box::new(ProbeStream {
            response: Cursor::new(self.response),
            stalled_reads: self.stalled_reads,
        }))
    }
}

#[cfg(target_os = "linux")]
struct ProbeStream {
    response: Cursor<&'static [u8]>,
    stalled_reads: usize,
}

#[cfg(target_os = "linux")]
impl Read for ProbeStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.stalled_reads > NO_STALLED_READS {
            self.stalled_reads -= 1;
            std::thread::sleep(STALLED_READ_DELAY);
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.response.read(bytes)
    }
}

#[cfg(target_os = "linux")]
impl Write for ProbeStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
impl VmStream for ProbeStream {
    fn shutdown_stream(&self) -> std::io::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[cfg(target_os = "linux")]
fn probe_task() -> GuestTask {
    let profile =
        WorkerProcessProfile::new(PathBuf::from(PROBE_EXECUTABLE), Vec::new(), Vec::new())
            .expect("probe profile");
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: PROBE_TASK_TIMEOUT,
            termination_grace: PROBE_TASK_TIMEOUT,
            drain_deadline: PROBE_TASK_TIMEOUT,
            output_updates: PROBE_OUTPUT_UPDATES,
        },
    })
    .expect("probe task")
}

#[cfg(target_os = "linux")]
#[test]
fn packaged_probe_waits_for_delayed_guest_readiness() {
    let session = MicroVmSessionId::try_from(PROBE_SESSION_ID.to_owned()).expect("session");
    let attempts = Arc::new(AtomicUsize::new(NO_READINESS_FAILURES));
    let handle = BackendHandle::from_driver(Box::new(ProbeDriver {
        session: session.clone(),
        attempts: Arc::clone(&attempts),
        readiness_failures: READINESS_FAILURES,
        response: PROBE_RESPONSE,
        stalled_reads: NO_STALLED_READS,
    }));
    let task = probe_task();
    assert_eq!(
        probe_linux_guest_task(&handle, &session, &task, Instant::now() + PROBE_TASK_TIMEOUT)
            .expect("delayed guest readiness"),
        GuestExit::Code { code: PROBE_SUCCESS_CODE }
    );
    assert_eq!(attempts.load(Ordering::SeqCst), READINESS_FAILURES + 1);
}

#[cfg(target_os = "linux")]
#[test]
fn packaged_probe_times_out_when_connected_guest_never_acknowledges() {
    let session = MicroVmSessionId::try_from(PROBE_SESSION_ID.to_owned()).expect("session");
    let attempts = Arc::new(AtomicUsize::new(NO_READINESS_FAILURES));
    let handle = BackendHandle::from_driver(Box::new(ProbeDriver {
        session: session.clone(),
        attempts: Arc::clone(&attempts),
        readiness_failures: NO_READINESS_FAILURES,
        response: SILENT_RESPONSE,
        stalled_reads: STALLED_READS,
    }));
    let task = probe_task();
    let error = probe_linux_guest_task(&handle, &session, &task, Instant::now() + ACK_DEADLINE)
        .expect_err("silent guest must time out");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskTimedOut,
        }
    ));
    assert_eq!(attempts.load(Ordering::SeqCst), NO_READINESS_FAILURES + 1);
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn fixture_manifest_bytes() -> Vec<u8> {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
    let manifest = serde_json::json!({
        "arch": arch,
        // see NGG-1793
        "nixpkgsRevision": NIXPKGS_REVISION,
        "kernelSha256": digest(KERNEL_BYTES),
        "kernelBytes": KERNEL_BYTES.len(),
        "rootfsSha256": digest(DISK_BYTES),
                "rootfsUncompressedBytes": DISK_BYTES.len(),
        "rootfsShippedBytes": DISK_BYTES.len(),
        "format": "squashfs",
        "layers": [
            {"name":"codex","version":"1","sha256":digest(DISK_BYTES),"uncompressedBytes":DISK_BYTES.len(),"shippedBytes":DISK_BYTES.len(),"mountPoint":"/run/gitvane/layers/codex","device":"/dev/vdc","format":"squashfs"},
            {"name":"claude-code","version":"1","sha256":digest(DISK_BYTES),"uncompressedBytes":DISK_BYTES.len(),"shippedBytes":DISK_BYTES.len(),"mountPoint":"/run/gitvane/layers/claude-code","device":"/dev/vdd","format":"squashfs"},
            {"name":"rust-toolchain","version":"1","sha256":digest(DISK_BYTES),"uncompressedBytes":DISK_BYTES.len(),"shippedBytes":DISK_BYTES.len(),"mountPoint":"/run/gitvane/layers/rust-toolchain","device":"/dev/vde","format":"squashfs"}
        ],
    });
    serde_json::to_vec(&manifest).expect("manifest json")
}

fn trusted_fixture_digest() -> String {
    digest(&fixture_manifest_bytes())
}

fn locate_fixture(resource: &Path, app_data: &Path) -> shared_errors::Result<MicroVmBundle> {
    locate_fixture_with_limits(resource, app_data, configured_resource_limits()?)
}

fn locate_fixture_with_limits(
    resource: &Path,
    app_data: &Path,
    limits: ResourceLimits,
) -> shared_errors::Result<MicroVmBundle> {
    #[cfg(target_os = "linux")]
    {
        let owner = fs::metadata(resource.join("sidecars/virtiofsd"))
            .map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::MissingSidecar,
            })?
            .uid();
        MicroVmBundle::locate_with_trusted_sidecar_owner_for_test(
            resource,
            app_data,
            limits,
            &trusted_fixture_digest(),
            SidecarOwnerPolicy::trusted_fixture_owner(owner),
        )
    }
    #[cfg(not(target_os = "linux"))]
    MicroVmBundle::locate_with_trusted_manifest_for_test(
        resource,
        app_data,
        limits,
        &trusted_fixture_digest(),
    )
}

fn stage_file(staging: &GuestLayerStaging, name: &str, bytes: &[u8]) {
    use std::io::Write;

    let file_digest = digest(bytes);
    let (mut file, offset) = staging.open_partial(name, bytes.len() as u64).expect("partial");
    assert_eq!(offset, 0);
    file.write_all(bytes).expect("staged file");
    file.sync_all().expect("sync staged file");
    drop(file);
    assert!(staging.complete_partial(name, &file_digest, bytes.len() as u64).expect("complete"));
}

fn staged_fixture(resource: &Path, app_data: &Path) -> PathBuf {
    let cache = GuestLayerCache::new(app_data).expect("cache");
    let manifest = fixture_manifest_bytes();
    let staging = cache.staging(&trusted_fixture_digest()).expect("staging");
    stage_file(&staging, "kernel", KERNEL_BYTES);
    stage_file(&staging, "rootfs.squashfs", DISK_BYTES);
    stage_file(&staging, "manifest.json", &manifest);
    #[cfg(not(target_os = "linux"))]
    let _ = resource;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
        let sidecars = resource.join("sidecars");
        fs::create_dir_all(&sidecars).expect("sidecars directory");
        for name in ["cloud-hypervisor", "virtiofsd"] {
            let path = sidecars.join(name);
            fs::write(&path, SIDECAR_BYTES).expect("sidecar");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).expect("sidecar mode");
        }
        let sidecar_manifest = serde_json::json!({
            "schemaVersion": 1,
            "arch": arch,
            "binaries": [
                {"name":"cloud-hypervisor","version":"1.0.0","byteLength":SIDECAR_BYTES.len(),"sha256":digest(SIDECAR_BYTES)},
                {"name":"virtiofsd","version":"1.0.0","byteLength":SIDECAR_BYTES.len(),"sha256":digest(SIDECAR_BYTES)}
            ]
        });
        fs::write(
            sidecars.join("manifest.json"),
            serde_json::to_vec(&sidecar_manifest).expect("sidecar json"),
        )
        .expect("sidecar manifest");
    }
    staging.path().to_path_buf()
}

fn try_install_fixture_base(
    cache: &GuestLayerCache,
    app_data: &Path,
    staged: &Path,
) -> shared_errors::Result<()> {
    let manifest = fixture_manifest_bytes();
    cache.install_base_view(BaseViewInstall {
        data_dir: app_data,
        staged,
        manifest_digest: &trusted_fixture_digest(),
        manifest_bytes: manifest.len() as u64,
        kernel_digest: &digest(KERNEL_BYTES),
        kernel_bytes: KERNEL_BYTES.len() as u64,
        disk_digest: &digest(DISK_BYTES),
        disk_bytes: DISK_BYTES.len() as u64,
    })
}

fn install_fixture_base(cache: &GuestLayerCache, app_data: &Path, staged: &Path) {
    try_install_fixture_base(cache, app_data, staged).expect("base view");
}

fn fixture(resource: &Path, app_data: &Path) -> PathBuf {
    let staged = staged_fixture(resource, app_data);
    let cache = GuestLayerCache::new(app_data).expect("cache");
    install_fixture_base(&cache, app_data, &staged);
    app_data.join("guest-image")
}

fn substitute_base_disk(guest: &Path, bytes: &[u8]) {
    let disk = guest.join("rootfs.squashfs");
    assert!(guest_disk_is_read_only(fs::metadata(&disk).expect("base disk").permissions().mode()));
    let replacement = guest.join("replacement-rootfs.squashfs");
    fs::write(&replacement, bytes).expect("replacement disk");
    fs::set_permissions(&replacement, fs::Permissions::from_mode(GUEST_DISK_FILE_MODE))
        .expect("replacement mode");
    fs::rename(&replacement, &disk).expect("substitute disk");
    assert!(guest_disk_is_read_only(
        fs::metadata(&disk).expect("substituted disk").permissions().mode()
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn bundle_locates_verified_fixture() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    fixture(&resource, &app_data);
    assert!(locate_fixture(&resource, &app_data).is_ok());
    assert!(locate_fixture(&resource, &app_data).is_ok());
    assert_eq!(
        fs::read(app_data.join("guest-image/rootfs.squashfs")).expect("base disk"),
        DISK_BYTES
    );
}

#[cfg(target_os = "linux")]
#[test]
fn fetched_base_passes_bundle_validation() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    let staged = staged_fixture(&resource, &app_data);
    let cache = GuestLayerCache::new(&app_data).expect("cache");
    install_fixture_base(&cache, &app_data, &staged);
    locate_fixture(&resource, &app_data).expect("fetched base must validate");
}

#[cfg(target_os = "linux")]
#[test]
fn located_bundle_refuses_base_removal_until_released() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    let guest = fixture(&resource, &app_data);
    let bundle = locate_fixture(&resource, &app_data).expect("bundle");
    let retained_bundle = locate_fixture(&resource, &app_data).expect("retained bundle");
    let cache = GuestLayerCache::new(&app_data).expect("cache");
    for removal in [cache.remove("base"), cache.remove_all()] {
        assert!(matches!(
            removal,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestBaseViewInUse,
            })
        ));
        assert_eq!(fs::read(guest.join("kernel")).expect("kernel"), KERNEL_BYTES);
        assert_eq!(fs::read(guest.join("rootfs.squashfs")).expect("rootfs"), DISK_BYTES);
    }
    drop(bundle);
    for removal in [cache.remove("base"), cache.remove_all()] {
        assert!(matches!(
            removal,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestBaseViewInUse,
            })
        ));
        assert_eq!(fs::read(guest.join("kernel")).expect("kernel"), KERNEL_BYTES);
        assert_eq!(fs::read(guest.join("rootfs.squashfs")).expect("rootfs"), DISK_BYTES);
    }
    let lock_path = app_data.join(BASE_VIEW_LOCK_PATH);
    let (contended_tx, contended_rx) = std::sync::mpsc::channel();
    let (released_tx, released_rx) = std::sync::mpsc::channel();
    let release = std::thread::spawn(move || {
        let lock =
            fs::OpenOptions::new().read(true).write(true).open(lock_path).expect("base view lock");
        assert_eq!(
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive),
            Err(rustix::io::Errno::AGAIN)
        );
        contended_tx.send(()).expect("base view contention signal");
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)
            .expect("base view release");
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock).expect("release probe lock");
        released_tx.send(()).expect("base view release signal");
    });
    contended_rx.recv_timeout(BASE_VIEW_RELEASE_DEADLINE).expect("base view contention deadline");
    drop(retained_bundle);
    released_rx.recv_timeout(BASE_VIEW_RELEASE_DEADLINE).expect("base view release deadline");
    release.join().expect("base view release worker");
    assert_eq!(cache.remove_all().expect("remove after release"), 1);
    assert!(!guest.exists());
}

#[cfg(target_os = "linux")]
fn remove_base_once_released(cache: &GuestLayerCache) -> usize {
    let deadline = Instant::now() + BASE_VIEW_RELEASE_DEADLINE;
    loop {
        match cache.remove_and_prune("base") {
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestBaseViewInUse, .. })
                if Instant::now() < deadline =>
            {
                std::thread::yield_now();
            }
            result => return result.expect("remove idle image"),
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn idle_replaceable_runner_allows_base_removal_and_reinstallation() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    let staged = staged_fixture(&resource, &app_data);
    let cache = GuestLayerCache::new(&app_data).expect("cache");
    install_fixture_base(&cache, &app_data, &staged);
    let store = Arc::new(store::open_app_sql_store(&resource).expect("store"));
    let scheduler =
        workspace_runtime::jobs::GitScheduler::new(Default::default()).expect("scheduler");
    let runner = locate_fixture(&resource, &app_data)
        .expect("bundle")
        .replaceable_runner(
            store,
            Arc::new(RefusingGateway),
            scheduler,
            Arc::new(RefusingLayerFetcher),
        )
        .expect("replaceable runner");
    assert_eq!(remove_base_once_released(&cache), 1);
    install_fixture_base(&cache, &app_data, &staged);
    locate_fixture(&resource, &app_data).expect("reinstalled image");
    drop(runner);
}

#[test]
fn bundle_refuses_substituted_manifest_with_matching_guest_layers() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    let guest = fixture(&resource, &app_data);
    let trusted_digest = trusted_fixture_digest();
    fs::write(guest.join("kernel"), SUBSTITUTED_KERNEL_BYTES).expect("substitute kernel");
    substitute_base_disk(&guest, SUBSTITUTED_DISK_BYTES);
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fixture_manifest_bytes()).expect("fixture manifest");
    manifest["kernelSha256"] = serde_json::json!(digest(SUBSTITUTED_KERNEL_BYTES));
    manifest["kernelBytes"] = serde_json::json!(SUBSTITUTED_KERNEL_BYTES.len());
    manifest["rootfsSha256"] = serde_json::json!(digest(SUBSTITUTED_DISK_BYTES));
    manifest["rootfsUncompressedBytes"] = serde_json::json!(SUBSTITUTED_DISK_BYTES.len());
    manifest["rootfsShippedBytes"] = serde_json::json!(SUBSTITUTED_DISK_BYTES.len());
    fs::write(guest.join("manifest.json"), serde_json::to_vec(&manifest).expect("manifest json"))
        .expect("substitute manifest");
    let result = MicroVmBundle::locate_with_trusted_manifest_for_test(
        &resource,
        &app_data,
        configured_resource_limits().expect("limits"),
        &trusted_digest,
    );
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        })
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn bundle_refuses_bundled_image_when_cached_layer_is_missing() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    let guest = fixture(&resource, &app_data);
    fs::rename(&guest, resource.join("guest-image")).expect("move image into resources");
    assert!(matches!(
        locate_fixture(&resource, &app_data),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_bundle_refuses_system_volume_scratch_without_external_setting() {
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const CHILD: &str = "GITVANE_MAC_SCRATCH_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let result = Command::new(std::env::current_exe().expect("test executable"))
            .arg("mac_bundle_refuses_system_volume_scratch_without_external_setting")
            .arg("--nocapture")
            .env_remove(SETTING)
            .env(CHILD, "1")
            .status()
            .expect("child result");
        assert!(result.success());
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    fixture(&resource, &app_data);
    assert!(matches!(
        locate_fixture(&resource, &app_data),
        Err(Error::MicroVmRefused {
            reason: shared_errors::MicroVmRefusal::ScratchRootMissing,
            ..
        })
    ));
    assert!(!app_data.join("microvm-scratch").exists());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn mac_bundle_uses_configured_external_scratch_device() {
    use std::os::unix::fs::MetadataExt;

    let scratch = PathBuf::from(
        std::env::var_os("GITVANE_MICROVM_SCRATCH_ROOT").expect("external scratch setting"),
    );
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    fixture(&resource, &app_data);
    let bundle = locate_fixture(&resource, &app_data).expect("external bundle");
    let app_device = fs::metadata(&app_data).expect("app data metadata").dev();
    let scratch_device = fs::metadata(&scratch).expect("scratch metadata").dev();
    assert_ne!(scratch_device, app_device);
    assert_eq!(bundle.scratch_device().expect("bundle device"), scratch_device);
    let volume = Command::new("/bin/df").arg("-P").arg(&scratch).output().expect("volume");
    assert!(volume.status.success());
    let name = String::from_utf8(volume.stdout).expect("volume name");
    assert!(name.contains("/dev/disk"));
    println!("scratch volume/device: {} ({scratch_device})", name.trim());
}

#[cfg(target_os = "macos")]
#[test]
fn mac_external_scratch_decision_accepts_matching_external_device() {
    use workspace_runtime::agent_run_microvm::verify_external_scratch_device;

    fn assert_refused(result: shared_errors::Result<()>) {
        assert!(matches!(
            result,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::UnsafeWorktree,
            })
        ));
    }

    const APP_DEVICE: u64 = 1;
    const SCRATCH_DEVICE: u64 = 2;
    const MOUNTED_DEVICE: &str = "/dev/disk9s1";
    const OTHER_DEVICE: &str = "/dev/disk3s5";
    const INVALID_DEVICE: &str = "/dev/disk9s";
    const EXTERNAL_VALUE: bool = false;
    const INTERNAL_VALUE: bool = true;
    let physical_devices: Vec<String> =
        serde_json::from_str(r#"["disk9","disk9s1"]"#).expect("physical inventory");
    assert!(!physical_devices.is_empty());

    assert!(
        verify_external_scratch_device(
            APP_DEVICE,
            SCRATCH_DEVICE,
            MOUNTED_DEVICE,
            MOUNTED_DEVICE,
            EXTERNAL_VALUE,
            &physical_devices,
            &[],
        )
        .is_ok()
    );
    assert_refused(verify_external_scratch_device(
        APP_DEVICE,
        APP_DEVICE,
        MOUNTED_DEVICE,
        MOUNTED_DEVICE,
        EXTERNAL_VALUE,
        &physical_devices,
        &[],
    ));
    assert_refused(verify_external_scratch_device(
        APP_DEVICE,
        SCRATCH_DEVICE,
        MOUNTED_DEVICE,
        MOUNTED_DEVICE,
        INTERNAL_VALUE,
        &physical_devices,
        &[],
    ));
    assert_refused(verify_external_scratch_device(
        APP_DEVICE,
        SCRATCH_DEVICE,
        MOUNTED_DEVICE,
        OTHER_DEVICE,
        EXTERNAL_VALUE,
        &physical_devices,
        &[],
    ));
    assert_refused(verify_external_scratch_device(
        APP_DEVICE,
        SCRATCH_DEVICE,
        INVALID_DEVICE,
        INVALID_DEVICE,
        EXTERNAL_VALUE,
        &physical_devices,
        &[],
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_disk_image_scratch_is_refused_without_physical_backing_proof() {
    use workspace_runtime::agent_run_microvm::verify_external_scratch_device;

    const DISK_IMAGE_DEVICE: &str = "/dev/disk12s1";
    const EXTERNAL_VALUE: bool = false;
    const APP_DEVICE: u64 = 1;
    const SCRATCH_DEVICE: u64 = 2;
    let physical_devices: Vec<String> =
        serde_json::from_str(r#"["disk9","disk9s1"]"#).expect("physical inventory");
    assert!(!physical_devices.is_empty());
    assert!(matches!(
        verify_external_scratch_device(
            APP_DEVICE,
            SCRATCH_DEVICE,
            DISK_IMAGE_DEVICE,
            DISK_IMAGE_DEVICE,
            EXTERNAL_VALUE,
            &physical_devices,
            &[],
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::UnsafeWorktree,
        })
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_apfs_scratch_requires_matching_external_physical_stores() {
    use workspace_runtime::agent_run_microvm::verify_external_scratch_device;

    const APP_DEVICE: u64 = 1;
    const SCRATCH_DEVICE: u64 = 2;
    const MOUNTED_DEVICE: &str = "/dev/disk42s1";
    const EXTERNAL_VALUE: bool = false;
    let physical_devices: Vec<String> =
        serde_json::from_str(r#"["disk9","disk9s1"]"#).expect("physical inventory");
    let physical_stores: Vec<String> = serde_json::from_str(r#"["disk9s1"]"#).expect("APFS stores");
    assert!(!physical_devices.is_empty());
    assert!(!physical_stores.is_empty());
    assert!(
        verify_external_scratch_device(
            APP_DEVICE,
            SCRATCH_DEVICE,
            MOUNTED_DEVICE,
            MOUNTED_DEVICE,
            EXTERNAL_VALUE,
            &physical_devices,
            &physical_stores,
        )
        .is_ok()
    );
    let mixed_stores: Vec<String> =
        serde_json::from_str(r#"["disk9s1","disk1s1"]"#).expect("mixed APFS stores");
    assert!(!mixed_stores.is_empty());
    assert!(matches!(
        verify_external_scratch_device(
            APP_DEVICE,
            SCRATCH_DEVICE,
            MOUNTED_DEVICE,
            MOUNTED_DEVICE,
            EXTERNAL_VALUE,
            &physical_devices,
            &mixed_stores,
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::UnsafeWorktree,
        })
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_bundle_accepts_apfs_external_store_with_mock_diskutil() {
    use agents::microvm::overlay::ScratchRoot;
    use std::os::unix::fs::MetadataExt;

    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const CHILD: &str = "GITVANE_APFS_SCRATCH_CHILD";
    const PHYSICAL_STORE: &str = "disk999s1";
    const UNRELATED_VOLUME: &str = "disk998s1";
    const APP_DEVICE_A: u64 = 1;
    const APP_DEVICE_B: u64 = 2;
    const EXPECTED_DISKUTIL_CALLS: usize = 3;
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().expect("root");
        let scratch = root.path().canonicalize().expect("root path").join("scratch");
        fs::create_dir(&scratch).expect("scratch directory");
        fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700))
            .expect("scratch permissions");
        let result = Command::new(std::env::current_exe().expect("test executable"))
            .arg("mac_bundle_accepts_apfs_external_store_with_mock_diskutil")
            .arg("--nocapture")
            .env(SETTING, &scratch)
            .env(CHILD, "1")
            .status()
            .expect("child result");
        assert!(result.success());
        return;
    }
    let scratch = PathBuf::from(std::env::var_os(SETTING).expect("scratch setting"));
    let scratch_root = ScratchRoot::new(scratch.clone()).expect("scratch root");
    let mounted = scratch_root.mounted_device().expect("fstatfs mount source");
    let mounted_identifier = mounted.strip_prefix("/dev/").expect("device prefix");
    assert_ne!(mounted_identifier, PHYSICAL_STORE);
    let scratch_device = fs::metadata(&scratch).expect("scratch metadata").dev();
    let app_device = if scratch_device == APP_DEVICE_A { APP_DEVICE_B } else { APP_DEVICE_A };
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    fixture(&resource, &app_data);
    let plist = |body: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>{body}</dict></plist>"
        )
        .into_bytes()
    };
    let info = plist(&format!(
        "<key>Internal</key><false/><key>DeviceNode</key><string>{mounted}</string>"
    ));
    let inventory =
        plist(&format!("<key>AllDisks</key><array><string>{PHYSICAL_STORE}</string></array>"));
    let apfs = plist(&format!(
        "<key>Containers</key><array><dict><key>Volumes</key><array><dict><key>DeviceIdentifier</key><string>{mounted_identifier}</string></dict></array><key>PhysicalStores</key><array><dict><key>DeviceIdentifier</key><string>{PHYSICAL_STORE}</string></dict></array></dict></array>"
    ));
    let diskutil = resource.join("diskutil");
    fs::write(diskutil.with_extension("info"), &info).expect("diskutil info plist");
    fs::write(diskutil.with_extension("list"), inventory).expect("diskutil inventory plist");
    fs::write(diskutil.with_extension("apfs"), apfs).expect("diskutil APFS plist");
    fs::write(
        &diskutil,
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$0.calls"
if [ "$1" = "info" ] && [ "$2" = "-plist" ] && [ "$#" -eq 3 ]; then
    cat "$0.info"
elif [ "$1" = "list" ] && [ "$2" = "-plist" ] && [ "$3" = "external" ] && [ "$4" = "physical" ] && [ "$#" -eq 4 ]; then
    cat "$0.list"
elif [ "$1" = "apfs" ] && [ "$2" = "list" ] && [ "$3" = "-plist" ] && [ "$#" -eq 3 ]; then
    cat "$0.apfs"
else
    exit 1
fi
"#,
    )
    .expect("mock diskutil");
    fs::set_permissions(&diskutil, fs::Permissions::from_mode(0o700))
        .expect("mock diskutil permissions");
    let bundle = MicroVmBundle::locate_with_diskutil_for_test(
        &resource,
        &app_data,
        app_device,
        &diskutil,
        &trusted_fixture_digest(),
    )
    .expect("APFS external bundle");
    assert_eq!(bundle.scratch_device().expect("bundle device"), scratch_device);
    let call_log = fs::read_to_string(diskutil.with_extension("calls")).expect("diskutil calls");
    let calls: Vec<&str> = call_log.lines().collect();
    assert!(!calls.is_empty());
    assert_eq!(calls.len(), EXPECTED_DISKUTIL_CALLS);
    assert_eq!(calls[0], format!("info -plist {mounted}"));
    assert_eq!(calls[1], "list -plist external physical");
    assert_eq!(calls[2], "apfs list -plist");
    for invalid_info in [
        plist(&format!("<key>DeviceNode</key><string>{mounted}</string>")),
        plist("<key>Internal</key><false/>"),
        plist("<key>Internal</key><string>false</string>"),
        b"invalid property list".to_vec(),
    ] {
        fs::write(diskutil.with_extension("info"), invalid_info).expect("invalid diskutil info");
        assert!(matches!(
            MicroVmBundle::locate_with_diskutil_for_test(
                &resource,
                &app_data,
                app_device,
                &diskutil,
                &trusted_fixture_digest(),
            ),
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::ScratchRootInvalid,
            })
        ));
    }
    fs::write(diskutil.with_extension("info"), info).expect("restore diskutil info");
    let unrelated = plist(&format!(
        "<key>Containers</key><array><dict><key>Volumes</key><array><dict><key>DeviceIdentifier</key><string>{UNRELATED_VOLUME}</string></dict></array><key>PhysicalStores</key><array><dict><key>DeviceIdentifier</key><string>{PHYSICAL_STORE}</string></dict></array></dict></array>"
    ));
    fs::write(diskutil.with_extension("apfs"), unrelated).expect("unrelated APFS plist");
    assert!(matches!(
        MicroVmBundle::locate_with_diskutil_for_test(
            &resource,
            &app_data,
            app_device,
            &diskutil,
            &trusted_fixture_digest(),
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::ScratchRootInvalid,
        })
    ));
}

#[test]
fn bundle_accepts_only_a_private_bounded_external_scratch_root() {
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const CHILD: &str = "GITVANE_SCRATCH_SETTING_CHILD";
    const MAX_PATH_BYTES: usize = 4096;
    if let Some(expected) = std::env::var_os(CHILD) {
        let root = tempfile::tempdir().expect("root");
        let resource = root.path().canonicalize().expect("resource path");
        let app_data = resource.join("app-data");
        fixture(&resource, &app_data);
        let located = locate_fixture(&resource, &app_data);
        if expected == std::ffi::OsStr::new("valid") && cfg!(target_os = "linux") {
            assert!(located.is_ok());
            assert!(!app_data.join("microvm-scratch").exists());
        } else {
            assert!(matches!(
                located,
                Err(Error::MicroVmRefused {
                    reason: shared_errors::MicroVmRefusal::ScratchRootInvalid,
                    ..
                })
            ));
        }
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let private = root_path.join("external-scratch");
    fs::create_dir(&private).expect("external root");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).expect("private root");
    let linked = root_path.join("linked-scratch");
    std::os::unix::fs::symlink(&private, &linked).expect("linked root");
    let cases = [
        (private.as_os_str().to_owned(), "valid"),
        (std::ffi::OsString::from("relative"), "invalid"),
        (linked.as_os_str().to_owned(), "invalid"),
        (std::ffi::OsString::from(format!("/{}", "a".repeat(MAX_PATH_BYTES))), "invalid"),
    ];
    let mut tested = 0;
    for (setting, expected) in cases {
        tested += 1;
        let result = Command::new(std::env::current_exe().expect("test executable"))
            .arg("bundle_accepts_only_a_private_bounded_external_scratch_root")
            .arg("--nocapture")
            .env(SETTING, setting)
            .env(CHILD, expected)
            .status()
            .expect("child result");
        assert!(result.success());
    }
    assert!(tested > 0);
}

#[test]
fn bundle_accepts_bounded_trusted_resource_settings() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    fixture(&resource, &app_data);
    let limits = ResourceLimits::new(1, 512 * 1024 * 1024, 4096, 4096, Duration::from_secs(60))
        .expect("bounded limits");
    let bundle =
        locate_fixture_with_limits(&resource, &app_data, limits).expect("configured bundle");
    assert_eq!(bundle.limits().vcpus(), 1);
    assert_eq!(bundle.limits().memory_bytes(), 512 * 1024 * 1024);
    assert!(
        ResourceLimits::new(0, 512 * 1024 * 1024, 4096, 4096, Duration::from_secs(60)).is_err()
    );
}

#[test]
fn configured_resource_limits_allow_scratch_without_a_setup_image() {
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_BYTES";
    const CHILD: &str = "GITVANE_SCRATCH_CACHE_LIMIT_CHILD";
    let limit = store::AGENT_ENVIRONMENT_CACHE_BUDGET_BYTES;
    let max = agents::microvm::backend::MAX_SCRATCH_BYTES;
    if let Some(case) = std::env::var_os(CHILD) {
        if case == std::ffi::OsStr::new("over_max") {
            let error = match configured_resource_limits() {
                Err(error) => error,
                Ok(_) => panic!("scratch over backend limit was accepted"),
            };
            assert!(matches!(
                &error,
                Error::MicroVmRefused {
                    stage: MicroVmStage::Preflight,
                    reason: MicroVmRefusal::DiskLimit,
                }
            ));
        } else {
            let requested = std::env::var(SETTING)
                .expect("scratch setting")
                .parse::<u64>()
                .expect("scratch bytes");
            assert_eq!(
                configured_resource_limits().expect("scratch within backend limit").scratch_bytes(),
                requested
            );
        }
        return;
    }
    let cases = [("limit", limit), ("above_cache", limit + 1), ("max", max), ("over_max", max + 1)];
    let expected = cases.len();
    let mut tested = 0;
    for (case, bytes) in cases {
        let result = Command::new(std::env::current_exe().expect("test executable"))
            .arg(
                "agent_run_microvm::configured_resource_limits_allow_scratch_without_a_setup_image",
            )
            .arg("--exact")
            .env(SETTING, bytes.to_string())
            .env(CHILD, case)
            .env_remove("GITVANE_MICROVM_VCPUS")
            .env_remove("GITVANE_MICROVM_MEMORY_BYTES")
            .env_remove("GITVANE_MICROVM_OUTPUT_BYTES")
            .env_remove("GITVANE_MICROVM_RUNTIME_SECONDS")
            .status()
            .expect("child result");
        assert!(result.success());
        tested += 1;
    }
    assert_eq!(tested, expected);
}

#[test]
fn bundle_refuses_missing_or_invalid_artifacts() {
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const CHILD: &str = "GITVANE_ARTIFACT_CHILD";
    const TEST_NAME: &str = "agent_run_microvm::bundle_refuses_missing_or_invalid_artifacts";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .arg(TEST_NAME)
            .arg("--exact")
            .arg("--nocapture")
            .env_remove(SETTING)
            .env(CHILD, "1")
            .output()
            .expect("child result");
        let stdout = String::from_utf8(output.stdout).expect("child output");
        assert!(output.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        assert!(stdout.contains("1 passed; 0 failed"), "{stdout}");
        return;
    }
    #[cfg(target_os = "macos")]
    assert!(std::env::var_os(SETTING).is_none());
    let mut cases = vec![
        ("directory", MicroVmRefusal::GuestLayerUnavailable),
        ("manifest", MicroVmRefusal::GuestLayerUnavailable),
        ("unreadable_manifest", MicroVmRefusal::InvalidGuestDigest),
        ("malformed_manifest", MicroVmRefusal::InvalidGuestDigest),
        ("kernel", MicroVmRefusal::GuestLayerUnavailable),
        ("digest", MicroVmRefusal::InvalidGuestDigest),
        ("wrong_arch", MicroVmRefusal::WrongArchitecture),
        ("base_disk", MicroVmRefusal::GuestLayerUnavailable),
        ("base_digest", MicroVmRefusal::InvalidGuestDigest),
        ("invalid_layer_set", MicroVmRefusal::InvalidGuestDigest),
        ("oversized_base", MicroVmRefusal::InvalidGuestDigest),
        ("size_mismatch", MicroVmRefusal::InvalidGuestDigest),
    ];
    if cfg!(target_os = "linux") {
        cases.push(("sidecar", MicroVmRefusal::MissingSidecar));
    }
    let expected = if cfg!(target_os = "linux") { 13 } else { 12 };
    assert!(!cases.is_empty());
    assert_eq!(cases.len(), expected);
    for (case, expected_reason) in cases {
        let root = tempfile::tempdir().expect("root");
        let resource = root.path().canonicalize().expect("resource path");
        let app_data = resource.join("app-data");
        let guest = fixture(&resource, &app_data);
        let cache = GuestLayerCache::new(&app_data).expect("cache");
        let _base_view = match cache.lease_base_view() {
            Ok(lease) => lease,
            Err(error) => panic!("{case}: base view lease: {error:?}"),
        };
        match case {
            "directory" => fs::remove_dir_all(&guest).expect("remove guest"),
            "manifest" => fs::remove_file(guest.join("manifest.json")).expect("remove manifest"),
            "unreadable_manifest" => {
                fs::remove_file(guest.join("manifest.json")).expect("remove manifest");
                fs::create_dir(guest.join("manifest.json")).expect("replace with directory");
            }
            "malformed_manifest" => {
                fs::write(guest.join("manifest.json"), b"{").expect("corrupt manifest")
            }
            "kernel" => fs::remove_file(guest.join("kernel")).expect("remove kernel"),
            "digest" => fs::write(guest.join("kernel"), b"tampered").expect("tamper kernel"),
            "wrong_arch" => {
                let mut manifest: serde_json::Value = serde_json::from_slice(
                    &fs::read(guest.join("manifest.json")).expect("manifest"),
                )
                .expect("parse");
                manifest["arch"] = serde_json::json!("unsupported-linux");
                fs::write(
                    guest.join("manifest.json"),
                    serde_json::to_vec(&manifest).expect("encode"),
                )
                .expect("write");
            }
            "base_disk" => fs::remove_file(guest.join("rootfs.squashfs")).expect("remove disk"),
            "base_digest" => substitute_base_disk(&guest, b"tampered"),
            "invalid_layer_set" | "oversized_base" | "size_mismatch" => {
                let mut manifest: serde_json::Value = serde_json::from_slice(
                    &fs::read(guest.join("manifest.json")).expect("manifest"),
                )
                .expect("parse");
                if case == "invalid_layer_set" {
                    manifest["layers"].as_array_mut().expect("layers").pop();
                } else if case == "oversized_base" {
                    manifest["rootfsUncompressedBytes"] = serde_json::json!(0);
                } else {
                    manifest["rootfsShippedBytes"] = serde_json::json!(DISK_BYTES.len() - 1);
                }
                fs::write(
                    guest.join("manifest.json"),
                    serde_json::to_vec(&manifest).expect("encode"),
                )
                .expect("write");
            }
            "sidecar" => {
                #[cfg(target_os = "linux")]
                fs::remove_file(resource.join("sidecars/manifest.json"))
                    .expect("remove sidecar manifest");
            }
            _ => unreachable!(),
        }
        let actual = locate_fixture(&resource, &app_data);
        let observed = match &actual {
            Ok(_) => String::from("accepted"),
            Err(error) => format!("{error:?}"),
        };
        assert!(
            matches!(
                actual,
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Artifact,
                    reason,
                }) if reason == expected_reason
            ),
            "{case}: expected {expected_reason:?}, got {observed}"
        );
    }
}

#[cfg(target_os = "linux")]
const CODEX_LAYER: &str = "codex";
#[cfg(target_os = "linux")]
const CODEX_MODEL: &str = "gpt-4.1-mini";
#[cfg(target_os = "linux")]
const STATUS_WORKERS: usize = 1;

#[cfg(target_os = "linux")]
struct RefusingGateway;

#[cfg(target_os = "linux")]
impl agents::microvm::session::SessionGateway for RefusingGateway {
    fn issue(
        &self,
        _session: &MicroVmSessionId,
        _nonce: &[u8],
        _revision: u64,
        _account_id: Option<&shared_types::account_registry::AccountId>,
    ) -> shared_errors::Result<Vec<u8>> {
        Err(Error::AgentRun { reason: shared_errors::AgentRunError::EnvironmentNetworkUnavailable })
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> shared_errors::Result<()> {
        Ok(())
    }

    fn request(
        &self,
        _session: MicroVmSessionId,
        _nonce: [u8; agents::microvm::protocol::HOST_NONCE_BYTES],
        _revision: u64,
        _request: agents::microvm::session::GatewayEgressRequest,
    ) -> agents::microvm::session::GatewayFuture<'_> {
        Box::pin(async {
            Err(Error::AgentRun {
                reason: shared_errors::AgentRunError::EnvironmentNetworkUnavailable,
            })
        })
    }
}

#[cfg(target_os = "linux")]
struct RefusingLayerFetcher;

#[cfg(target_os = "linux")]
impl shared_types::guest_artifact::GuestLayerFetch<GuestLayerStaging> for RefusingLayerFetcher {
    fn fetch<'a>(
        &'a self,
        _pin: &'a shared_types::guest_artifact::GuestArtifactPin,
        _name: &'a str,
        _staging: &'a GuestLayerStaging,
    ) -> shared_types::guest_artifact::GuestLayerFetchFuture<'a> {
        Box::pin(async {
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        })
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn base_only_bundle_selects_micro_vm_before_and_after_cli_layer_install() {
    use shared_types::agent_runtime::{IsolationClass, RunKind};

    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    fixture(&resource, &app_data);
    let store = Arc::new(store::open_app_sql_store(&resource).expect("store"));
    let scheduler =
        workspace_runtime::jobs::GitScheduler::new(Default::default()).expect("scheduler");
    let runner = locate_fixture(&resource, &app_data)
        .expect("base-only bundle")
        .runner(
            Arc::clone(&store),
            Arc::new(RefusingGateway),
            scheduler.clone(),
            Arc::new(RefusingLayerFetcher),
        )
        .expect("base-only runner");
    let launch = workspace_runtime::agent_run_launch::RunLaunchConfig::default();
    let leases = Arc::new(
        agents::LeaseService::new(STATUS_WORKERS, Arc::new(agents::SystemLeaseClock))
            .expect("leases"),
    );
    let services = workspace_runtime::agent_runs::RunServices::new(
        Arc::new(workspace_runtime::repository_scope::RepositoryScope::default()),
        Arc::clone(&store),
        scheduler,
        leases,
        workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services")
    .with_micro_vm_runner(Arc::new(runner));
    assert_eq!(
        services.isolation_status_for(RunKind::Author, None).expect("status without model"),
        (Some(IsolationClass::MicroVm), None)
    );
    let mut settings =
        workspace_runtime::operational_settings::app_settings(store.as_ref()).expect("settings");
    settings.agents.codex_model = Some(
        shared_types::agent_tooling::ModelField::new(CODEX_MODEL.to_owned()).expect("Codex model"),
    );
    workspace_runtime::operational_settings::save_app_settings(store.as_ref(), &settings)
        .expect("save Codex model");
    assert_eq!(
        services.isolation_status_for(RunKind::Author, None).expect("status before install"),
        (Some(IsolationClass::MicroVm), None)
    );
    let source = resource.join("codex-layer");
    fs::write(&source, DISK_BYTES).expect("layer source");
    GuestLayerCache::new(&app_data)
        .expect("cache")
        .install(
            store::guest_layer_cache::InstalledGuestLayer {
                name: CODEX_LAYER.to_owned(),
                sha256: digest(DISK_BYTES),
                bytes: DISK_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("installed layer");
    assert_eq!(
        services.isolation_status_for(RunKind::Author, None).expect("status after install"),
        (Some(IsolationClass::MicroVm), None)
    );
}

#[cfg(target_os = "linux")]
const GUEST_MANIFEST: &str = "guest-image/manifest.json";
#[cfg(target_os = "linux")]
const INVALID_MANIFEST_BYTES: &[u8] = b"invalid manifest";

#[cfg(target_os = "linux")]
fn services_awaiting_guest_image(
    resource: &Path,
    app_data: &Path,
    store: &Arc<store::SqlStore>,
) -> workspace_runtime::agent_runs::RunServices {
    let scheduler =
        workspace_runtime::jobs::GitScheduler::new(Default::default()).expect("scheduler");
    let launch = workspace_runtime::agent_run_launch::RunLaunchConfig::default();
    let leases = Arc::new(
        agents::LeaseService::new(STATUS_WORKERS, Arc::new(agents::SystemLeaseClock))
            .expect("leases"),
    );
    let detector_resource = resource.to_path_buf();
    let detector_app_data = app_data.to_path_buf();
    let detector_store = Arc::clone(store);
    let detector_scheduler = scheduler.clone();
    let redetector: Arc<workspace_runtime::isolation_backend::MicroVmRedetector> =
        Arc::new(move |_| {
            use workspace_runtime::isolation_backend::MicroVmDetection;
            if !detector_app_data.join(GUEST_MANIFEST).exists() {
                return MicroVmDetection::Refused(MicroVmRefusal::MissingGuestImage);
            }
            let runner =
                locate_fixture(&detector_resource, &detector_app_data).and_then(|bundle| {
                    bundle.runner(
                        Arc::clone(&detector_store),
                        Arc::new(RefusingGateway),
                        detector_scheduler.clone(),
                        Arc::new(RefusingLayerFetcher),
                    )
                });
            match runner {
                Ok(runner) => MicroVmDetection::Available(Arc::new(runner)),
                Err(Error::MicroVmRefused { reason, .. }) => MicroVmDetection::Refused(reason),
                Err(_) => MicroVmDetection::Refused(MicroVmRefusal::RunnerUnavailable),
            }
        });
    let mut services = workspace_runtime::agent_runs::RunServices::new(
        Arc::new(workspace_runtime::repository_scope::RepositoryScope::default()),
        Arc::clone(store),
        scheduler,
        leases,
        workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services")
    .with_micro_vm_redetector(redetector);
    services.set_micro_vm_refusal(Some(MicroVmRefusal::MissingGuestImage));
    services
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn guest_image_installed_after_initialization_is_detected_and_admitted() {
    use shared_types::agent_runtime::{IsolationClass, RunKind};

    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    let store = Arc::new(store::open_app_sql_store(&resource).expect("store"));
    let services = services_awaiting_guest_image(&resource, &app_data, &store);
    let mut settings =
        workspace_runtime::operational_settings::app_settings(store.as_ref()).expect("settings");
    settings.agents.codex_model = Some(
        shared_types::agent_tooling::ModelField::new(CODEX_MODEL.to_owned()).expect("Codex model"),
    );
    workspace_runtime::operational_settings::save_app_settings(store.as_ref(), &settings)
        .expect("save Codex model");
    assert_eq!(
        services.micro_vm_refusal_for(RunKind::Author, None).expect("status before install"),
        Some(MicroVmRefusal::MissingGuestImage)
    );
    assert!(services.select_runner(IsolationClass::MicroVm).is_err());
    fixture(&resource, &app_data);
    assert_eq!(
        services.isolation_status_for(RunKind::Author, None).expect("status after install"),
        (Some(IsolationClass::MicroVm), None)
    );
    assert!(services.select_runner(IsolationClass::MicroVm).is_ok());
    assert_eq!(
        services.effective_isolation_for(RunKind::Author, None).expect("admitted isolation"),
        IsolationClass::MicroVm
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn invalid_guest_image_installed_after_initialization_stays_refused() {
    use shared_types::agent_runtime::{IsolationClass, RunKind};

    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    let store = Arc::new(store::open_app_sql_store(&resource).expect("store"));
    let services = services_awaiting_guest_image(&resource, &app_data, &store);
    fixture(&resource, &app_data);
    let invalid = app_data.join("guest-image/invalid-manifest.json");
    fs::write(&invalid, INVALID_MANIFEST_BYTES).expect("invalid manifest");
    fs::rename(invalid, app_data.join(GUEST_MANIFEST)).expect("replace manifest");
    let refusal = services
        .micro_vm_refusal_for(RunKind::Author, None)
        .expect("status after invalid install")
        .expect("typed refusal");
    assert_eq!(refusal, MicroVmRefusal::InvalidGuestDigest);
    assert!(services.select_runner(IsolationClass::MicroVm).is_err());
}

#[test]
fn disk_plist_properties_require_present_typed_values() {
    use workspace_runtime::agent_run_microvm::disk_property;
    let fixture = br#"<?xml version="1.0"?><plist version="1.0"><dict>
        <key>Internal</key><false/><key>DeviceNode</key><string>/dev/disk4</string>
        <key>AllDisks</key><array><string>disk4</string></array>
        <key>Containers</key><array><dict><key>ContainerReference</key><string>disk5</string></dict></array>
    </dict></plist>"#;
    assert!(!disk_property::<bool>(fixture, "Internal").unwrap());
    assert_eq!(disk_property::<String>(fixture, "DeviceNode").unwrap(), "/dev/disk4");
    assert_eq!(disk_property::<Vec<String>>(fixture, "AllDisks").unwrap(), ["disk4"]);
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Container {
        container_reference: String,
    }
    let containers: Vec<Container> = disk_property(fixture, "Containers").unwrap();
    assert_eq!(containers.len(), 1);
    assert_eq!(containers[0].container_reference, "disk5");
    assert!(matches!(
        disk_property::<bool>(fixture, "Absent"),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingPropertyListKey, .. })
    ));
    assert!(matches!(
        disk_property::<String>(fixture, "Internal"),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidPropertyList, .. })
    ));
    assert!(matches!(
        disk_property::<bool>(b"broken", "Internal"),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidPropertyList, .. })
    ));
}
