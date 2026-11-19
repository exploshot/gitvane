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

pub const RESOURCE_DIRECTORY_ENV: &str = "GITVANE_RESOURCE_DIR";
const PACKAGED_SOURCE: &str = "the packaged resource directory beside the executable";
const TAURI_BUNDLE_SOURCE: &str = "the Tauri bundled resource directory";
const DEV_TREE_SOURCE: &str = "the development source tree";
const ARGUMENT_SOURCE: &str = "an explicit directory argument";
const TARGET_SEPARATOR: &str = ", ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceDirectorySource {
    Environment,
    Packaged,
    TauriBundle,
    DevTree,
    Argument,
}

impl std::fmt::Display for ResourceDirectorySource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Environment => formatter.write_str(RESOURCE_DIRECTORY_ENV),
            Self::Packaged => formatter.write_str(PACKAGED_SOURCE),
            Self::TauriBundle => formatter.write_str(TAURI_BUNDLE_SOURCE),
            Self::DevTree => formatter.write_str(DEV_TREE_SOURCE),
            Self::Argument => formatter.write_str(ARGUMENT_SOURCE),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResourceDirectoryUnresolved {
    #[error(
        "{} is unset and no packaged resource directory sits beside the executable",
        RESOURCE_DIRECTORY_ENV
    )]
    PackagedLookupMissed,
    #[error("the Tauri bundled resource directory could not be resolved: {0}")]
    TauriBundleFailed(String),
    #[error("resolving the resource directory failed: {0}")]
    ResolutionFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchedDirectory {
    pub path: std::path::PathBuf,
    pub source: ResourceDirectorySource,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ResourceLocation {
    #[default]
    NotSearched,
    Searched(SearchedDirectory),
    Unresolved(ResourceDirectoryUnresolved),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaemonArtifactSearch {
    pub location: ResourceLocation,
    pub absent_targets: Vec<&'static str>,
}

impl std::fmt::Display for DaemonArtifactSearch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.location {
            ResourceLocation::Searched(directory) => write!(
                formatter,
                "no gitvane daemon artifact was found in {} (from {}); no bundle exists for {}",
                directory.path.display(),
                directory.source,
                self.absent_targets.join(TARGET_SEPARATOR),
            ),
            ResourceLocation::Unresolved(cause) => write!(
                formatter,
                "no gitvane daemon artifact was found: no resource directory was resolved ({cause})"
            ),
            ResourceLocation::NotSearched => write!(
                formatter,
                "no gitvane daemon artifact was found: no resource directory was searched"
            ),
        }
    }
}
