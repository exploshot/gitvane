use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmStage};
use std::fs;
use std::path::{Path, PathBuf};
use workspace_runtime::agent_run_microvm::MicroVmBundle;

const KERNEL_BYTES: &[u8] = b"fixture-kernel";
const DISK_BYTES: &[u8] = b"fixture-rootfs";
#[cfg(target_os = "linux")]
const SIDECAR_BYTES: &[u8] = b"fixture-sidecar";

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn fixture(resource: &Path, app_data: &Path) -> PathBuf {
    fs::create_dir_all(app_data).expect("app data");
    let guest = resource.join("guest-image");
    fs::create_dir_all(&guest).expect("guest directory");
    fs::write(guest.join("kernel"), KERNEL_BYTES).expect("kernel");
    fs::write(guest.join("rootfs.img"), DISK_BYTES).expect("disk");
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
    let manifest = serde_json::json!({
        "arch": arch,
        "kernelSha256": digest(KERNEL_BYTES),
        "rootfsSha256": digest(DISK_BYTES),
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
    ];
    if cfg!(target_os = "linux") {
        cases.push("sidecar");
    }
    let expected = if cfg!(target_os = "linux") { 9 } else { 8 };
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
            "base_disk" => fs::remove_file(guest.join("rootfs.img")).expect("remove disk"),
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
