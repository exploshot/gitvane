#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConflictAgentRefusal {
    #[error("conflict agent bundle or proposal is invalid")]
    InvalidBundle,
    #[error(
        "conflict agent blob contains {input_bytes} bytes; shared-types MAX_CONFLICT_AGENT_BLOB_BYTES limit is {limit_bytes} bytes"
    )]
    BlobTooLarge { input_bytes: usize, limit_bytes: usize },
    #[error(
        "conflict agent metadata contains {input_bytes} bytes; shared-types MAX_CONFLICT_AGENT_METADATA_BYTES limit is {limit_bytes} bytes"
    )]
    MetadataTooLarge { input_bytes: usize, limit_bytes: usize },
    #[error("conflict agent proposal touches a path outside the conflict set")]
    OutsideConflictSet,
    #[error("conflict agent proposal has no resolutions")]
    EmptyResolutions,
    #[error("conflict agent proposal requires explicit user acceptance")]
    AcceptanceRequired,
    #[error("conflict agent proposal does not match the paused node")]
    NodeMismatch,
    #[error("conflict agent paused node is unavailable")]
    Unavailable,
    #[error(
        "staged conflict bundle {path} has sha256 {actual_sha256} ({actual_bytes} bytes); descriptor expects sha256 {expected_sha256} ({expected_bytes} bytes)"
    )]
    StagedBundleMismatch {
        path: String,
        expected_sha256: String,
        actual_sha256: String,
        expected_bytes: usize,
        actual_bytes: usize,
    },
}
