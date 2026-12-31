use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::guest_artifact::GuestLayerFetch;
use shared_types::preview::{PreviewCommand, PreviewProposal};
use store::guest_layer_cache::GuestLayerStaging;

use crate::guest_layers::{self, BASE_LAYER_NAME, RUST_TOOLCHAIN_LAYER_NAME};
use crate::jobs::{GitScheduler, named_job};

pub type PreviewFetcherFactory =
    Box<dyn Fn() -> Result<Arc<dyn GuestLayerFetch<GuestLayerStaging>>> + Send + Sync>;

const FETCH_JOB: &str = "guest-layer-fetch";
const BASE_EXECUTABLES: [&str; 4] = ["node", "npm", "npx", "python3"];
const RUST_EXECUTABLES: [&str; 1] = ["cargo"];
const CARGO_SUBCOMMANDS: [&str; 14] = [
    "b", "bench", "build", "c", "check", "clippy", "doc", "fetch", "install", "metadata", "r",
    "run", "t", "test",
];

fn layer_for(executable: &str) -> Option<&'static str> {
    if BASE_EXECUTABLES.contains(&executable) {
        Some(BASE_LAYER_NAME)
    } else if RUST_EXECUTABLES.contains(&executable) {
        Some(RUST_TOOLCHAIN_LAYER_NAME)
    } else {
        None
    }
}

fn unshipped_cargo_plugin(command: &PreviewCommand) -> Option<String> {
    let subcommand = command.args.first().filter(|_| command.executable == "cargo")?;
    let shipped =
        subcommand.starts_with(['-', '+']) || CARGO_SUBCOMMANDS.contains(&subcommand.as_str());
    (!shipped).then(|| format!("cargo-{subcommand}"))
}

pub fn required_layers(proposal: &PreviewProposal) -> Result<Vec<&'static str>> {
    let mut layers = vec![BASE_LAYER_NAME];
    for command in [&proposal.install, &proposal.start] {
        if let Some(executable) = unshipped_cargo_plugin(command) {
            return Err(Error::PreviewGuestBinaryMissing { executable });
        }
        let layer = layer_for(&command.executable).ok_or_else(|| {
            Error::PreviewGuestBinaryMissing { executable: command.executable.clone() }
        })?;
        if !layers.contains(&layer) {
            layers.push(layer);
        }
    }
    Ok(layers)
}

pub type GuestLayerProvision<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

pub trait PreviewGuestLayers: Send + Sync {
    fn ensure<'a>(&'a self, layers: &'a [&'static str]) -> GuestLayerProvision<'a>;
}

pub struct ScheduledGuestLayers {
    pub scheduler: GitScheduler,
    pub data_dir: PathBuf,
    pub fetcher: PreviewFetcherFactory,
}

impl PreviewGuestLayers for ScheduledGuestLayers {
    fn ensure<'a>(&'a self, layers: &'a [&'static str]) -> GuestLayerProvision<'a> {
        Box::pin(async move {
            let statuses = guest_layers::status(&self.data_dir).await?;
            for layer in layers {
                let status = statuses
                    .iter()
                    .find(|status| status.name == *layer)
                    .ok_or(unavailable_layer())?;
                if status.installed && !status.corrupt {
                    continue;
                }
                guest_layers::schedule_fetch(
                    &self.scheduler,
                    self.data_dir.clone(),
                    (*layer).to_owned(),
                    named_job(FETCH_JOB)?,
                    (self.fetcher)()?,
                )
                .await?;
            }
            Ok(())
        })
    }
}

pub(crate) struct UnavailableGuestLayers;

impl PreviewGuestLayers for UnavailableGuestLayers {
    fn ensure<'a>(&'a self, _layers: &'a [&'static str]) -> GuestLayerProvision<'a> {
        Box::pin(async { Err(unavailable_layer()) })
    }
}

fn unavailable_layer() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    }
}
