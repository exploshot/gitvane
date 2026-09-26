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
