#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SidecarManifestError {
    #[error("sidecar manifest exceeds its byte limit")]
    TooLarge,
    #[error("sidecar manifest is invalid")]
    Invalid,
    #[error("sidecar manifest schema is unsupported")]
    UnsupportedSchema,
    #[error("sidecar manifest architecture does not match the host")]
    ArchitectureMismatch,
    #[error("sidecar binary inventory is invalid")]
    InvalidInventory,
    #[error("sidecar binary version is invalid")]
    InvalidVersion,
    #[error("sidecar binary length is invalid")]
    InvalidLength,
    #[error("sidecar binary SHA-256 digest is invalid")]
    InvalidDigest,
}
