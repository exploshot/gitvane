use std::path::Path;

use reqwest::{StatusCode, header};
use shared_errors::{AntigravityDownloadFailure, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::microvm::GuestArchitecture;
use store::antigravity::{AntigravityDownload, AntigravityPin};

use crate::guest_layers::GuestLayerFetcher;

pub const ANTIGRAVITY_TERMS_URL: &str = "https://antigravity.google/terms";
pub const ANTIGRAVITY_ACCESS_URL: &str = "https://myaccount.google.com/connections";
const VERSION: &str = "1.6.2";
const X86_64: AntigravityPin = AntigravityPin {
    version: VERSION,
    url: "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.2-5702762789470208/linux-x64/cli_linux_x64.tar.gz",
    sha512: "97ce6d696c04f8cc871a92097c043e0f9d092298963a7ec2af8d9b5f72d83dc2b62ebb067fbf2ab8d4d06bbabb91408504dbfd24f93f557fd39d40088cdae971",
    archive_bytes: 132_330_982,
};
const AARCH64: AntigravityPin = AntigravityPin {
    version: VERSION,
    url: "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.2-5702762789470208/linux-arm/cli_linux_arm64.tar.gz",
    sha512: "5c5bdf9015fb5df32726e4e79d87ff19739288135281958f8c79291e2b14421283a454c3933600cc11dc0e4bc905bc62103d09df5b53046604afea968a35d05d",
    archive_bytes: 121_331_161,
};

pub fn antigravity_pin(architecture: GuestArchitecture) -> AntigravityPin {
    match architecture {
        GuestArchitecture::X86_64 => X86_64,
        GuestArchitecture::Aarch64 => AARCH64,
    }
}

impl GuestLayerFetcher {
    pub async fn download_antigravity(&self, data_dir: &Path, pin: AntigravityPin) -> Result<()> {
        let mut response = self
            .client()
            .get(pin.url)
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|_| failed(AntigravityDownloadFailure::Unreachable))?;
        if response.status() != StatusCode::OK {
            return Err(failed(AntigravityDownloadFailure::Refused {
                status: response.status().as_u16(),
            }));
        }
        let mut download = AntigravityDownload::begin(data_dir, pin)?;
        while let Some(chunk) =
            response.chunk().await.map_err(|_| failed(AntigravityDownloadFailure::Interrupted))?
        {
            download.write(&chunk)?;
        }
        tokio::task::spawn_blocking(move || download.install())
            .await
            .map_err(|_| failed(AntigravityDownloadFailure::Storage))?
    }
}

fn failed(failure: AntigravityDownloadFailure) -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::AntigravityDownloadFailed(failure),
    }
}
