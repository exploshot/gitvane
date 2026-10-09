use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
#[cfg(target_os = "linux")]
use shared_errors::MicroVmRefusal;
use shared_errors::{Error, MicroVmStage};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use workspace_runtime::agent_run_microvm::MicroVmBundle;

#[cfg(target_os = "linux")]
use agents::microvm::backend::{
    BackendDriver, BackendHandle, GuestExitFuture, RELAY_PORT, VmStream,
};
#[cfg(target_os = "linux")]
use agents::{GuestTask, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile};
#[cfg(target_os = "linux")]
use shared_errors::MicroVmSessionId;
#[cfg(target_os = "linux")]
use shared_types::microvm::GuestExit;
#[cfg(target_os = "linux")]
use std::io::{Cursor, Read};
#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};
#[cfg(target_os = "linux")]
use workspace_runtime::agent_run_microvm::probe_linux_guest_task;

const KERNEL_BYTES: &[u8] = b"fixture-kernel";
const DISK_BYTES: &[u8] = b"fixture-rootfs";
const WRITABLE_MODE_BITS: u32 = 0o222;
const TAMPERED_DISK_MODE: u32 = 0o600;
#[cfg(target_os = "linux")]
const SIDECAR_BYTES: &[u8] = b"fixture-sidecar";
#[cfg(target_os = "linux")]
const PROBE_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
#[cfg(target_os = "linux")]
const PROBE_EXECUTABLE: &str = "/bin/sh";
#[cfg(target_os = "linux")]
const READINESS_FAILURES: usize = 2;
#[cfg(target_os = "linux")]
const PROBE_TASK_TIMEOUT: Duration = Duration::from_secs(1);
#[cfg(target_os = "linux")]
const PROBE_OUTPUT_UPDATES: usize = 8;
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

fn compressed_disk() -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(DISK_BYTES).expect("compress disk");
    encoder.finish().expect("finish disk")
}

fn fixture(resource: &Path, app_data: &Path) -> PathBuf {
    fs::create_dir_all(app_data).expect("app data");
    let guest = resource.join("guest-image");
    fs::create_dir_all(&guest).expect("guest directory");
    fs::write(guest.join("kernel"), KERNEL_BYTES).expect("kernel");
    let compressed = compressed_disk();
    fs::write(guest.join("rootfs.img.gz"), &compressed).expect("disk");
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
    let manifest = serde_json::json!({
        "arch": arch,
        "kernelSha256": digest(KERNEL_BYTES),
        "rootfsSha256": digest(&compressed),
        "rootfsUncompressedSha256": digest(DISK_BYTES),
        "rootfsUncompressedBytes": DISK_BYTES.len(),
    });
    fs::write(guest.join("manifest.json"), serde_json::to_vec(&manifest).expect("manifest json"))
        .expect("manifest");
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let sidecars = resource.join("sidecars");
        fs::create_dir_all(&sidecars).expect("sidecars directory");
        for name in ["cloud-hypervisor", "virtiofsd"] {
            let path = sidecars.join(name);
            fs::write(&path, SIDECAR_BYTES).expect("sidecar");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("sidecar mode");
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
    guest
}

#[test]
fn bundle_locates_verified_fixture() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    fixture(&resource, &app_data);
    assert!(MicroVmBundle::locate(&resource, &app_data).is_ok());
    assert!(MicroVmBundle::locate(&resource, &app_data).is_ok());
    assert_eq!(
        fs::read(app_data.join(format!("microvm-runtime/rootfs-{}.img", digest(DISK_BYTES))))
            .expect("unpacked disk"),
        DISK_BYTES
    );
    assert_eq!(
        fs::metadata(app_data.join(format!("microvm-runtime/rootfs-{}.img", digest(DISK_BYTES))))
            .expect("unpacked mode")
            .permissions()
            .mode()
            & WRITABLE_MODE_BITS,
        0
    );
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
        let located = MicroVmBundle::locate(&resource, &app_data);
        if expected == std::ffi::OsStr::new("valid") {
            assert!(located.is_ok());
            assert!(!app_data.join("microvm-scratch").exists());
        } else {
            assert!(matches!(
                located,
                Err(Error::MicroVmRefused {
                    reason: shared_errors::MicroVmRefusal::UnsafeWorktree,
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
fn bundle_refuses_missing_or_invalid_artifacts() {
    let mut cases = vec![
        "directory",
        "manifest",
        "unreadable_manifest",
        "malformed_manifest",
        "kernel",
        "digest",
        "wrong_arch",
        "base_disk",
        "compressed_digest",
        "raw_digest",
        "oversized_output",
        "truncated_gzip",
        "cached_disk",
    ];
    if cfg!(target_os = "linux") {
        cases.push("sidecar");
    }
    let expected = if cfg!(target_os = "linux") { 14 } else { 13 };
    assert!(!cases.is_empty());
    assert_eq!(cases.len(), expected);
    for case in cases {
        let root = tempfile::tempdir().expect("root");
        let resource = root.path().canonicalize().expect("resource path");
        let app_data = resource.join("app-data");
        let guest = fixture(&resource, &app_data);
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
            "base_disk" => fs::remove_file(guest.join("rootfs.img.gz")).expect("remove disk"),
            "compressed_digest" => {
                fs::write(guest.join("rootfs.img.gz"), b"tampered").expect("tamper disk")
            }
            "cached_disk" => {
                MicroVmBundle::locate(&resource, &app_data).expect("cache disk");
                let cached =
                    app_data.join(format!("microvm-runtime/rootfs-{}.img", digest(DISK_BYTES)));
                fs::set_permissions(&cached, fs::Permissions::from_mode(TAMPERED_DISK_MODE))
                    .expect("cache permissions");
                fs::write(&cached, b"tampered").expect("tamper cached disk");
            }
            "raw_digest" | "oversized_output" | "truncated_gzip" => {
                let mut manifest: serde_json::Value = serde_json::from_slice(
                    &fs::read(guest.join("manifest.json")).expect("manifest"),
                )
                .expect("parse");
                if case == "raw_digest" {
                    manifest["rootfsUncompressedSha256"] = serde_json::json!(digest(b"other"));
                } else if case == "oversized_output" {
                    manifest["rootfsUncompressedBytes"] = serde_json::json!(DISK_BYTES.len() - 1);
                } else {
                    let compressed = compressed_disk();
                    let truncated = &compressed[..DISK_BYTES.len()];
                    fs::write(guest.join("rootfs.img.gz"), truncated).expect("truncate disk");
                    manifest["rootfsSha256"] = serde_json::json!(digest(truncated));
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
        assert!(
            matches!(
                MicroVmBundle::locate(&resource, &app_data),
                Err(Error::MicroVmRefused { stage: MicroVmStage::Artifact, .. })
            ),
            "{case}"
        );
    }
}
