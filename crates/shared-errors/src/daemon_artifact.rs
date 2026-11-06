#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DaemonArtifactProtocolMismatch {
    pub found: u16,
    pub expected: u16,
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonArtifactError {
    #[error("daemon artifact directory is absent: {path:?}")]
    Absent { path: std::path::PathBuf },
    #[error("daemon artifact directory access is denied: {path:?}")]
    Denied { path: std::path::PathBuf },
    #[error("daemon artifact operation {operation} failed: {source}")]
    Io { operation: &'static str, source: std::io::Error },
    #[error("daemon artifact resource is unsafe")]
    UnsafeResource,
    #[error("daemon artifact target does not match the expected target")]
    TargetMismatch,
    #[error("daemon artifact bytes do not match the expected digest")]
    DigestMismatch,
    #[error("daemon artifact manifest exceeds its byte limit")]
    ManifestTooLarge,
    #[error("expected daemon artifact version is invalid")]
    InvalidExpectedVersion,
    #[error("daemon artifact {argument} argument is not valid UTF-8: {value:?}")]
    InvalidArgumentEncoding { argument: &'static str, value: std::ffi::OsString },
    #[error("daemon artifact manifest is invalid")]
    InvalidManifest,
    #[error("daemon artifact manifest schema is unsupported")]
    UnsupportedSchema,
    #[error("daemon artifact manifest product is unexpected")]
    UnexpectedProduct,
    #[error(
        "daemon artifact protocol is unsupported: found {}, expected {}",
        .0.found, .0.expected
    )]
    UnsupportedProtocol(DaemonArtifactProtocolMismatch),
    #[error("daemon artifact version does not match the expected version")]
    VersionMismatch,
    #[error("daemon artifact length is invalid")]
    InvalidLength,
    #[error("daemon artifact SHA-256 digest is invalid")]
    InvalidDigest,
}
