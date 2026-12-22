use agents::microvm::session::ResourceLimits;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use store::guest_layer_cache::{
    BaseViewInstall, GUEST_DISK_FILE_MODE, GuestLayerCache, GuestLayerStaging,
    guest_disk_is_read_only,
};
use workspace_runtime::agent_run_microvm::{MicroVmBundle, configured_resource_limits};

#[cfg(target_os = "linux")]
use agents::microvm::linux::SidecarOwnerPolicy;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;

const KERNEL_BYTES: &[u8] = b"fixture-kernel";
const NIXPKGS_REVISION: &str = "11707dc2f618dd54ca8739b309ec4fc024de578b";

const DISK_BYTES: &[u8] = b"fixture-rootfs";
const SUBSTITUTED_KERNEL_BYTES: &[u8] = b"substituted-kernel";
const SUBSTITUTED_DISK_BYTES: &[u8] = b"substituted-rootfs";
#[cfg(target_os = "linux")]
const SIDECAR_BYTES: &[u8] = b"#!/bin/sh\nexit 0\n";

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn fixture_manifest_bytes() -> Vec<u8> {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
    let manifest = serde_json::json!({
        "arch": arch,
        // see NGG-1793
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
        ],
    });
    serde_json::to_vec(&manifest).expect("manifest json")
}

fn trusted_fixture_digest() -> String {
    digest(&fixture_manifest_bytes())
}

fn locate_fixture(resource: &Path, app_data: &Path) -> shared_errors::Result<MicroVmBundle> {
    locate_fixture_with_limits(resource, app_data, configured_resource_limits()?)
}

fn locate_fixture_with_limits(
    resource: &Path,
    app_data: &Path,
    limits: ResourceLimits,
) -> shared_errors::Result<MicroVmBundle> {
    #[cfg(target_os = "linux")]
    {
        let owner = fs::metadata(resource.join("sidecars/virtiofsd"))
            .map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::MissingSidecar,
            })?
            .uid();
        MicroVmBundle::locate_with_trusted_sidecar_owner_for_test(
            resource,
            app_data,
            limits,
            &trusted_fixture_digest(),
            SidecarOwnerPolicy::trusted_fixture_owner(owner),
        )
    }
    #[cfg(not(target_os = "linux"))]
    MicroVmBundle::locate_with_trusted_manifest_for_test(
        resource,
        app_data,
        limits,
        &trusted_fixture_digest(),
    )
}

fn stage_file(staging: &GuestLayerStaging, name: &str, bytes: &[u8]) {
    use std::io::Write;

    let file_digest = digest(bytes);
    let (mut file, offset) = staging.open_partial(name, bytes.len() as u64).expect("partial");
    assert_eq!(offset, 0);
    file.write_all(bytes).expect("staged file");
    file.sync_all().expect("sync staged file");
    drop(file);
    assert!(staging.complete_partial(name, &file_digest, bytes.len() as u64).expect("complete"));
}

fn staged_fixture(resource: &Path, app_data: &Path) -> PathBuf {
    let cache = GuestLayerCache::new(app_data).expect("cache");
    let manifest = fixture_manifest_bytes();
    let staging = cache.staging(&trusted_fixture_digest()).expect("staging");
    stage_file(&staging, "kernel", KERNEL_BYTES);
    stage_file(&staging, "rootfs.squashfs", DISK_BYTES);
    stage_file(&staging, "manifest.json", &manifest);
    #[cfg(not(target_os = "linux"))]
    let _ = resource;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
        let sidecars = resource.join("sidecars");
        fs::create_dir_all(&sidecars).expect("sidecars directory");
        for name in ["cloud-hypervisor", "virtiofsd"] {
            let path = sidecars.join(name);
            fs::write(&path, SIDECAR_BYTES).expect("sidecar");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).expect("sidecar mode");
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
    staging.path().to_path_buf()
}

fn try_install_fixture_base(
    cache: &GuestLayerCache,
    app_data: &Path,
    staged: &Path,
) -> shared_errors::Result<()> {
    let manifest = fixture_manifest_bytes();
    cache.install_base_view(BaseViewInstall {
        data_dir: app_data,
        staged,
        manifest_digest: &trusted_fixture_digest(),
        manifest_bytes: manifest.len() as u64,
        kernel_digest: &digest(KERNEL_BYTES),
        kernel_bytes: KERNEL_BYTES.len() as u64,
        disk_digest: &digest(DISK_BYTES),
        disk_bytes: DISK_BYTES.len() as u64,
    })
}

fn install_fixture_base(cache: &GuestLayerCache, app_data: &Path, staged: &Path) {
    try_install_fixture_base(cache, app_data, staged).expect("base view");
}

fn fixture(resource: &Path, app_data: &Path) -> PathBuf {
    let staged = staged_fixture(resource, app_data);
    let cache = GuestLayerCache::new(app_data).expect("cache");
    install_fixture_base(&cache, app_data, &staged);
    app_data.join("guest-image")
}

fn substitute_base_disk(guest: &Path, bytes: &[u8]) {
    let disk = guest.join("rootfs.squashfs");
    assert!(guest_disk_is_read_only(fs::metadata(&disk).expect("base disk").permissions().mode()));
    let replacement = guest.join("replacement-rootfs.squashfs");
    fs::write(&replacement, bytes).expect("replacement disk");
    fs::set_permissions(&replacement, fs::Permissions::from_mode(GUEST_DISK_FILE_MODE))
        .expect("replacement mode");
    fs::rename(&replacement, &disk).expect("substitute disk");
    assert!(guest_disk_is_read_only(
        fs::metadata(&disk).expect("substituted disk").permissions().mode()
    ));
}

#[test]
fn bundle_refuses_substituted_manifest_with_matching_guest_layers() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    let guest = fixture(&resource, &app_data);
    let trusted_digest = trusted_fixture_digest();
    fs::write(guest.join("kernel"), SUBSTITUTED_KERNEL_BYTES).expect("substitute kernel");
    substitute_base_disk(&guest, SUBSTITUTED_DISK_BYTES);
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fixture_manifest_bytes()).expect("fixture manifest");
    manifest["kernelSha256"] = serde_json::json!(digest(SUBSTITUTED_KERNEL_BYTES));
    manifest["kernelBytes"] = serde_json::json!(SUBSTITUTED_KERNEL_BYTES.len());
    manifest["rootfsSha256"] = serde_json::json!(digest(SUBSTITUTED_DISK_BYTES));
    manifest["rootfsUncompressedBytes"] = serde_json::json!(SUBSTITUTED_DISK_BYTES.len());
    manifest["rootfsShippedBytes"] = serde_json::json!(SUBSTITUTED_DISK_BYTES.len());
    fs::write(guest.join("manifest.json"), serde_json::to_vec(&manifest).expect("manifest json"))
        .expect("substitute manifest");
    let result = MicroVmBundle::locate_with_trusted_manifest_for_test(
        &resource,
        &app_data,
        configured_resource_limits().expect("limits"),
        &trusted_digest,
    );
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        })
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_bundle_refuses_system_volume_scratch_without_external_setting() {
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const CHILD: &str = "GITVANE_MAC_SCRATCH_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let result = Command::new(std::env::current_exe().expect("test executable"))
            .arg("mac_bundle_refuses_system_volume_scratch_without_external_setting")
            .arg("--nocapture")
            .env_remove(SETTING)
            .env(CHILD, "1")
            .status()
            .expect("child result");
        assert!(result.success());
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("resource path");
    let app_data = resource.join("app-data");
    fixture(&resource, &app_data);
    assert!(matches!(
        locate_fixture(&resource, &app_data),
        Err(Error::MicroVmRefused {
            reason: shared_errors::MicroVmRefusal::ScratchRootMissing,
            ..
        })
    ));
    assert!(!app_data.join("microvm-scratch").exists());
}

#[test]
fn bundle_accepts_only_a_private_bounded_external_scratch_root() {
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const CHILD: &str = "GITVANE_SCRATCH_SETTING_CHILD";
    const MAX_PATH_BYTES: usize = 4096;
    if let Some(expected) = std::env::var_os(CHILD) {
        let root = tempfile::tempdir().expect("root");
        let resource = root.path().canonicalize().expect("resource path");
        let app_data = resource.join("app-data");
        fixture(&resource, &app_data);
        let located = locate_fixture(&resource, &app_data);
        if expected == std::ffi::OsStr::new("valid") && cfg!(target_os = "linux") {
            assert!(located.is_ok());
            assert!(!app_data.join("microvm-scratch").exists());
        } else {
            assert!(matches!(
                located,
                Err(Error::MicroVmRefused {
                    reason: shared_errors::MicroVmRefusal::ScratchRootInvalid,
                    ..
                })
            ));
        }
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let private = root_path.join("external-scratch");
    fs::create_dir(&private).expect("external root");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).expect("private root");
    let linked = root_path.join("linked-scratch");
    std::os::unix::fs::symlink(&private, &linked).expect("linked root");
    let cases = [
        (private.as_os_str().to_owned(), "valid"),
        (std::ffi::OsString::from("relative"), "invalid"),
        (linked.as_os_str().to_owned(), "invalid"),
        (std::ffi::OsString::from(format!("/{}", "a".repeat(MAX_PATH_BYTES))), "invalid"),
    ];
    for (setting, expected) in cases {
        let result = Command::new(std::env::current_exe().expect("test executable"))
            .arg("bundle_accepts_only_a_private_bounded_external_scratch_root")
            .arg("--nocapture")
            .env(SETTING, setting)
            .env(CHILD, expected)
            .status()
            .expect("child result");
        assert!(result.success());
    }
}

#[test]
fn bundle_refuses_missing_or_invalid_artifacts() {
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const CHILD: &str = "GITVANE_ARTIFACT_CHILD";
    const TEST_NAME: &str = "agent_run_microvm::bundle_refuses_missing_or_invalid_artifacts";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .arg(TEST_NAME)
            .arg("--exact")
            .arg("--nocapture")
            .env_remove(SETTING)
            .env(CHILD, "1")
            .output()
            .expect("child result");
        let stdout = String::from_utf8(output.stdout).expect("child output");
        assert!(output.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        assert!(stdout.contains("1 passed; 0 failed"), "{stdout}");
        return;
    }
    #[cfg(target_os = "macos")]
    assert!(std::env::var_os(SETTING).is_none());
    let mut cases = vec![
        ("directory", MicroVmRefusal::GuestLayerUnavailable),
        ("manifest", MicroVmRefusal::GuestLayerUnavailable),
        ("unreadable_manifest", MicroVmRefusal::InvalidGuestDigest),
        ("malformed_manifest", MicroVmRefusal::InvalidGuestDigest),
        ("kernel", MicroVmRefusal::GuestLayerUnavailable),
        ("digest", MicroVmRefusal::InvalidGuestDigest),
        ("wrong_arch", MicroVmRefusal::WrongArchitecture),
        ("base_disk", MicroVmRefusal::GuestLayerUnavailable),
        ("base_digest", MicroVmRefusal::InvalidGuestDigest),
        ("invalid_layer_set", MicroVmRefusal::InvalidGuestDigest),
        ("oversized_base", MicroVmRefusal::InvalidGuestDigest),
        ("size_mismatch", MicroVmRefusal::InvalidGuestDigest),
    ];
    if cfg!(target_os = "linux") {
        cases.push(("sidecar", MicroVmRefusal::MissingSidecar));
    }
    let expected = if cfg!(target_os = "linux") { 13 } else { 12 };
    assert!(!cases.is_empty());
    assert_eq!(cases.len(), expected);
    for (case, expected_reason) in cases {
        let root = tempfile::tempdir().expect("root");
        let resource = root.path().canonicalize().expect("resource path");
        let app_data = resource.join("app-data");
        let guest = fixture(&resource, &app_data);
        let cache = GuestLayerCache::new(&app_data).expect("cache");
        let _base_view = match cache.lease_base_view() {
            Ok(lease) => lease,
            Err(error) => panic!("{case}: base view lease: {error:?}"),
        };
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
            "base_disk" => fs::remove_file(guest.join("rootfs.squashfs")).expect("remove disk"),
            "base_digest" => substitute_base_disk(&guest, b"tampered"),
            "invalid_layer_set" | "oversized_base" | "size_mismatch" => {
                let mut manifest: serde_json::Value = serde_json::from_slice(
                    &fs::read(guest.join("manifest.json")).expect("manifest"),
                )
                .expect("parse");
                if case == "invalid_layer_set" {
                    manifest["layers"].as_array_mut().expect("layers").pop();
                } else if case == "oversized_base" {
                    manifest["rootfsUncompressedBytes"] = serde_json::json!(0);
                } else {
                    manifest["rootfsShippedBytes"] = serde_json::json!(DISK_BYTES.len() - 1);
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
        let actual = if case == "wrong_arch" {
            let manifest = fs::read(guest.join("manifest.json")).expect("wrong arch manifest");
            MicroVmBundle::locate_with_trusted_manifest_for_test(
                &resource,
                &app_data,
                configured_resource_limits().expect("resource limits"),
                &digest(&manifest),
            )
        } else {
            locate_fixture(&resource, &app_data)
        };
        let observed = match &actual {
            Ok(_) => String::from("accepted"),
            Err(error) => format!("{error:?}"),
        };
        assert!(
            matches!(
                actual,
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Artifact,
                    reason,
                }) if reason == expected_reason
            ),
            "{case}: expected {expected_reason:?}, got {observed}"
        );
    }
}
