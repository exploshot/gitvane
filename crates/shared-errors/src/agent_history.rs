#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentHistoryRejection {
    #[error("agent history request is invalid")]
    InvalidRequest,
    #[error("pool history retention setting is invalid")]
    InvalidRetentionSettings,
    #[error("agent metrics window is not representable in local time")]
    InvalidWindow,
    #[error("artifact {artifact_id} is missing")]
    ArtifactMissing { artifact_id: String },
    #[error("artifact {artifact_id} digest does not match")]
    ArtifactDigestMismatch { artifact_id: String },
    #[error("agent artifact capacity is full")]
    ArtifactCapacity,
    #[error("agent history storage is unavailable")]
    StorageUnavailable,
}
