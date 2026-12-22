#![cfg(unix)]

use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::guest_manifest::decode_guest_manifest;
use std::{fs, path::Path};
use workspace_runtime::agent_run_microvm::{MicroVmBundle, configured_resource_limits};
use workspace_runtime::guest_layers::{host_architecture, pinned_artifact};

const KERNEL_BYTES: &[u8] = b"substituted-kernel";
const DISK_BYTES: &[u8] = b"substituted-rootfs";
const GUEST_DIRECTORY: &str = "guest-image";
const MANIFEST: &str = "manifest.json";
const NIXPKGS_REVISION: &str = "11707dc2f618dd54ca8739b309ec4fc024de578b";

fn substituted_manifest() -> Vec<u8> {
    let architecture = host_architecture().expect("architecture");
    let pin = pinned_artifact(architecture, "base").expect("production pin");
    let arch = match architecture {
        shared_types::microvm::GuestArchitecture::Aarch64 => "aarch64-linux",
        shared_types::microvm::GuestArchitecture::X86_64 => "x86_64-linux",
    };
    let disk_digest = format!("{:x}", Sha256::digest(DISK_BYTES));
    let layers =
        [("codex", "/dev/vdc"), ("claude-code", "/dev/vdd"), ("rust-toolchain", "/dev/vde")]
            .into_iter()
            .map(|(name, device)| {
                serde_json::json!({
                    "name": name, "device": device, "version": "1", "sha256": disk_digest,
                    "uncompressedBytes": DISK_BYTES.len(), "shippedBytes": DISK_BYTES.len(),
                    "mountPoint": format!("/run/gitvane/layers/{name}"), "format": "squashfs"
                })
            })
            .collect::<Vec<_>>();
    let mut bytes = serde_json::to_vec(&serde_json::json!({
        "arch": arch, "nixpkgsRevision": NIXPKGS_REVISION, "format": "squashfs",
        "kernelSha256": format!("{:x}", Sha256::digest(KERNEL_BYTES)),
        "kernelBytes": KERNEL_BYTES.len(), "rootfsSha256": disk_digest,
        "rootfsUncompressedBytes": DISK_BYTES.len(), "rootfsShippedBytes": DISK_BYTES.len(),
        "layers": layers
    }))
    .expect("manifest");
    let pinned_bytes = usize::try_from(pin.manifest_bytes()).expect("manifest bound");
    assert!(bytes.len() <= pinned_bytes);
    bytes.resize(pinned_bytes, b' ');
    assert!(decode_guest_manifest(&bytes).is_ok());
    assert_ne!(format!("{:x}", Sha256::digest(&bytes)), pin.manifest_sha256());
    bytes
}

fn assert_refusal(root: &Path, app_data: &Path, expected: MicroVmRefusal) {
    assert!(matches!(
        MicroVmBundle::locate_with_limits(root, app_data, configured_resource_limits().expect("limits")),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }) if reason == expected
    ));
}

#[test]
fn bundle_refuses_substituted_manifest_with_matching_guest_layers() {
    let root = tempfile::tempdir().expect("root");
    let resource = root.path().canonicalize().expect("canonical root");
    let app_data = resource.join("app-data");
    let guest = app_data.join(GUEST_DIRECTORY);
    fs::create_dir_all(&guest).expect("guest directory");
    fs::write(guest.join(MANIFEST), substituted_manifest()).expect("substituted manifest");
    fs::write(guest.join("kernel"), KERNEL_BYTES).expect("matching kernel");
    fs::write(guest.join("rootfs.squashfs"), DISK_BYTES).expect("matching disk");
    assert_refusal(&resource, &app_data, MicroVmRefusal::InvalidGuestDigest);
    assert_eq!(fs::read(guest.join("kernel")).expect("kernel preserved"), KERNEL_BYTES);
    assert_eq!(fs::read(guest.join("rootfs.squashfs")).expect("disk preserved"), DISK_BYTES);
}

#[test]
fn bundle_refuses_missing_or_invalid_artifacts() {
    let cases = [
        "directory",
        "manifest",
        "directory_manifest",
        "empty",
        "malformed",
        "oversized",
        "wrong_arch",
        "symlink",
        "hardlink",
    ];
    for case in cases {
        let root = tempfile::tempdir().expect("root");
        let resource = root.path().canonicalize().expect("canonical root");
        let app_data = resource.join("app-data");
        let guest = app_data.join(GUEST_DIRECTORY);
        let manifest = guest.join(MANIFEST);
        if case != "directory" {
            fs::create_dir_all(&guest).expect("guest directory");
        }
        let mut expected = MicroVmRefusal::InvalidGuestDigest;
        match case {
            "directory" | "manifest" => expected = MicroVmRefusal::GuestLayerUnavailable,
            "directory_manifest" => fs::create_dir(&manifest).expect("directory manifest"),
            "empty" => fs::write(&manifest, []).expect("empty manifest"),
            "malformed" => {
                let mut bytes = substituted_manifest();
                bytes.fill(b'{');
                fs::write(&manifest, bytes).expect("malformed manifest");
            }
            "oversized" => {
                let mut bytes = substituted_manifest();
                bytes.push(b' ');
                fs::write(&manifest, bytes).expect("oversized manifest");
            }
            "wrong_arch" => {
                let bytes = substituted_manifest();
                let mut manifest_value: serde_json::Value =
                    serde_json::from_slice(&bytes).expect("manifest value");
                manifest_value["arch"] = serde_json::json!("unsupported");
                let mut invalid =
                    serde_json::to_vec(&manifest_value).expect("invalid architecture");
                assert!(invalid.len() <= bytes.len());
                invalid.resize(bytes.len(), b' ');
                fs::write(&manifest, invalid).expect("wrong architecture manifest");
                expected = MicroVmRefusal::WrongArchitecture;
            }
            "symlink" | "hardlink" => {
                let foreign = resource.join("foreign-manifest");
                let bytes = substituted_manifest();
                fs::write(&foreign, &bytes).expect("foreign manifest");
                if case == "symlink" {
                    std::os::unix::fs::symlink(&foreign, &manifest).expect("symlink manifest");
                } else {
                    fs::hard_link(&foreign, &manifest).expect("hardlink manifest");
                }
                assert_refusal(&resource, &app_data, expected);
                assert_eq!(fs::read(&foreign).expect("foreign preserved"), bytes);
                continue;
            }
            _ => unreachable!(),
        }
        assert_refusal(&resource, &app_data, expected);
    }
}

#[cfg(target_os = "macos")]
fn scratch_refusal_case(setting: Option<&std::ffi::OsStr>, expected: MicroVmRefusal) {
    const CHILD: &str = "GITVANE_RESTORED_SCRATCH_CHILD";
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    const TEST: &str =
        "agent_run_microvm::mac_bundle_refuses_system_volume_scratch_without_external_setting";
    let mut command = std::process::Command::new(std::env::current_exe().expect("test executable"));
    command.args(["--exact", TEST, "--nocapture"]).env(CHILD, format!("{expected:?}"));
    match setting {
        Some(value) => {
            command.env(SETTING, value);
        }
        None => {
            command.env_remove(SETTING);
        }
    }
    let output = command.output().expect("scratch child");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_bundle_refuses_system_volume_scratch_without_external_setting() {
    const CHILD: &str = "GITVANE_RESTORED_SCRATCH_CHILD";
    if let Some(expected) = std::env::var_os(CHILD) {
        let root = tempfile::tempdir().expect("app data");
        let actual = workspace_runtime::agent_run_microvm::scratch_root_refusal(root.path())
            .expect("scratch preflight")
            .expect("scratch refusal");
        assert_eq!(std::ffi::OsString::from(format!("{actual:?}")), expected);
        return;
    }
    scratch_refusal_case(None, MicroVmRefusal::ScratchRootMissing);
}

#[cfg(target_os = "macos")]
#[test]
fn bundle_accepts_only_a_private_bounded_external_scratch_root() {
    use std::os::unix::fs::PermissionsExt;
    const MAX_PATH_BYTES: usize = 4096;
    let root = tempfile::tempdir().expect("scratch parent");
    let private = root.path().canonicalize().expect("canonical root").join("scratch");
    fs::create_dir(&private).expect("private root");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).expect("private mode");
    let linked = root.path().join("linked");
    std::os::unix::fs::symlink(&private, &linked).expect("linked scratch");
    let cases = [
        private.into_os_string(),
        linked.into_os_string(),
        std::ffi::OsString::from("relative"),
        std::ffi::OsString::from(format!("/{}", "a".repeat(MAX_PATH_BYTES))),
    ];
    for setting in cases {
        scratch_refusal_case(Some(&setting), MicroVmRefusal::ScratchRootInvalid);
    }
}
