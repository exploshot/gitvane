use gitvane_core::model_providers::agent_settings_status_with_guest_status;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::IsolationBackendPreference;
use shared_types::agent_runtime::IsolationClass;
use std::path::Path;
use workspace_runtime::guest_layers::{CLAUDE_CODE_LAYER_NAME, CODEX_LAYER_NAME, GuestLayerStatus};

const PINNED_DIGEST: &str = "sha256:pinned";
const GUEST_ROOT: &str = "guest-root";

fn layer(name: &str, installed: bool, corrupt: bool) -> GuestLayerStatus {
    GuestLayerStatus {
        name: name.to_owned(),
        installed,
        corrupt,
        fetching: false,
        sha256: None,
        bytes: None,
        version: None,
        shipped_bytes: None,
        installed_bytes: None,
        pinned_digest: PINNED_DIGEST.to_owned(),
    }
}

fn refusal(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}

#[tokio::test]
async fn loaded_guest_layers_select_the_micro_vm_and_report_guest_clis() {
    let layers =
        vec![layer(CODEX_LAYER_NAME, true, false), layer(CLAUDE_CODE_LAYER_NAME, true, true)];
    let status = agent_settings_status_with_guest_status(
        IsolationBackendPreference::MicroVm,
        Path::new(GUEST_ROOT),
        |_| async move { Ok(layers) },
    )
    .await
    .expect("status");
    if cfg!(target_os = "macos") {
        if std::env::var_os("GITVANE_MICROVM_SCRATCH_ROOT").is_none() {
            assert_eq!(status.fallback_reason, Some(MicroVmRefusal::ScratchRootMissing));
            assert_eq!(status.effective_backend, Some(IsolationClass::OsSandbox));
        }
        return;
    }
    assert_eq!(status.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(status.fallback_reason, None);
    assert_eq!(status.codex_installed, Some(true));
    assert_eq!(status.claude_code_installed, Some(false));
    assert!(!status.mcp_endpoint_enabled && status.mcp_endpoint_address.is_none());
}

#[tokio::test]
async fn unavailable_guest_layers_fall_back_to_the_host_backend_with_the_reason() {
    let expected_backend =
        cfg!(any(target_os = "macos", target_os = "linux")).then_some(IsolationClass::OsSandbox);
    for reason in [MicroVmRefusal::GuestLayerUnavailable, MicroVmRefusal::WrongArchitecture] {
        let status = agent_settings_status_with_guest_status(
            IsolationBackendPreference::MicroVm,
            Path::new(GUEST_ROOT),
            |_| async move { Err(refusal(reason)) },
        )
        .await
        .expect("status");
        assert_eq!(status.effective_backend, expected_backend);
        assert_eq!(status.fallback_reason, Some(reason));
    }
}

#[tokio::test]
async fn other_guest_status_failures_propagate() {
    let result = agent_settings_status_with_guest_status(
        IsolationBackendPreference::MicroVm,
        Path::new(GUEST_ROOT),
        |_| async move { Err(refusal(MicroVmRefusal::MissingKvm)) },
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingKvm, .. })
    ));
}
