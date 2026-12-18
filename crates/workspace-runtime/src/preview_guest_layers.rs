use std::path::Path;
use std::sync::Arc;

use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::guest_artifact::GuestLayerFetch;
use shared_types::preview::PreviewProposal;
use store::guest_layer_cache::GuestLayerStaging;

use crate::guest_layers::{self, BASE_LAYER_NAME, RUST_TOOLCHAIN_LAYER_NAME};
use crate::jobs::{GitScheduler, named_job};

pub type PreviewLayerFetcher = Arc<dyn GuestLayerFetch<GuestLayerStaging>>;

const FETCH_JOB: &str = "guest-layer-fetch";
const BASE_EXECUTABLES: [&str; 4] = ["node", "npm", "npx", "python3"];
const RUST_EXECUTABLES: [&str; 1] = ["cargo"];

fn layer_for(executable: &str) -> Option<&'static str> {
    if BASE_EXECUTABLES.contains(&executable) {
        Some(BASE_LAYER_NAME)
    } else if RUST_EXECUTABLES.contains(&executable) {
        Some(RUST_TOOLCHAIN_LAYER_NAME)
    } else {
        None
    }
}

pub fn required_layers(proposal: &PreviewProposal) -> Result<Vec<&'static str>> {
    let mut layers = vec![BASE_LAYER_NAME];
    for command in [&proposal.install, &proposal.start] {
        let layer = layer_for(&command.executable).ok_or_else(|| {
            Error::PreviewGuestBinaryMissing { executable: command.executable.clone() }
        })?;
        if !layers.contains(&layer) {
            layers.push(layer);
        }
    }
    Ok(layers)
}

pub async fn ensure_layers(
    scheduler: &GitScheduler,
    data_dir: &Path,
    fetcher: &PreviewLayerFetcher,
    layers: &[&'static str],
) -> Result<()> {
    let statuses = guest_layers::status(data_dir).await?;
    for layer in layers {
        let status =
            statuses.iter().find(|status| status.name == *layer).ok_or(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })?;
        if status.installed && !status.corrupt {
            continue;
        }
        guest_layers::schedule_fetch(
            scheduler,
            data_dir.to_path_buf(),
            (*layer).to_owned(),
            named_job(FETCH_JOB)?,
            Arc::clone(fetcher),
        )
        .await?;
    }
    Ok(())
}
