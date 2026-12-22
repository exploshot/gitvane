use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum ModelKeyRefusal {
    #[error(
        "the service did not accept this API key; replace the key in Settings, Model providers"
    )]
    InvalidKey,
    #[error("this API key has no credit left; top up at the service, then try again")]
    NoCredit,
    #[error("the service is limiting requests for this API key; wait a moment, then try again")]
    RateLimited,
    #[error("the service could not be reached")]
    Unreachable,
    #[error("the address does not answer like an OpenAI-style service")]
    NotCompatible,
    #[error("the service refused the request with status {status}")]
    Refused { status: u16 },
}
