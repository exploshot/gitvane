use ngg::error::{IpcError, IpcErrorCode};
use serde_json::Value;
use shared_errors::Error;
use std::path::PathBuf;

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
fn linux_gui_startup_uses_only_its_tauri_resource_directory() {
    let source = include_str!("../src/main.rs");
    let startup = source
        .split_once("let tauri_resource_dir =")
        .expect("GUI resource setup")
        .1
        .split_once("let preview_launcher")
        .expect("preview resource setup")
        .0;
    assert!(startup.contains("packaged_gui_resource_directory("));
    assert!(startup.contains("tauri_resource_dir.as_deref()"));
    assert!(!startup.contains("discover_packaged_resource_directory("));
    assert!(source.contains("run_packaged_linux_probe()"));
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
