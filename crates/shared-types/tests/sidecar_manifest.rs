use serde_json::{Value, json};
use shared_errors::SidecarManifestError;
use shared_types::sidecar_manifest::{
    MAX_SIDECAR_BINARY_BYTES, MAX_SIDECAR_MANIFEST_BYTES, SidecarArchitecture, SidecarName,
    decode_sidecar_manifest,
};

fn fixture() -> Value {
    json!({
        "schemaVersion": 1,
        "arch": "x86_64-linux",
        "binaries": [
            { "name": "cloud-hypervisor", "version": "52.0", "byteLength": 123, "sha256": "a".repeat(64) },
            { "name": "virtiofsd", "version": "1.13.3", "byteLength": 456, "sha256": "b".repeat(64) }
        ]
    })
}

fn decode(
    value: &Value,
) -> Result<shared_types::sidecar_manifest::SidecarManifest, SidecarManifestError> {
    decode_sidecar_manifest(&serde_json::to_vec(value).unwrap(), SidecarArchitecture::X86_64Linux)
}

fn invalid_binary(field: &str, invalid: Value, expected: SidecarManifestError) {
    let mut value = fixture();
    value["binaries"][0][field] = invalid;
    assert_eq!(decode(&value).err(), Some(expected));
}

#[test]
fn sidecar_manifest_accepts_exact_two_binary_inventory() {
    let manifest = decode(&fixture()).unwrap();
    assert_eq!(manifest.arch(), SidecarArchitecture::X86_64Linux);
    assert_eq!(manifest.binaries().len(), 2);
    assert_eq!(manifest.binaries()[0].name(), SidecarName::CloudHypervisor);
    assert_eq!(manifest.binaries()[1].name(), SidecarName::Virtiofsd);
    assert_eq!(manifest.binaries()[0].version(), "52.0");
    assert_eq!(manifest.binaries()[1].byte_length(), 456);
    assert_eq!(manifest.binaries()[1].sha256(), "b".repeat(64));
}

#[test]
fn sidecar_manifest_refuses_wrong_architecture_and_schema() {
    let mut value = fixture();
    value["arch"] = json!("aarch64-linux");
    assert!(matches!(decode(&value), Err(SidecarManifestError::ArchitectureMismatch)));
    value["arch"] = json!("unknown-linux");
    assert!(matches!(decode(&value), Err(SidecarManifestError::Invalid)));
    value = fixture();
    value["schemaVersion"] = json!(2);
    assert!(matches!(decode(&value), Err(SidecarManifestError::UnsupportedSchema)));
}

#[test]
fn sidecar_manifest_refuses_missing_duplicate_and_unexpected_binaries() {
    let mut value = fixture();
    value["binaries"].as_array_mut().unwrap().pop();
    assert!(matches!(decode(&value), Err(SidecarManifestError::Invalid)));
    value = fixture();
    value["binaries"][1]["name"] = json!("cloud-hypervisor");
    assert!(matches!(decode(&value), Err(SidecarManifestError::InvalidInventory)));
    value = fixture();
    value["binaries"][0]["name"] = json!("passt");
    assert!(matches!(decode(&value), Err(SidecarManifestError::Invalid)));
    value = fixture();
    value["binaries"][0]["extra"] = json!(true);
    assert!(matches!(decode(&value), Err(SidecarManifestError::Invalid)));
}

#[test]
fn sidecar_manifest_bounds_bytes_versions_lengths_and_digests() {
    invalid_binary("version", json!("../outside"), SidecarManifestError::InvalidVersion);
    invalid_binary("byteLength", json!(0), SidecarManifestError::InvalidLength);
    invalid_binary(
        "byteLength",
        json!(MAX_SIDECAR_BINARY_BYTES + 1),
        SidecarManifestError::InvalidLength,
    );
    invalid_binary("sha256", json!("A".repeat(64)), SidecarManifestError::InvalidDigest);
    let oversized = vec![b' '; MAX_SIDECAR_MANIFEST_BYTES + 1];
    assert!(matches!(
        decode_sidecar_manifest(&oversized, SidecarArchitecture::X86_64Linux),
        Err(SidecarManifestError::TooLarge)
    ));
}
