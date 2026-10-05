use serde_json::{Value, json};
use shared_errors::MicroVmRefusal;
use shared_types::guest_manifest::decode_guest_manifest;

const SHA256_HEX_BYTES: usize = 64;
const SHA256_BYTES: usize = SHA256_HEX_BYTES / 2;
const KERNEL_HEX_PATTERN: &str = "0123456789abcdef";
const KERNEL_DIGEST_PATTERN: [u8; 8] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
const ROOTFS_BYTES: u64 = 1;

fn fixture() -> Value {
    json!({
        "arch": "x86_64-linux",
        "kernelSha256": KERNEL_HEX_PATTERN.repeat(SHA256_HEX_BYTES / KERNEL_HEX_PATTERN.len()),
        "rootfsSha256": "a".repeat(SHA256_HEX_BYTES),
        "rootfsUncompressedSha256": "f".repeat(SHA256_HEX_BYTES),
        "rootfsUncompressedBytes": ROOTFS_BYTES,
    })
}

#[test]
fn guest_manifest_exposes_parsed_digests_from_validated_hex() {
    let manifest = decode_guest_manifest(&serde_json::to_vec(&fixture()).expect("encode fixture"))
        .expect("valid manifest");
    assert_eq!(
        manifest.kernel_sha256(),
        KERNEL_HEX_PATTERN.repeat(SHA256_HEX_BYTES / KERNEL_HEX_PATTERN.len())
    );
    assert_eq!(manifest.rootfs_sha256(), "a".repeat(SHA256_HEX_BYTES));
    assert_eq!(manifest.rootfs_uncompressed_sha256(), "f".repeat(SHA256_HEX_BYTES));
    assert_eq!(
        manifest.kernel_digest().to_vec(),
        KERNEL_DIGEST_PATTERN.repeat(SHA256_BYTES / KERNEL_DIGEST_PATTERN.len())
    );
    assert_eq!(manifest.rootfs_digest(), [0xaa; SHA256_BYTES]);
    assert_eq!(manifest.rootfs_uncompressed_digest(), [0xff; SHA256_BYTES]);
}

#[test]
fn guest_manifest_refuses_invalid_digest_syntax_before_exposing_bytes() {
    let invalid = [
        "A".repeat(SHA256_HEX_BYTES),
        "g".repeat(SHA256_HEX_BYTES),
        "a".repeat(SHA256_HEX_BYTES - 1),
    ];
    let fields = ["kernelSha256", "rootfsSha256", "rootfsUncompressedSha256"];
    let mut checked = 0;
    for field in fields {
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
    assert_eq!(checked, fields.len() * invalid.len());
}
