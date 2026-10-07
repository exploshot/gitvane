use agents::microvm::protocol::HOST_NONCE_BYTES;
use agents::microvm::session::{GatewayEgressMethod, GatewayEgressRequest, SessionGateway};
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use workspace_runtime::agent_run_microvm::{MicroVmBundle, NoEgressGateway};

const KERNEL_BYTES: &[u8] = b"fixture-kernel";
const DISK_BYTES: &[u8] = b"fixture-rootfs";
const WRITABLE_MODE_BITS: u32 = 0o222;
const SESSION_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TAMPERED_DISK_MODE: u32 = 0o600;
#[cfg(target_os = "linux")]
const SIDECAR_BYTES: &[u8] = b"fixture-sidecar";

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[tokio::test]
async fn daemon_gateway_denies_guest_egress() {
    let gateway = NoEgressGateway;
    let session = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session id");
    let nonce = [1; HOST_NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, 1).expect("capability");
    assert_eq!(capability.len(), HOST_NONCE_BYTES);
    let request = GatewayEgressRequest {
        capability,
        url: "https://example.invalid".to_owned(),
        method: GatewayEgressMethod::Get,
        account_id: "fixture".to_owned(),
        body: Vec::new(),
    };
    let result = gateway.request(session, nonce, 1, request).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDenied
        })
    ));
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
