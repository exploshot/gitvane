use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::user_guest_layer::UserLayerBuildRequest;
use std::sync::Arc;

#[tokio::test]
async fn unfetchable_builder_layer_refuses_core_build_before_starting_a_vm() {
    let root = tempfile::tempdir().expect("root");
    let request = UserLayerBuildRequest {
        name: "tools".to_owned(),
        packages: vec!["ripgrep".to_owned()],
        flake_ref: None,
    };
    let result = gitvane_core::user_layers::build_with_progress(
        root.path(),
        root.path(),
        request,
        Arc::new(|_| Ok(())),
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerFetchFailed(_),
        })
    ));
}
