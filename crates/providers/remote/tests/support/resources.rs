use sha2::{Digest, Sha256};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use std::fs;
use std::path::{Path, PathBuf};

pub const KERNEL_BYTES: &[u8] = b"fixture kernel";
pub const ROOTFS_BYTES: &[u8] = b"fixture rootfs";
pub const SIDECAR_BYTES: &[u8] = b"#!/bin/sh\nexit 0\n";

pub fn resource_target() -> DaemonArtifactTarget {
    match std::env::consts::ARCH {
        "aarch64" => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        "x86_64" => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        other => panic!("unsupported resource test architecture {other}"),
    }
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn resource_fixture(root: &Path) -> PathBuf {
    let resources = root.join("resources");
    let guest = resources.join("guest-image");
    let sidecars = resources.join("sidecars");
    fs::create_dir_all(&guest).unwrap();
    fs::create_dir_all(&sidecars).unwrap();
    let arch = format!("{}-linux", resource_target().arch());
    fs::write(guest.join("kernel"), KERNEL_BYTES).unwrap();
    fs::write(guest.join("rootfs.squashfs"), ROOTFS_BYTES).unwrap();
    let manifest = serde_json::json!({
        "arch": arch.clone(),
        "kernelSha256": digest(KERNEL_BYTES),
        "kernelBytes": KERNEL_BYTES.len(),
        "rootfsSha256": digest(ROOTFS_BYTES),
        "rootfsUncompressedBytes": ROOTFS_BYTES.len(),
        "rootfsShippedBytes": ROOTFS_BYTES.len(),
        "format": "squashfs",
        "layers": [
            {"name":"codex","version":"1","sha256":digest(ROOTFS_BYTES),"uncompressedBytes":ROOTFS_BYTES.len(),"shippedBytes":ROOTFS_BYTES.len(),"mountPoint":"/run/gitvane/layers/codex","device":"/dev/vdc","format":"squashfs"},
            {"name":"claude-code","version":"1","sha256":digest(ROOTFS_BYTES),"uncompressedBytes":ROOTFS_BYTES.len(),"shippedBytes":ROOTFS_BYTES.len(),"mountPoint":"/run/gitvane/layers/claude-code","device":"/dev/vdd","format":"squashfs"},
            {"name":"rust-toolchain","version":"1","sha256":digest(ROOTFS_BYTES),"uncompressedBytes":ROOTFS_BYTES.len(),"shippedBytes":ROOTFS_BYTES.len(),"mountPoint":"/run/gitvane/layers/rust-toolchain","device":"/dev/vde","format":"squashfs"}
        ],
    });
    fs::write(guest.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    for name in ["cloud-hypervisor", "virtiofsd"] {
        fs::write(sidecars.join(name), SIDECAR_BYTES).unwrap();
    }
    let sidecar_manifest = serde_json::json!({
        "schemaVersion": 1,
        "arch": arch,
        "binaries": [
            {"name":"cloud-hypervisor","version":"1.0.0","byteLength":SIDECAR_BYTES.len(),"sha256":digest(SIDECAR_BYTES)},
            {"name":"virtiofsd","version":"1.0.0","byteLength":SIDECAR_BYTES.len(),"sha256":digest(SIDECAR_BYTES)}
        ]
    });
    fs::write(sidecars.join("manifest.json"), serde_json::to_vec(&sidecar_manifest).unwrap())
        .unwrap();
    providers_remote::register_resource_bundle_test_pin(&resources).unwrap();
    resources
}
