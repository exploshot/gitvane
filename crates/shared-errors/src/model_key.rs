use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum ModelKeyRefusal {
    #[error("GitVane could not open its local address for the API key. The run was not started.")]
    LocalAddressUnavailable,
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
    #[error(
        "this account is paid by key and was not chosen for this run; choose it for the run, or switch on its automatic use in Settings, Model providers"
    )]
    NotChosen,
    #[error(
        "an agent cannot choose an account that is paid by key; choose it yourself in GitVane or in your terminal"
    )]
    PersonMustChoose,
    #[error(
        "the next request could pass the spending limit of this account; raise the limit in Settings, Model providers, then start the run again"
    )]
    SpendingLimit,
    #[error(
        "the service names no price for this model, so the spending limit cannot be kept; choose another model for this account"
    )]
    PriceUnknown,
    #[error(
        "an agent cannot continue work that is paid by key; resume it yourself in GitVane or in your terminal"
    )]
    PersonMustResume,
    #[error(
        "an agent cannot resume a run or a flow on a remote host; resume it yourself in GitVane or in your terminal"
    )]
    PersonMustResumeRemote,
}
