#![cfg(unix)]

use agents::RepositoryLeaseFence;
use agents::microvm::share::WorktreeShare;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::agent_runtime::{RunKind, RunState, WorktreeDisposition};
use shared_types::guest_manifest::decode_guest_manifest;
use std::{fs, path::Path};
use workspace_runtime::agent_run_microvm::{
    MicroVmBundle, builder_output_tail, configured_resource_limits, prepare_service_run,
};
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
    assert_refusal(&resource, &app_data, MicroVmRefusal::GuestImageOutdated);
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
                expected = MicroVmRefusal::GuestImageOutdated;
            }
            "oversized" => {
                let mut bytes = substituted_manifest();
                bytes.push(b' ');
                fs::write(&manifest, bytes).expect("oversized manifest");
                expected = MicroVmRefusal::GuestImageOutdated;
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
fn scratch_refusal_case(setting: Option<&std::ffi::OsStr>, expected: Option<MicroVmRefusal>) {
    use std::os::unix::fs::PermissionsExt;
    const CHILD: &str = "GITVANE_RESTORED_SCRATCH_CHILD";
    const SETTING: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
    if let Some(expected) = std::env::var_os(CHILD) {
        let root = tempfile::tempdir().expect("app data");
        let app_data = root.path().canonicalize().expect("canonical app data");
        let actual = workspace_runtime::agent_run_microvm::scratch_root_refusal(&app_data)
            .expect("scratch preflight");
        assert_eq!(std::ffi::OsString::from(format!("{actual:?}")), expected);
        if actual.is_none() {
            let parent = std::env::var_os(SETTING).map_or(app_data, std::path::PathBuf::from);
            let own = fs::metadata(parent.join("microvm-scratch")).expect("own folder");
            assert_eq!(own.permissions().mode() & 0o777, 0o700);
        }
        return;
    }
    let mut command = git_fixtures::test_process(&git_fixtures::this_test());
    command.arg("--nocapture").env(CHILD, format!("{expected:?}"));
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
fn mac_bundle_uses_its_own_private_folder_without_a_setting() {
    scratch_refusal_case(None, None);
}

#[cfg(target_os = "macos")]
#[test]
fn mac_bundle_uses_its_own_folder_inside_a_chosen_one() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("scratch parent");
    let chosen = root.path().canonicalize().expect("canonical root").join("chosen");
    fs::create_dir(&chosen).expect("chosen folder");
    fs::set_permissions(&chosen, fs::Permissions::from_mode(0o755)).expect("finder mode");
    scratch_refusal_case(Some(chosen.as_os_str()), None);
}

#[cfg(target_os = "macos")]
#[test]
fn bundle_refuses_an_unsafe_scratch_root() {
    use std::os::unix::fs::PermissionsExt;
    const MAX_PATH_BYTES: usize = 4096;
    let root = tempfile::tempdir().expect("scratch parent");
    let private = root.path().canonicalize().expect("canonical root").join("scratch");
    fs::create_dir(&private).expect("private root");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).expect("private mode");
    let linked = root.path().join("linked");
    std::os::unix::fs::symlink(&private, &linked).expect("linked scratch");
    let open = private.with_file_name("open");
    fs::create_dir(&open).expect("open root");
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).expect("open mode");
    let cases = [
        open.into_os_string(),
        linked.into_os_string(),
        std::ffi::OsString::from("relative"),
        std::ffi::OsString::from(format!("/{}", "a".repeat(MAX_PATH_BYTES))),
    ];
    for setting in cases {
        scratch_refusal_case(Some(&setting), Some(MicroVmRefusal::ScratchRootInvalid));
    }
}

#[tokio::test]
async fn account_sign_in_run_is_prepared_up_to_the_guest_start() {
    let data = tempfile::tempdir().expect("app data");
    let app_data = data.path().canonicalize().expect("canonical app data");
    let store = store::open_app_sql_store(&app_data).expect("store");

    let prepared = prepare_service_run(
        &app_data,
        &store,
        RunKind::AccountSignIn,
        "account:sign-in-test".to_owned(),
        None,
    )
    .await
    .expect("service run prepared");

    let mut runs = store.list_agent_runs_for_reconcile(None, 2).await.expect("runs").rows;
    assert_eq!(runs.len(), 1);
    let record = runs.remove(0);
    assert_eq!(record.run.kind, RunKind::AccountSignIn);
    assert_eq!(record.run.state, RunState::Preparing);
    assert_eq!(record.run.disposition, WorktreeDisposition::Active);
    let checkout = record.source_worktree_path.expect("source checkout");
    let identity = engine_git::identify_agent_worktree(&checkout, record.run.run_id)
        .expect("run worktree identity");
    assert_eq!(record.run.worktree_path.as_deref(), identity.canonical_path.to_str());
    let share = WorktreeShare::prepare(
        &identity,
        Path::new(&checkout),
        RepositoryLeaseFence::new(1).expect("fence"),
        &engine_git::CloneCancelHandle::new(),
    )
    .expect("worktree share");
    drop(share);

    drop(prepared);
    assert!(!identity.canonical_path.exists());
    assert!(!Path::new(&checkout).exists());
}

#[test]
fn a_failed_layer_build_keeps_only_cleaned_last_lines() {
    let mut output = "early line\n".repeat(1000);
    output.push_str("\u{1b}[31merror:\u{1b}[0m the group '\u{202e}nixbld' does not exist\n\n");
    let tail = builder_output_tail(output.as_bytes()).expect("tail");

    assert!(tail.ends_with("the group 'nixbld' does not exist"), "{tail}");
    assert!(!tail.contains(['\u{1b}', '\u{202e}', '\n']), "{tail}");
    assert_eq!(tail.split(" / ").count(), 8);
    assert_eq!(builder_output_tail(b"\n \n").expect("empty"), "");
}
