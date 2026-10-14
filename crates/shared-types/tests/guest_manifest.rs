use serde_json::{Value, json};
use shared_errors::MicroVmRefusal;
use shared_types::guest_manifest::decode_guest_manifest;

const SHA256_HEX_BYTES: usize = 64;
const SHA256_BYTES: usize = SHA256_HEX_BYTES / 2;
const KERNEL_HEX_PATTERN: &str = "0123456789abcdef";
const KERNEL_DIGEST_PATTERN: [u8; 8] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
const ROOTFS_BYTES: u64 = 16;
const NIXPKGS_REVISION: &str = "11707dc2f618dd54ca8739b309ec4fc024de578b";

fn fixture() -> Value {
    json!({
        "arch": "x86_64-linux",
        "format": "squashfs",
        "nixpkgsRevision": NIXPKGS_REVISION,
        "kernelSha256": KERNEL_HEX_PATTERN.repeat(SHA256_HEX_BYTES / KERNEL_HEX_PATTERN.len()),
        "kernelBytes": ROOTFS_BYTES,
        "rootfsSha256": "a".repeat(SHA256_HEX_BYTES),
        "rootfsUncompressedBytes": ROOTFS_BYTES,
        "rootfsShippedBytes": ROOTFS_BYTES,
        "layers": [
            layer("codex", "/dev/vdc"),
            layer("claude-code", "/dev/vdd"),
            layer("rust-toolchain", "/dev/vde"),
        ],
    })
}

fn layer(name: &str, device: &str) -> Value {
    json!({
        "name": name,
        "version": "1",
        "sha256": "b".repeat(SHA256_HEX_BYTES),
        "uncompressedBytes": ROOTFS_BYTES,
        "shippedBytes": ROOTFS_BYTES,
        "mountPoint": format!("/run/gitvane/layers/{name}"),
        "device": device,
        "format": "squashfs",
    })
}

#[test]
fn guest_manifest_exposes_parsed_base_digests() {
    let manifest = decode_guest_manifest(&serde_json::to_vec(&fixture()).expect("encode fixture"))
        .expect("valid manifest");
    assert_eq!(
        manifest.kernel_sha256(),
        KERNEL_HEX_PATTERN.repeat(SHA256_HEX_BYTES / KERNEL_HEX_PATTERN.len())
    );
    assert_eq!(manifest.rootfs_sha256(), "a".repeat(SHA256_HEX_BYTES));
    assert_eq!(manifest.kernel_bytes(), ROOTFS_BYTES);
    assert_eq!(manifest.rootfs_shipped_bytes(), ROOTFS_BYTES);
    assert_eq!(
        manifest.kernel_digest().to_vec(),
        KERNEL_DIGEST_PATTERN.repeat(SHA256_BYTES / KERNEL_DIGEST_PATTERN.len())
    );
    assert_eq!(manifest.rootfs_digest(), [0xaa; SHA256_BYTES]);
}

#[test]
fn guest_manifest_refuses_invalid_digest_syntax() {
    let invalid = [
        "A".repeat(SHA256_HEX_BYTES),
        "g".repeat(SHA256_HEX_BYTES),
        "a".repeat(SHA256_HEX_BYTES - 1),
    ];
    let mut checked = 0;
    for field in ["kernelSha256", "rootfsSha256"] {
        for digest in &invalid {
            let mut value = fixture();
            value[field] = json!(digest);
            assert!(matches!(
                decode_guest_manifest(&serde_json::to_vec(&value).expect("encode fixture")),
                Err(MicroVmRefusal::InvalidGuestDigest)
            ));
            checked += 1;
        }
    }
    assert_eq!(checked, 2 * invalid.len());
}

#[test]
fn guest_manifest_requires_exact_nonempty_layer_set() {
    let mut missing = fixture();
    missing["layers"].as_array_mut().expect("layers").pop();
    assert!(matches!(
        decode_guest_manifest(&serde_json::to_vec(&missing).expect("encode fixture")),
        Err(MicroVmRefusal::InvalidGuestDigest)
    ));
    let mut duplicate = fixture();
    duplicate["layers"][1]["name"] = json!("codex");
    assert!(matches!(
        decode_guest_manifest(&serde_json::to_vec(&duplicate).expect("encode fixture")),
        Err(MicroVmRefusal::InvalidGuestDigest)
    ));
}

#[test]
fn guest_manifest_accepts_optional_builder_with_fixed_device() {
    let mut with_builder = fixture();
    with_builder["layers"].as_array_mut().expect("layers").push(layer("nix-builder", "/dev/vdf"));
    let manifest =
        decode_guest_manifest(&serde_json::to_vec(&with_builder).expect("encode fixture"))
            .expect("builder layer");
    assert_eq!(manifest.layers().len(), 4);
    with_builder["layers"][3]["device"] = json!("/dev/vdg");
    assert!(matches!(
        decode_guest_manifest(&serde_json::to_vec(&with_builder).expect("encode fixture")),
        Err(MicroVmRefusal::InvalidGuestDigest)
    ));
}

#[test]
fn guest_manifest_exposes_pinned_nixpkgs_revision() {
    let manifest = decode_guest_manifest(&serde_json::to_vec(&fixture()).expect("encode fixture"))
        .expect("valid manifest");
    assert_eq!(manifest.nixpkgs_revision().expect("pinned revision"), NIXPKGS_REVISION);
}

#[test]
fn guest_manifest_refuses_missing_or_malformed_nixpkgs_revision_for_user_builds() {
    let mut missing = fixture();
    missing.as_object_mut().expect("manifest object").remove("nixpkgsRevision");
    let manifest = decode_guest_manifest(&serde_json::to_vec(&missing).expect("encode fixture"))
        .expect("valid legacy manifest");
    assert!(matches!(manifest.nixpkgs_revision(), Err(MicroVmRefusal::InvalidGuestDigest)));

    let mut malformed = fixture();
    malformed["nixpkgsRevision"] = json!("../unsafe");
    let manifest = decode_guest_manifest(&serde_json::to_vec(&malformed).expect("encode fixture"))
        .expect("valid manifest envelope");
    assert!(matches!(manifest.nixpkgs_revision(), Err(MicroVmRefusal::InvalidGuestDigest)));
}
