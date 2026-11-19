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

const ENVIRONMENT_SOURCE: &str = "GITVANE_RESOURCE_DIR";
const PACKAGED_SOURCE: &str = "the packaged lib/GitVane lookup";
const ARGUMENT_SOURCE: &str = "an explicit directory argument";
const TARGET_SEPARATOR: &str = ", ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceDirectorySource {
    Environment,
    Packaged,
    Argument,
}

impl ResourceDirectorySource {
    fn label(self) -> &'static str {
        match self {
            Self::Environment => ENVIRONMENT_SOURCE,
            Self::Packaged => PACKAGED_SOURCE,
            Self::Argument => ARGUMENT_SOURCE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchedDirectory {
    pub path: std::path::PathBuf,
    pub source: ResourceDirectorySource,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaemonArtifactSearch {
    pub directory: Option<SearchedDirectory>,
    pub absent_targets: Vec<&'static str>,
}

impl std::fmt::Display for DaemonArtifactSearch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.directory {
            Some(directory) => write!(
                formatter,
                "no gitvane daemon artifact was found in {} (from {}); no bundle exists for {}",
                directory.path.display(),
                directory.source.label(),
                self.absent_targets.join(TARGET_SEPARATOR),
            ),
            None => write!(
                formatter,
                "no gitvane daemon artifact was found: no resource directory was resolved \
                 ({ENVIRONMENT_SOURCE} is unset and {PACKAGED_SOURCE} found none)"
            ),
        }
    }
}
