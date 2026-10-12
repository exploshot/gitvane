use serde_json::{Value, json};
use shared_errors::MicroVmRefusal;
use shared_types::guest_manifest::decode_guest_manifest;

const SHA256_HEX_BYTES: usize = 64;
const SHA256_BYTES: usize = SHA256_HEX_BYTES / 2;
const KERNEL_HEX_PATTERN: &str = "0123456789abcdef";
const KERNEL_DIGEST_PATTERN: [u8; 8] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
const ROOTFS_BYTES: u64 = 16;

fn fixture() -> Value {
    json!({
        "arch": "x86_64-linux",
        "format": "squashfs",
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
