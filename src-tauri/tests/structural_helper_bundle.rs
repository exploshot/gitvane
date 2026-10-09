use ngg::error::{IpcError, IpcErrorCode};
use serde_json::Value;
use shared_errors::Error;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use gitvane_core::agent_run_setup::{packaged_cli_resource_directory, run_packaged_linux_probe};
#[cfg(target_os = "linux")]
use shared_errors::{MicroVmRefusal, MicroVmStage};

const HELPER_EXTERNAL_BIN: &str = "binaries/gitvane-structural-helper";
const HELPER_MISSING: &str = "missing";

#[test]
fn tauri_bundle_declares_structural_helper_sidecar() {
    let config: Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).expect("valid Tauri config");
    let external_bins = config["bundle"]["externalBin"].as_array().expect("externalBin array");
    assert!(!external_bins.is_empty());
    assert!(external_bins.iter().any(|value| value.as_str() == Some(HELPER_EXTERNAL_BIN)));
}

#[test]
fn linux_gui_startup_uses_only_its_adjacent_resource_directory() {
    let source = include_str!("../src/main.rs");
    let startup = source
        .split_once("#[cfg(target_os = \"linux\")]\n    let agent_resource_dir")
        .expect("GUI resource setup")
        .1
        .split_once("let preview_launcher")
        .expect("preview resource setup")
        .0;
    assert!(startup.contains("discover_packaged_gui_resource_directory()"));
    assert!(!startup.contains("resource_dir()"));
    assert!(!startup.contains("discover_packaged_resource_directory("));
    let probe = source
        .split_once("if std::env::args_os().nth(1).as_deref()")
        .expect("packaged probe branch")
        .1
        .split_once("if std::env::args_os().nth(1).as_deref()")
        .expect("structural helper branch")
        .0;
    assert!(probe.contains("std::env::current_exe()"));
    assert!(!probe.contains("tauri::utils::platform::resource_dir("));
    assert!(probe.contains("run_packaged_linux_probe(&executable)"));
    let core = include_str!("../../crates/gitvane-core/src/agent_run_setup.rs");
    let core_probe = core
        .split_once("pub fn run_packaged_linux_probe(")
        .expect("core probe")
        .1
        .split_once("pub fn guest_image_installed(")
        .expect("guest image setup")
        .0;
    assert!(core_probe.contains("packaged_gui_resource_directory(executable)"));
    assert!(!core_probe.contains("discover_packaged_resource_directory("));
}

#[cfg(target_os = "linux")]
#[test]
fn packaged_probe_refuses_missing_gui_resources_when_cli_finds_another_installation() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("relocated/usr/bin/ngg");
    let other_resources = directory.path().join("other/usr/lib/GitVane");
    std::fs::create_dir_all(executable.parent().expect("relocated bin directory"))
        .expect("relocated bin directory");
    std::fs::create_dir_all(other_resources.join("guest-image")).expect("other guest directory");
    std::fs::write(other_resources.join("guest-image/manifest.json"), b"fixture")
        .expect("other guest manifest");
    let missing_resources = directory.path().join("relocated/usr/lib/GitVane");
    assert!(!missing_resources.exists());
    let discovered =
        packaged_cli_resource_directory(&executable, None, None, None, Some(&other_resources))
            .expect("CLI resource discovery")
            .expect("other installation discovered");
    assert_eq!(discovered.canonicalize().expect("installed resources"), other_resources);
    assert!(matches!(
        run_packaged_linux_probe(&executable),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        })
    ));
    assert!(matches!(
        run_packaged_linux_probe(std::path::Path::new("ngg")),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        })
    ));
}

#[test]
fn unavailable_structural_helper_has_a_dedicated_ipc_code() {
    let error = IpcError::from(Error::StructuralHelperUnavailable {
        path: PathBuf::from(HELPER_EXTERNAL_BIN),
        reason: HELPER_MISSING,
    });
    assert_eq!(error.code, IpcErrorCode::StructuralHelperUnavailable);
}

#[test]
fn structural_helper_cleanup_failure_has_a_dedicated_ipc_code() {
    let error = IpcError::from(Error::StructuralHelperCleanup {
        operation: "join writer",
        detail: "worker thread panicked".into(),
    });
    assert_eq!(error.code, IpcErrorCode::StructuralHelperCleanup);
}
