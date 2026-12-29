use sha2::Digest;
use sha2::Sha256;
use shared_errors::AgentRunError;
use shared_errors::Error;
use shared_errors::GuestFetchFailure;
use shared_errors::MicroVmRefusal;
use shared_errors::MicroVmStage;
use shared_types::guest_artifact::GuestArtifactPin;
use shared_types::guest_artifact::GuestLayerFetch;
use shared_types::guest_artifact::GuestLayerFetchFuture;
use shared_types::microvm::GuestArchitecture;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use std::sync::Arc;
use std::sync::Barrier;
#[cfg(debug_assertions)]
use std::sync::atomic::AtomicBool;
#[cfg(debug_assertions)]
use std::sync::atomic::Ordering;

use store::guest_layer_cache::BaseViewInstall;
use store::guest_layer_cache::GuestLayerCache;
use store::guest_layer_cache::GuestLayerStaging;
use store::guest_layer_cache::InstalledGuestLayer;
use workspace_runtime::guest_layers::current_base_view;
use workspace_runtime::guest_layers::fetch;
use workspace_runtime::guest_layers::host_architecture;
use workspace_runtime::guest_layers::layer_name_for_digest_against_pin;
use workspace_runtime::guest_layers::pinned_artifact;
use workspace_runtime::guest_layers::refuse_outdated_antigravity_guest;
use workspace_runtime::guest_layers::require_antigravity_tunnel;
use workspace_runtime::guest_layers::require_tunnel_layer;
use workspace_runtime::guest_layers::status;
use workspace_runtime::guest_layers::status_against_pin;
use workspace_runtime::user_layers;

#[path = "../src/guest_pin_records.rs"]
mod guest_pin_records;

const KERNEL_BYTES: &[u8] = b"kernel fixture";
const DISK_BYTES: &[u8] = b"base disk fixture";
const LAYER_BYTES: &[u8] = b"cli layer fixture";
const USER_LAYER_BYTES: &[u8] = b"user layer fixture";
const REBUILT_USER_LAYER_BYTES: &[u8] = b"rebuilt user layer fixture";
const TEST_REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_REVISION: &str = "abcdef0123456789abcdef0123456789abcdef01";
const LEGACY_ACTIVE_FILE: &str = "guest-layers/active-user-v1";
const INSTALLED_INDEX: &str = "guest-layers/installed-v2.json";
const STATUS_ARTIFACTS: [&str; 6] =
    ["base", "codex", "claude-code", "rust-toolchain", "nix-builder", "antigravity"];
const COMMITTED_PIN_COUNT: usize = 12;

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
    let root_path = root.path();
    let outcomes = std::thread::scope(|scope| {
        let handles = cases
            .iter()
            .map(|(source, bytes)| {
                let barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    let cache = GuestLayerCache::new(root_path).expect("thread cache");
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
        user_layers::verified_attachment(root.path(), TEST_REVISION),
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
        user_layers::verified_attachment(root.path(), OTHER_REVISION),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::UserLayerBaseIncompatible,
        })
    ));
    assert!(
        user_layers::verified_attachment(root.path(), TEST_REVISION).expect("compatible").is_some()
    );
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

struct FailingFetcher;

impl GuestLayerFetch<GuestLayerStaging> for FailingFetcher {
    fn fetch<'a>(
        &'a self,
        _pin: &'a GuestArtifactPin,
        _name: &'a str,
        staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        Box::pin(async move {
            fs::write(staging.path().join("manifest.json"), LAYER_BYTES).expect("staged download");
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        })
    }
}

#[tokio::test]
async fn failed_fetch_removes_its_staged_bytes() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let pin = pinned_artifact(architecture, "base").expect("pin");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let staging = cache.staging(pin.oci_digest()).expect("staging");
    let staged = staging.path().to_path_buf();
    drop(staging);
    assert!(fetch(root.path(), "base", &FailingFetcher).await.is_err());
    assert!(!staged.exists());
}

#[test]
fn removing_base_does_not_trust_cached_optional_layer_as_pinned() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, pin) = fixture_view(root.path(), architecture);
    assert_eq!(cache.remove("base").expect("remove base"), 1);
    let statuses = status_against_pin(root.path(), architecture, &pin).expect("status");
    assert!(statuses.len() >= 3);
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
    let base = statuses.iter().find(|entry| entry.name == "base").expect("base");
    assert!(!base.installed);
    let codex = statuses.iter().find(|entry| entry.name == "codex").expect("codex");
    let codex_pin = pinned_artifact(architecture, "codex").expect("codex pin");
    assert_eq!(codex.pinned_digest, codex_pin.oci_digest());
    assert!(!codex.installed);
    assert!(codex.corrupt);
    assert_eq!(codex.installed_bytes, Some(LAYER_BYTES.len() as u64));
}

#[test]
fn pin_parser_rejects_missing_architecture() {
    let committed = include_str!("../src/guest_image_pins.txt");
    assert_eq!(committed.lines().count(), COMMITTED_PIN_COUNT);
    let full = guest_pin_records::parse(committed, Some(guest_pin_records::RELEASE_REPOSITORY))
        .expect("committed pins");
    assert_eq!(full.repository, guest_pin_records::RELEASE_REPOSITORY);
    assert_eq!(full.records.len(), COMMITTED_PIN_COUNT);
    for record in full.records {
        assert!(guest_pin_records::ARCHITECTURES.contains(&record.architecture));
        assert!(guest_pin_records::ARTIFACTS.contains(&record.artifact));
        assert!(record.reference.starts_with(guest_pin_records::RELEASE_REPOSITORY));
        assert_eq!(record.manifest_digest.len(), 64);
        assert!(record.manifest_bytes > 0);
    }
    for architecture in ["x86_64-linux", "aarch64-linux"] {
        let partial = committed
            .lines()
            .filter(|line| line.starts_with(&format!("{architecture}/")))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(partial.lines().count(), STATUS_ARTIFACTS.len());
        assert!(guest_pin_records::parse(&partial, None).is_err());
    }
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "requires GITVANE_DEV_GUEST_IMAGE_PINS in the release test build"]
fn release_build_ignores_invalid_dev_override() {
    assert!(
        std::env::var_os("GITVANE_DEV_GUEST_IMAGE_PINS")
            .is_some_and(|path| !std::path::Path::new(&path).exists())
    );
    assert!(option_env!("GITVANE_DEV_GUEST_REPOSITORY").is_none());
    assert_eq!(
        include_str!(concat!(env!("OUT_DIR"), "/guest_image_pins.txt")),
        include_str!("../src/guest_image_pins.txt")
    );
}

#[cfg(debug_assertions)]
struct DevPinFetcher {
    seen: AtomicBool,
}

#[cfg(debug_assertions)]
impl GuestLayerFetch<GuestLayerStaging> for DevPinFetcher {
    fn fetch<'a>(
        &'a self,
        pin: &'a GuestArtifactPin,
        name: &'a str,
        _staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        assert_eq!(name, "base");
        assert!(pin.is_dev());
        assert_eq!(pin.registry_origin(), "https://dev.invalid");
        assert_eq!(pin.repository_path(), "gitvane-guest");
        self.seen.store(true, Ordering::SeqCst);
        Box::pin(async {
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        })
    }
}

#[cfg(debug_assertions)]
#[tokio::test]
#[ignore = "requires GITVANE_DEV_GUEST_IMAGE_PINS in the debug test build"]
async fn debug_override_embeds_and_fetches_dev_pins() {
    let expected = include_str!("fixtures/dev_guest_image_pins.txt");
    assert_eq!(expected.lines().count(), COMMITTED_PIN_COUNT);
    assert_eq!(include_str!(concat!(env!("OUT_DIR"), "/guest_image_pins.txt")), expected);
    assert_eq!(option_env!("GITVANE_DEV_GUEST_REPOSITORY"), Some("dev.invalid/gitvane-guest"));
    let architectures = [GuestArchitecture::X86_64, GuestArchitecture::Aarch64];
    assert_eq!(architectures.len() * STATUS_ARTIFACTS.len(), expected.lines().count());
    for architecture in architectures {
        for artifact in STATUS_ARTIFACTS {
            assert!(pinned_artifact(architecture, artifact).expect("dev pin").is_dev());
        }
    }
    let root = tempfile::tempdir().expect("root");
    let fetcher = DevPinFetcher { seen: AtomicBool::new(false) };
    assert!(matches!(
        fetch(root.path(), "base", &fetcher).await,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerUnavailable, .. })
    ));
    assert!(fetcher.seen.load(Ordering::SeqCst));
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

#[test]
fn an_antigravity_guest_part_without_the_tunnel_is_refused() {
    let layers = |version: &str| {
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fixture_manifest(GuestArchitecture::Aarch64)).expect("json");
        manifest["layers"][0]["name"] = "antigravity".into();
        manifest["layers"][0]["version"] = version.into();
        shared_types::guest_manifest::decode_guest_manifest(
            &serde_json::to_vec(&manifest).expect("manifest"),
        )
        .expect("decoded")
    };
    require_tunnel_layer(layers("1.6.2+tunnel").layers()).expect("tunnel");
    for outdated in ["1.6.2", "1.6.2+files"] {
        let refused = require_tunnel_layer(layers(outdated).layers());
        assert!(
            matches!(
                refused,
                Err(Error::AgentRun { reason: AgentRunError::AntigravityGuestOutdated })
            ),
            "{refused:?}"
        );
    }
    assert!(require_tunnel_layer(&[]).is_err());
    let data_dir = tempfile::tempdir().expect("data directory");
    refuse_outdated_antigravity_guest(data_dir.path()).expect("nothing installed yet");
    let missing = require_antigravity_tunnel(data_dir.path());
    assert!(
        matches!(missing, Err(Error::AgentRun { reason: AgentRunError::AntigravityGuestOutdated })),
        "{missing:?}"
    );
}

fn fixture_pin(manifest: &[u8]) -> GuestArtifactPin {
    GuestArtifactPin::new(
        &format!("ghcr.io/exploshot/gitvane-guest@sha256:{}", digest(b"oci fixture")),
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

#[tokio::test]
async fn status_reports_corrupt_indexed_layer() {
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
    fs::set_permissions(&object, fs::Permissions::from_mode(0o600)).expect("writable object");
    fs::write(&object, vec![b'x'; bytes.len()]).expect("corrupt object");
    let statuses = status(root.path()).await.expect("status");
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
    let codex = statuses.iter().find(|entry| entry.name == "codex").expect("codex");
    assert!(!codex.installed);
    assert!(codex.corrupt);
}

#[test]
fn older_base_pin_is_reported_as_missing() {
    let root = tempfile::tempdir().expect("data");
    let architecture = host_architecture().expect("architecture");
    let (_cache, pin) = fixture_view(root.path(), architecture);
    assert_ne!(
        pin.manifest_sha256(),
        pinned_artifact(architecture, "base").unwrap().manifest_sha256()
    );
    assert!(matches!(
        workspace_runtime::guest_layers::base_manifest(root.path()),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerUnavailable, .. })
    ));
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

struct DroppedConnection;

impl GuestLayerFetch<GuestLayerStaging> for DroppedConnection {
    fn fetch<'a>(
        &'a self,
        _pin: &'a GuestArtifactPin,
        _name: &'a str,
        staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        let written = fs::write(staging.path().join("rootfs.squashfs.part"), DISK_BYTES);
        Box::pin(async move {
            written.expect("partial download");
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::Unreachable),
            })
        })
    }
}

#[tokio::test]
async fn a_dropped_connection_keeps_the_partial_download_until_the_cache_is_cleaned() {
    let root = tempfile::tempdir().expect("temporary directory");
    let architecture = host_architecture().expect("architecture");
    let pin = pinned_artifact(architecture, "base").expect("pin");
    assert!(fetch(root.path(), "base", &DroppedConnection).await.is_err());
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let staged = cache.staging(pin.oci_digest()).expect("staging");
    let partial = staged.path().join("rootfs.squashfs.part");
    assert!(partial.exists());
    drop(staged);
    cache.prune().expect("prune");
    assert!(!partial.exists());
}
