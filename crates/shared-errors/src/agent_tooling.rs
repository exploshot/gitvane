#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    specta::Type,
    thiserror::Error,
)]
#[serde(rename_all = "camelCase")]
pub enum AgentToolingRejection {
    #[error("agent tool call was denied")]
    Denied,
    #[error("agent tool grant is stale")]
    StaleGrant,
    #[error("agent tool call timed out")]
    TimedOut,
    #[error("agent tool call was cancelled")]
    Cancelled,
    #[error("agent tool result was rejected")]
    RejectedResult,
    #[error("agent tool path was rejected")]
    PathRejected,
    #[error("agent tool model was rejected")]
    ModelRejected,
    #[error("agent tool model is unavailable")]
    ModelUnavailable,
    #[error("agent tool limit was exceeded")]
    LimitExceeded,
    #[error("agent tool protocol was rejected")]
    ProtocolRejected,
    #[error("agent tool stream was rejected")]
    StreamRejected,
    #[error("agent tool server activation was rejected")]
    ServerActivationRejected,
    #[error("agent tool server launch was rejected")]
    ServerLaunchRejected,
}
