use std::path::Path;
use std::sync::Arc;

pub use providers::antigravity::{ANTIGRAVITY_ACCESS_URL, ANTIGRAVITY_TERMS_URL};
use serde::Serialize;
use shared_errors::{Error, HostProgramKind, MicroVmRefusal, MicroVmStage, Result};
use shared_types::host_program::antigravity_pin;
use store::SqlStore;
use store::host_program::host_program;
use workspace_runtime::guest_layers::{
    ANTIGRAVITY_LAYER_NAME, fetch, host_architecture, layer_installed,
};
use workspace_runtime::operational_settings::{app_settings, update_app_settings};

pub const ANTIGRAVITY_TERMS_NOTE: &str = "Google's terms apply. Use only your own account or key; \
    GitVane does not belong to Google. Google may use the data to improve its products.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AntigravityAvailability {
    Ready,
    DownloadRequired,
    LauncherRequired,
}

fn program_installed(data_dir: &Path) -> Result<bool> {
    Ok(host_program(data_dir, &antigravity_pin(host_architecture()?))?.is_some())
}

pub fn availability(data_dir: &Path) -> Result<AntigravityAvailability> {
    Ok(if !program_installed(data_dir)? {
        AntigravityAvailability::DownloadRequired
    } else if !layer_installed(data_dir, ANTIGRAVITY_LAYER_NAME)? {
        AntigravityAvailability::LauncherRequired
    } else {
        AntigravityAvailability::Ready
    })
}

pub fn terms_confirmed(store: &SqlStore) -> Result<bool> {
    Ok(app_settings(store)?.antigravity_terms_confirmed)
}

pub fn confirm_terms(store: &SqlStore) -> Result<()> {
    update_app_settings(store, |settings| {
        settings.antigravity_terms_confirmed = true;
        Ok(())
    })
    .map(drop)
}

pub(crate) fn require_ready(data_dir: &Path) -> Result<()> {
    if program_installed(data_dir)? {
        return Ok(());
    }
    Err(Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::ProgramMissing { program: HostProgramKind::Antigravity },
    })
}

pub async fn download(store: Arc<SqlStore>, data_dir: &Path) -> Result<()> {
    let fetcher = crate::guest_layers::fetcher(store)?;
    if !program_installed(data_dir)? {
        fetcher
            .download_program(data_dir, antigravity_pin(host_architecture()?))
            .await
            .map(drop)?;
    }
    fetch(data_dir, ANTIGRAVITY_LAYER_NAME, &fetcher).await.map(drop)
}
