use std::path::Path;

use reqwest::{StatusCode, header};
use shared_errors::{
    Error, HostProgramKind, MicroVmRefusal, MicroVmStage, ProgramDownloadFailure, Result,
};
use shared_types::host_program::HostProgramPin;
use store::host_program::ProgramDownload;

use crate::guest_layers::GuestLayerFetcher;

impl GuestLayerFetcher {
    pub async fn download_program(&self, data_dir: &Path, pin: HostProgramPin) -> Result<u64> {
        let refuse = |failure| failed(pin.kind, failure);
        let mut response = self
            .client()
            .get(pin.url)
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|_| refuse(ProgramDownloadFailure::Unreachable))?;
        if response.status() != StatusCode::OK {
            return Err(refuse(ProgramDownloadFailure::Refused {
                status: response.status().as_u16(),
            }));
        }
        let mut download = ProgramDownload::begin(data_dir, pin)?;
        while let Some(chunk) =
            response.chunk().await.map_err(|_| refuse(ProgramDownloadFailure::Interrupted))?
        {
            download.write(&chunk)?;
        }
        tokio::task::spawn_blocking(move || download.install())
            .await
            .map_err(|_| refuse(ProgramDownloadFailure::Storage))??;
        Ok(pin.download_bytes)
    }
}

fn failed(program: HostProgramKind, failure: ProgramDownloadFailure) -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::ProgramDownloadFailed { program, failure },
    }
}
