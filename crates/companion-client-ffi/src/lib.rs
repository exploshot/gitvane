use std::sync::Arc;

use iroh::endpoint::presets::Minimal;
use iroh::{Endpoint, SecretKey};

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ProbeError {
    #[error("the key is not 32 bytes long")]
    InvalidKey,
    #[error("the endpoint did not open")]
    NotConnected,
}

#[derive(uniffi::Record)]
pub struct ProbeAddress {
    pub node: String,
    pub addresses: Vec<String>,
}

#[derive(uniffi::Object)]
pub struct CompanionProbe {
    key: [u8; 32],
}

#[uniffi::export(async_runtime = "tokio")]
impl CompanionProbe {
    #[uniffi::constructor]
    pub fn new(phone_key: Vec<u8>) -> Result<Arc<Self>, ProbeError> {
        let key = phone_key.try_into().map_err(|_| ProbeError::InvalidKey)?;
        Ok(Arc::new(Self { key }))
    }

    pub async fn open(&self) -> Result<ProbeAddress, ProbeError> {
        let endpoint = Endpoint::builder(Minimal)
            .secret_key(SecretKey::from_bytes(&self.key))
            .bind()
            .await
            .map_err(|_| ProbeError::NotConnected)?;
        let address = ProbeAddress {
            node: endpoint.id().to_string(),
            addresses: endpoint
                .bound_sockets()
                .iter()
                .map(ToString::to_string)
                .collect(),
        };
        endpoint.close().await;
        Ok(address)
    }
}
