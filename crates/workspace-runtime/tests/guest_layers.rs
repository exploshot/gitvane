use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error};
use shared_types::guest_artifact::GuestArtifactPin;
use shared_types::microvm::GuestArchitecture;
use std::fs;
use store::guest_layer_cache::{BaseViewInstall, GuestLayerCache, InstalledGuestLayer};
use workspace_runtime::guest_layers::{
    current_base_view, host_architecture, layer_name_for_digest_against_pin, pinned_artifact,
    status, status_against_pin,
};

const KERNEL_BYTES: &[u8] = b"kernel fixture";
const DISK_BYTES: &[u8] = b"base disk fixture";
const LAYER_BYTES: &[u8] = b"cli layer fixture";

#[test]
fn published_pins_report_uninstalled_layers_in_empty_data_directory() {
    const ARCHITECTURES: [GuestArchitecture; 2] =
        [GuestArchitecture::X86_64, GuestArchitecture::Aarch64];
    const ARTIFACTS: [&str; 4] = ["base", "codex", "claude-code", "rust-toolchain"];
    const EXPECTED_PINS: usize = ARCHITECTURES.len() * ARTIFACTS.len();
    assert_eq!(include_str!("../src/guest_image_pins.txt").lines().count(), EXPECTED_PINS);
    for architecture in ARCHITECTURES {
        for artifact in ARTIFACTS {
            let pin = pinned_artifact(architecture, artifact).expect("published pin");
            assert!(pin.manifest_bytes() > 0);
        }
    }
    let root = tempfile::tempdir().expect("root");
    let statuses = status(root.path()).expect("uninstalled status");
    assert_eq!(statuses.len(), ARTIFACTS.len());
    assert!(statuses.iter().all(|entry| !entry.installed && !entry.corrupt));
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn fixture_manifest(architecture: GuestArchitecture) -> Vec<u8> {
    let arch = match architecture {
        GuestArchitecture::Aarch64 => "aarch64-linux",
        GuestArchitecture::X86_64 => "x86_64-linux",
    };
    let layers: Vec<_> = [("codex", "/dev/vdc"), ("claude-code", "/dev/vdd"), ("rust-toolchain", "/dev/vde")]
        .into_iter().map(|(name, device)| serde_json::json!({
            "name": name, "version": "1", "sha256": digest(LAYER_BYTES),
            "uncompressedBytes": LAYER_BYTES.len(), "shippedBytes": LAYER_BYTES.len(),
            "mountPoint": format!("/run/gitvane/layers/{name}"), "device": device, "format": "squashfs"
        })).collect();
    serde_json::to_vec(&serde_json::json!({
        "arch": arch, "format": "squashfs", "kernelSha256": digest(KERNEL_BYTES),
        "kernelBytes": KERNEL_BYTES.len(),
        "rootfsSha256": digest(DISK_BYTES), "rootfsUncompressedBytes": DISK_BYTES.len(),
        "rootfsShippedBytes": DISK_BYTES.len(), "layers": layers
    }))
    .expect("manifest")
}

fn fixture_pin(manifest: &[u8]) -> GuestArtifactPin {
    GuestArtifactPin::new(
        &format!("ghcr.io/exploshot/gitvane-agent-guest@sha256:{}", digest(b"oci fixture")),
        &digest(manifest),
        manifest.len() as u64,
    )
    .expect("pin")
}

fn fixture_view(
    root: &std::path::Path,
    architecture: GuestArchitecture,
) -> (GuestLayerCache, GuestArtifactPin) {
    let cache = GuestLayerCache::new(root).expect("cache");
    let manifest = fixture_manifest(architecture);
    let pin = fixture_pin(&manifest);
    let staged = cache.staging(pin.oci_digest()).expect("staging").path().to_path_buf();
    for (name, bytes) in [
        ("manifest.json", manifest.as_slice()),
        ("kernel", KERNEL_BYTES),
        ("rootfs.squashfs", DISK_BYTES),
    ] {
        fs::write(staged.join(name), bytes).expect("staged file");
    }
    cache
        .install_base_view(BaseViewInstall {
            data_dir: root,
            staged: &staged,
            manifest_digest: &digest(&manifest),
            manifest_bytes: manifest.len() as u64,
            kernel_digest: &digest(KERNEL_BYTES),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            disk_digest: &digest(DISK_BYTES),
            disk_bytes: DISK_BYTES.len() as u64,
        })
        .expect("view");
    let layer_source = root.join("layer-source");
    fs::write(&layer_source, LAYER_BYTES).expect("layer source");
    cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: digest(LAYER_BYTES),
                bytes: LAYER_BYTES.len() as u64,
            },
            &layer_source,
        )
        .expect("layer");
    (cache, pin)
}

#[test]
fn declared_layer_digest_resolves_only_from_verified_base_manifest() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (_cache, pin) = fixture_view(root.path(), architecture);
    let known = format!("sha256:{}", digest(LAYER_BYTES));
    assert_eq!(
        layer_name_for_digest_against_pin(root.path(), architecture, &pin, &known)
            .expect("declared layer"),
        "codex"
    );
    let unknown = format!("sha256:{}", digest(b"not a guest layer"));
    assert!(matches!(
        layer_name_for_digest_against_pin(root.path(), architecture, &pin, &unknown),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })
    ));
}

#[test]
fn status_reports_corrupt_indexed_layer() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    let bytes = b"cached layer";
    fs::write(&source, bytes).expect("source");
    let layer = InstalledGuestLayer {
        name: "codex".to_owned(),
        sha256: format!("{:x}", Sha256::digest(bytes)),
        bytes: bytes.len() as u64,
    };
    let object = cache.install(layer, &source).expect("install");
    fs::write(&object, vec![b'x'; bytes.len()]).expect("corrupt object");
    let statuses = status(root.path()).expect("status");
    assert_eq!(statuses.len(), 4);
    let codex = statuses.iter().find(|entry| entry.name == "codex").expect("codex");
    assert!(!codex.installed);
    assert!(codex.corrupt);
}

#[test]
fn corrupt_kernel_requires_base_refetch() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, pin) = fixture_view(root.path(), architecture);
    assert!(current_base_view(&cache, architecture, &pin).expect("current view").0.is_some());
    fs::write(root.path().join("guest-image/kernel"), b"corrupt kernel").expect("corrupt kernel");
    assert!(current_base_view(&cache, architecture, &pin).expect("refetch required").0.is_none());
}

#[test]
fn status_requires_current_usable_pinned_view() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, pin) = fixture_view(root.path(), architecture);
    let current = status_against_pin(root.path(), architecture, &pin).expect("current status");
    assert_eq!(current.len(), 4);
    assert!(current.iter().find(|entry| entry.name == "base").expect("base").installed);
    assert!(current.iter().find(|entry| entry.name == "codex").expect("codex").installed);

    let stale_pin = fixture_pin(b"next pinned manifest");
    let outdated =
        status_against_pin(root.path(), architecture, &stale_pin).expect("outdated status");
    assert_eq!(outdated.len(), current.len());
    assert!(outdated.iter().all(|entry| !entry.installed && !entry.corrupt));

    fs::write(root.path().join("guest-image/kernel"), b"corrupt kernel").expect("corrupt kernel");
    let corrupt = status_against_pin(root.path(), architecture, &pin).expect("corrupt status");
    assert_eq!(corrupt.len(), current.len());
    let base = corrupt.iter().find(|entry| entry.name == "base").expect("base");
    assert!(!base.installed);
    assert!(base.corrupt);
    assert!(corrupt.iter().all(|entry| !entry.installed));

    fs::write(root.path().join("guest-image/kernel"), KERNEL_BYTES).expect("restore kernel");
    let object = cache.object_path(&digest(LAYER_BYTES)).expect("layer object");
    fs::write(object, b"corrupt layer bytes").expect("corrupt object");
    let layer_corrupt = status_against_pin(root.path(), architecture, &pin).expect("layer status");
    assert_eq!(layer_corrupt.len(), current.len());
    let codex = layer_corrupt.iter().find(|entry| entry.name == "codex").expect("codex");
    assert!(!codex.installed);
    assert!(codex.corrupt);
    assert!(layer_corrupt.iter().find(|entry| entry.name == "base").expect("base").installed);
}
