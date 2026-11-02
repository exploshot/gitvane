use sha2::{Digest, Sha256};
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use store::guest_layer_cache::{BaseViewInstall, GuestLayerCache, GuestLayerStaging};
use workspace_runtime::agent_run_microvm::{MicroVmBundle, configured_resource_limits};

const KERNEL_BYTES: &[u8] = b"fixture-kernel";
const DISK_BYTES: &[u8] = b"fixture-rootfs";
#[cfg(target_os = "linux")]
const SIDECAR_BYTES: &[u8] = b"#!/bin/sh\nexit 0\n";
const NIXPKGS_REVISION: &str = "11707dc2f618dd54ca8739b309ec4fc024de578b";
#[cfg(target_os = "linux")]
const SIDECAR_MODE: u32 = 0o555;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn manifest_bytes() -> Vec<u8> {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
    let manifest = serde_json::json!({
        "arch": arch,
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
        ]
    });
    serde_json::to_vec(&manifest).expect("manifest")
}

fn stage(staging: &GuestLayerStaging, name: &str, bytes: &[u8]) {
    use std::io::Write;
    let (mut file, offset) = staging.open_partial(name, bytes.len() as u64).expect("partial");
    assert_eq!(offset, 0);
    file.write_all(bytes).expect("staged file");
    file.sync_all().expect("synced file");
    drop(file);
    assert!(staging.complete_partial(name, &digest(bytes), bytes.len() as u64).expect("complete"));
}

pub fn install(resources: &Path, app_data: &Path) -> String {
    let cache = GuestLayerCache::new(app_data).expect("guest cache");
    let manifest = manifest_bytes();
    let manifest_digest = digest(&manifest);
    let staging = cache.staging(&manifest_digest).expect("staging");
    stage(&staging, "kernel", KERNEL_BYTES);
    stage(&staging, "rootfs.squashfs", DISK_BYTES);
    stage(&staging, "manifest.json", &manifest);
    cache
        .install_base_view(BaseViewInstall {
            data_dir: app_data,
            staged: staging.path(),
            manifest_digest: &manifest_digest,
            manifest_bytes: manifest.len() as u64,
            kernel_digest: &digest(KERNEL_BYTES),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            disk_digest: &digest(DISK_BYTES),
            disk_bytes: DISK_BYTES.len() as u64,
        })
        .expect("installed guest image");
    #[cfg(target_os = "linux")]
    {
        let sidecars = resources.join("sidecars");
        fs::create_dir_all(&sidecars).expect("sidecars");
        for name in ["cloud-hypervisor", "virtiofsd"] {
            let path = sidecars.join(name);
            fs::write(&path, SIDECAR_BYTES).expect("sidecar executable");
            fs::set_permissions(&path, fs::Permissions::from_mode(SIDECAR_MODE))
                .expect("sidecar permissions");
        }
        let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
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
            serde_json::to_vec(&sidecar_manifest).expect("sidecar manifest"),
        )
        .expect("sidecar manifest file");
    }
    #[cfg(not(target_os = "linux"))]
    let _ = resources;
    manifest_digest
}

pub fn locate(resources: &Path, app_data: &Path, digest: &str) -> MicroVmBundle {
    let limits = configured_resource_limits().expect("guest limits");
    #[cfg(target_os = "linux")]
    {
        let owner =
            fs::metadata(resources.join("sidecars/virtiofsd")).expect("virtiofsd owner").uid();
        MicroVmBundle::locate_with_trusted_sidecar_owner_for_test(
            resources,
            app_data,
            limits,
            digest,
            agents::microvm::linux::SidecarOwnerPolicy::trusted_fixture_owner(owner),
        )
        .expect("installed guest bundle")
    }
    #[cfg(not(target_os = "linux"))]
    {
        MicroVmBundle::locate_with_trusted_manifest_for_test(resources, app_data, limits, digest)
            .expect("installed guest bundle")
    }
}
