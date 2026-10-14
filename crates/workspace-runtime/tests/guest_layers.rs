use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::guest_artifact::GuestArtifactPin;
use shared_types::microvm::GuestArchitecture;
use std::fs;
use std::sync::{Arc, Barrier};
use store::guest_layer_cache::{BaseViewInstall, GuestLayerCache, InstalledGuestLayer};
use workspace_runtime::guest_layers::{
    current_base_view, host_architecture, pinned_artifact, status, status_against_pin,
};
use workspace_runtime::user_layers;

const KERNEL_BYTES: &[u8] = b"kernel fixture";
const DISK_BYTES: &[u8] = b"base disk fixture";
const LAYER_BYTES: &[u8] = b"cli layer fixture";
const USER_LAYER_BYTES: &[u8] = b"user layer fixture";
const REBUILT_USER_LAYER_BYTES: &[u8] = b"rebuilt user layer fixture";
const TEST_REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_REVISION: &str = "abcdef0123456789abcdef0123456789abcdef01";
const LEGACY_ACTIVE_FILE: &str = "guest-layers/active-user-v1";
const INSTALLED_INDEX: &str = "guest-layers/installed-v2.json";
const STATUS_ARTIFACTS: [&str; 5] =
    ["base", "codex", "claude-code", "rust-toolchain", "nix-builder"];
const COMMITTED_PIN_COUNT: usize = 8;

#[test]
fn replacing_an_active_name_keeps_its_attached_digest_until_activation() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let old_source = root.path().join("old-source");
    let new_source = root.path().join("new-source");
    fs::write(&old_source, USER_LAYER_BYTES).expect("old source");
    fs::write(&new_source, REBUILT_USER_LAYER_BYTES).expect("new source");
    let name = "user:tools";
    let old_digest = digest(USER_LAYER_BYTES);
    let new_digest = digest(REBUILT_USER_LAYER_BYTES);
    cache
        .install(
            InstalledGuestLayer {
                name: name.to_owned(),
                sha256: old_digest.clone(),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &old_source,
        )
        .expect("old install");
    cache.activate_user("tools").expect("old activation");
    cache
        .install(
            InstalledGuestLayer {
                name: name.to_owned(),
                sha256: new_digest.clone(),
                bytes: REBUILT_USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &new_source,
        )
        .expect("replacement install");
    assert!(cache.activate_user("missing").is_err());
    assert_eq!(cache.installed_user().expect("installed").len(), 1);
    assert_eq!(cache.prune().expect("prune"), 0);
    let active =
        user_layers::verified_disk(root.path(), TEST_REVISION).expect("disk").expect("active");
    assert_eq!(active.sha256, digest_bytes(USER_LAYER_BYTES));
    assert_eq!(active.bytes, USER_LAYER_BYTES.len() as u64);
    let pending = user_layers::status(root.path()).expect("pending status");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].sha256.as_deref(), Some(old_digest.as_str()));
    cache.activate_user("tools").expect("new activation");
    let updated = user_layers::verified_disk(root.path(), TEST_REVISION)
        .expect("updated disk")
        .expect("active");
    assert_eq!(updated.sha256, digest_bytes(REBUILT_USER_LAYER_BYTES));
    assert_eq!(updated.bytes, REBUILT_USER_LAYER_BYTES.len() as u64);
}

#[test]
fn install_and_activation_bind_each_build_to_its_own_digest() {
    let root = tempfile::tempdir().expect("root");
    let first = root.path().join("first-source");
    let second = root.path().join("second-source");
    fs::write(&first, USER_LAYER_BYTES).expect("first source");
    fs::write(&second, REBUILT_USER_LAYER_BYTES).expect("second source");
    let cases = [(&first, USER_LAYER_BYTES), (&second, REBUILT_USER_LAYER_BYTES)];
    assert_eq!(fs::read_dir(root.path()).expect("sources").count(), cases.len());
    for (source, bytes) in cases {
        let cache = GuestLayerCache::new(root.path()).expect("cache");
        let expected = digest(bytes);
        let installed = cache
            .install_and_activate_user(
                "tools",
                InstalledGuestLayer {
                    name: "user:tools".to_owned(),
                    sha256: expected.clone(),
                    bytes: bytes.len() as u64,
                    nixpkgs_revision: Some(TEST_REVISION.to_owned()),
                },
                source,
            )
            .expect("install and activate");
        let installed_bytes = fs::read(installed).expect("installed object");
        assert_eq!(installed_bytes.as_slice(), bytes);
        let active = cache.active_user_layer().expect("active").expect("selection");
        assert_eq!(active.sha256, expected);
    }
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let before = cache.active_user_layer().expect("active").expect("selection");
    assert!(
        cache
            .install_and_activate_user(
                "tools",
                InstalledGuestLayer {
                    name: "user:tools".to_owned(),
                    sha256: digest(USER_LAYER_BYTES),
                    bytes: USER_LAYER_BYTES.len() as u64,
                    nixpkgs_revision: Some(TEST_REVISION.to_owned()),
                },
                &root.path().join("missing-source"),
            )
            .is_err()
    );
    assert_eq!(cache.active_user_layer().expect("active"), Some(before));
    let barrier = Arc::new(Barrier::new(cases.len()));
    let outcomes = std::thread::scope(|scope| {
        let handles = cases
            .iter()
            .map(|(source, bytes)| {
                let barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    let cache = GuestLayerCache::new(root.path()).expect("thread cache");
                    let expected = digest(bytes);
                    barrier.wait();
                    let path = cache
                        .install_and_activate_user(
                            "tools",
                            InstalledGuestLayer {
                                name: "user:tools".to_owned(),
                                sha256: expected.clone(),
                                bytes: bytes.len() as u64,
                                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
                            },
                            source,
                        )
                        .expect("concurrent install");
                    (expected, fs::read(path).expect("concurrent object"))
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(handles.len(), cases.len());
        handles.into_iter().map(|handle| handle.join().expect("build thread")).collect::<Vec<_>>()
    });
    assert_eq!(outcomes.len(), cases.len());
    for (expected, bytes) in &outcomes {
        assert_eq!(digest(bytes), expected.as_str());
    }
    let final_digest = cache.active_user_layer().expect("active").expect("selection").sha256;
    assert!(outcomes.iter().any(|(digest, _)| digest == &final_digest));
}

#[test]
fn rebuilding_migrates_a_legacy_active_name_without_inventing_its_revision() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let old_source = root.path().join("old-source");
    let new_source = root.path().join("new-source");
    fs::write(&old_source, USER_LAYER_BYTES).expect("old source");
    fs::write(&new_source, REBUILT_USER_LAYER_BYTES).expect("new source");
    cache
        .install(
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(USER_LAYER_BYTES),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &old_source,
        )
        .expect("old install");
    fs::write(
        root.path().join("guest-layers/installed-v1.json"),
        serde_json::json!({"version": 1, "layers": [{
            "name": "user:tools", "sha256": digest(USER_LAYER_BYTES),
            "bytes": USER_LAYER_BYTES.len()
        }]})
        .to_string(),
    )
    .expect("legacy index");
    fs::remove_file(root.path().join(INSTALLED_INDEX)).expect("remove new index");
    fs::write(root.path().join(LEGACY_ACTIVE_FILE), b"tools").expect("legacy selection");
    cache
        .install(
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(REBUILT_USER_LAYER_BYTES),
                bytes: REBUILT_USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &new_source,
        )
        .expect("replacement install");
    assert!(root.path().join(INSTALLED_INDEX).exists());
    let active = cache.active_user_layer().expect("active").expect("selection");
    assert_eq!(active.sha256, digest(USER_LAYER_BYTES));
    assert_eq!(active.nixpkgs_revision, None);
    assert!(matches!(
        user_layers::verified_disk(root.path(), TEST_REVISION),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::UserLayerBaseIncompatible,
        })
    ));
}

#[test]
fn user_layer_revision_is_persisted_and_mismatched_base_is_refused() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, USER_LAYER_BYTES).expect("source");
    cache
        .install_and_activate_user(
            "tools",
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(USER_LAYER_BYTES),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &source,
        )
        .expect("install");
    let reopened = GuestLayerCache::new(root.path()).expect("reopen");
    let active = reopened.active_user_layer().expect("active").expect("selection");
    assert_eq!(active.nixpkgs_revision.as_deref(), Some(TEST_REVISION));
    assert!(matches!(
        user_layers::verified_disk(root.path(), OTHER_REVISION),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::UserLayerBaseIncompatible,
        })
    ));
    assert!(user_layers::verified_disk(root.path(), TEST_REVISION).expect("compatible").is_some());
}

#[test]
fn removal_commits_selection_and_installed_layers_in_one_index() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, USER_LAYER_BYTES).expect("source");
    cache
        .install_and_activate_user(
            "tools",
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(USER_LAYER_BYTES),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &source,
        )
        .expect("install");
    let stale_pin = root.path().join("guest-layers/active-user-v2");
    fs::write(
        &stale_pin,
        serde_json::json!({
            "version": 1, "name": "tools", "sha256": digest(USER_LAYER_BYTES),
            "bytes": USER_LAYER_BYTES.len()
        })
        .to_string(),
    )
    .expect("stale pin");
    assert_eq!(cache.installed_user().expect("installed before removal").len(), 1);
    assert!(cache.active_user_layer().expect("active before removal").is_some());
    cache.remove_user("tools").expect("remove");
    assert!(stale_pin.exists());
    let index: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join(INSTALLED_INDEX)).expect("index"))
            .expect("json");
    assert_eq!(index["version"], 2);
    assert_eq!(index["layers"].as_array().expect("layers").len(), 0);
    assert!(index["active_user"].is_null());
    let reopened = GuestLayerCache::new(root.path()).expect("reopen");
    assert!(reopened.active_user_layer().expect("active").is_none());
}

#[test]
fn user_layer_activation_and_removal_are_global_and_digest_pinned() {
    let root = tempfile::tempdir().expect("root");
    assert!(user_layers::status(root.path()).expect("empty").is_empty());
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("user-source");
    fs::write(&source, USER_LAYER_BYTES).expect("source");
    cache
        .install(
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(USER_LAYER_BYTES),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &source,
        )
        .expect("install");
    let initial = user_layers::status(root.path()).expect("status");
    assert_eq!(initial.len(), 1);
    assert!(initial[0].installed && !initial[0].active && initial[0].unverified);
    let active = user_layers::activate(root.path(), "tools").expect("activate");
    assert!(active.active && active.installed && active.unverified);
    let disk =
        user_layers::verified_disk(root.path(), TEST_REVISION).expect("disk").expect("active disk");
    assert_eq!(disk.name, "user");
    assert_eq!(disk.bytes, USER_LAYER_BYTES.len() as u64);
    fs::write(disk.path, b"tampered").expect("tamper");
    let corrupt = user_layers::status(root.path()).expect("corrupt status");
    assert_eq!(corrupt.len(), 1);
    assert!(corrupt[0].corrupt && !corrupt[0].installed && corrupt[0].active);
    assert!(matches!(
        user_layers::verified_disk(root.path(), TEST_REVISION),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    assert!(matches!(
        user_layers::activate(root.path(), "tools"),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    user_layers::remove(root.path(), "tools").expect("remove");
    assert!(user_layers::status(root.path()).expect("removed").is_empty());
    assert!(user_layers::verified_disk(root.path(), TEST_REVISION).expect("inactive").is_none());
}

#[test]
fn missing_user_layer_actions_are_typed_unavailable() {
    let root = tempfile::tempdir().expect("root");
    assert!(matches!(
        user_layers::activate(root.path(), "missing"),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    assert!(matches!(
        user_layers::remove(root.path(), "missing"),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
}

#[test]
fn named_user_layers_share_one_active_slot() {
    const NAMES: [&str; 2] = ["first", "second"];
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, USER_LAYER_BYTES).expect("source");
    for name in NAMES {
        cache
            .install(
                InstalledGuestLayer {
                    name: format!("user:{name}"),
                    sha256: digest(USER_LAYER_BYTES),
                    bytes: USER_LAYER_BYTES.len() as u64,
                    nixpkgs_revision: Some(TEST_REVISION.to_owned()),
                },
                &source,
            )
            .expect("install");
    }
    let installed = cache.installed_user().expect("installed");
    assert_eq!(installed.len(), NAMES.len());
    user_layers::activate(root.path(), NAMES[0]).expect("first");
    user_layers::activate(root.path(), NAMES[1]).expect("second");
    let statuses = user_layers::status(root.path()).expect("status");
    assert_eq!(statuses.len(), installed.len());
    assert_eq!(statuses.iter().filter(|status| status.active).count(), 1);
    assert_eq!(statuses.iter().find(|status| status.active).expect("active").name, NAMES[1]);
    user_layers::remove(root.path(), NAMES[0]).expect("remove inactive");
    let remaining = user_layers::status(root.path()).expect("remaining");
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0].active);
    assert_eq!(remaining[0].name, NAMES[1]);
}

#[test]
fn published_pins_report_uninstalled_layers_in_empty_data_directory() {
    const ARCHITECTURES: [GuestArchitecture; 2] =
        [GuestArchitecture::X86_64, GuestArchitecture::Aarch64];
    const PINNED_ARTIFACTS: [&str; 4] = ["base", "codex", "claude-code", "rust-toolchain"];
    let pin_count = include_str!("../src/guest_image_pins.txt").lines().count();
    assert_eq!(pin_count, COMMITTED_PIN_COUNT);
    assert_eq!(pin_count, ARCHITECTURES.len() * PINNED_ARTIFACTS.len());
    for architecture in ARCHITECTURES {
        for artifact in PINNED_ARTIFACTS {
            let pin = pinned_artifact(architecture, artifact).expect("published pin");
            assert!(pin.manifest_bytes() > 0);
        }
    }
    let root = tempfile::tempdir().expect("root");
    let statuses = status(root.path()).expect("uninstalled status");
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
    assert_eq!(
        statuses.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        STATUS_ARTIFACTS.to_vec()
    );
    assert!(statuses.iter().all(|entry| !entry.installed && !entry.corrupt));
}

#[test]
fn absent_builder_pins_are_typed_unavailable_on_both_architectures() {
    const ARCHITECTURES: [GuestArchitecture; 2] =
        [GuestArchitecture::X86_64, GuestArchitecture::Aarch64];
    assert_eq!(include_str!("../src/guest_image_pins.txt").lines().count(), COMMITTED_PIN_COUNT);
    for architecture in ARCHITECTURES {
        assert!(matches!(
            pinned_artifact(architecture, "nix-builder"),
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        ));
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn digest_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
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
                nixpkgs_revision: None,
            },
            &layer_source,
        )
        .expect("layer");
    (cache, pin)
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
        nixpkgs_revision: None,
    };
    let object = cache.install(layer, &source).expect("install");
    fs::write(&object, vec![b'x'; bytes.len()]).expect("corrupt object");
    let statuses = status(root.path()).expect("status");
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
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
    assert_eq!(current.len(), STATUS_ARTIFACTS.len());
    assert_eq!(
        current.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        STATUS_ARTIFACTS.to_vec()
    );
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
