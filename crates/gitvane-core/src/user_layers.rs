use crate::agent_run_egress::ProviderSessionGateway;
use shared_errors::Result;
use shared_types::user_guest_layer::{UserLayerBuildProgress, UserLayerBuildStage};
use shared_types::user_guest_layer::{UserLayerBuildRequest, UserLayerStatus};
use std::path::Path;
use std::sync::Arc;

const BUILD_FETCHING_UNITS: u64 = 0;

pub async fn build(
    resource_dir: &Path,
    data_dir: &Path,
    request: UserLayerBuildRequest,
) -> Result<UserLayerStatus> {
    build_with_progress(resource_dir, data_dir, request, Arc::new(|_| Ok(()))).await
}

pub async fn build_with_progress(
    resource_dir: &Path,
    data_dir: &Path,
    request: UserLayerBuildRequest,
    publish: Arc<dyn Fn(UserLayerBuildProgress) -> Result<()> + Send + Sync>,
) -> Result<UserLayerStatus> {
    request.validate()?;
    workspace_runtime::guest_layers::pinned_artifact(
        workspace_runtime::guest_layers::host_architecture()?,
        workspace_runtime::user_layers::NIX_BUILDER_LAYER_NAME,
    )?;
    workspace_runtime::user_layers::publish_progress(
        &publish,
        &request.name,
        UserLayerBuildStage::Fetching,
        BUILD_FETCHING_UNITS,
    )?;
    let store = Arc::new(store::open_peer_sql_store(data_dir)?);
    let fetcher = providers::guest_layers::GuestLayerFetcher::new()?;
    workspace_runtime::guest_layers::fetch(
        data_dir,
        workspace_runtime::user_layers::NIX_BUILDER_LAYER_NAME,
        &fetcher,
    )
    .await?;
    let gateway = Arc::new(ProviderSessionGateway::configured(Arc::clone(&store)));
    workspace_runtime::user_layers::build(resource_dir, data_dir, request, store, gateway, publish)
        .await
}
