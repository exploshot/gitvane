use serde::{Deserialize, Serialize};
use std::fmt;

const SESSION_ID_HEX_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct MicroVmSessionId(String);

impl MicroVmSessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for MicroVmSessionId {
    type Error = crate::Error;

    fn try_from(value: String) -> crate::Result<Self> {
        if value.len() != SESSION_ID_HEX_BYTES
            || !value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(crate::Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::InvalidSessionId,
            });
        }
        Ok(Self(value))
    }
}

impl From<MicroVmSessionId> for String {
    fn from(value: MicroVmSessionId) -> Self {
        value.0
    }
}

impl fmt::Display for MicroVmSessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MicroVmStage {
    Preflight,
    Artifact,
    Mount,
    ShareRevalidation,
    Boot,
    Handshake,
    Stream,
    Egress,
    Stop,
    Reconcile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VzOperation {
    Configure,
    Connect,
    Start,
    Pause,
    Resume,
    Save,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VzErrorDomain {
    Virtualization,
    Cocoa,
    Posix,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestBootStage {
    Devtmpfs,
    Proc,
    RootReadOnly,
    Sysfs,
    Cgroup,
    Loopback,
    RunTmpfs,
    TmpTmpfs,
    RuntimeDirectory,
    EgressCertificate,
    WorktreeVirtiofs,
    Services,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestBootEvent {
    Init(GuestBootStage),
    InitFailed { stage: GuestBootStage, exit_code: u32 },
    InitUnrecognised,
    TaskStarted,
    TaskListening,
    TaskFailed,
    KernelPanic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MicroVmFailureCause {
    HostSocket,
    VzError {
        operation: VzOperation,
        domain: VzErrorDomain,
        code: i64,
        detail: Option<String>,
        console_tail: Vec<GuestBootEvent>,
    },
    VzCallbackTimeout {
        operation: VzOperation,
        console_tail: Vec<GuestBootEvent>,
    },
    VzCallbackDisconnected {
        operation: VzOperation,
        console_tail: Vec<GuestBootEvent>,
    },
    GuestReadyTimeout {
        console_tail: Vec<GuestBootEvent>,
    },
    VmStopped {
        console_tail: Vec<GuestBootEvent>,
    },
    VmStateError {
        console_tail: Vec<GuestBootEvent>,
    },
}

impl fmt::Display for MicroVmStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Preflight => "preflight",
            Self::Artifact => "artifact",
            Self::Mount => "mount",
            Self::ShareRevalidation => "shareRevalidation",
            Self::Boot => "boot",
            Self::Handshake => "handshake",
            Self::Stream => "stream",
            Self::Egress => "egress",
            Self::Stop => "stop",
            Self::Reconcile => "reconcile",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MicroVmRefusal {
    InvalidSessionId,
    InvalidGuestDigest,
    GuestLayerUnavailable,
    GuestLayerFetchFailed(GuestFetchFailure),
    MissingGuestImage,
    RunnerUnavailable,
    MissingLaunchProfile,
    MissingModel,
    LaunchPathDiscoveryFailed(GuestImageProbeFailure),
    LaunchExecutableUnreadable(GuestImageProbeFailure),
    UserLayerBaseIncompatible,
    GuestLayerInUse,
    GuestBaseViewInUse,
    WrongArchitecture,
    MissingKvm,
    MissingEntitlement,
    InvalidSignature { code: i64 },
    SecurityQueryFailed { code: Option<i64> },
    HypervisorUnavailable,
    SysctlFailed { errno: Option<i32> },
    InvalidSysctlSize { expected: usize, actual: usize },
    MissingSidecar,
    SidecarDigestMismatch,
    SidecarChangeableByOthers,
    UserNamespaceDenied,
    UnsafeWorktree,
    ScratchRootInvalid,
    ScratchSpaceShort { required_bytes: u64, available_bytes: u64 },
    ShareMountMismatch,
    InsufficientIsolation,
    HostLayerMissing(HostLayer),
    SocketPathTooLong,
    UnsupportedGuestCommand,
    InvalidGuestLaunchEnvironment,
    InvalidGuestProtocol,
    GuestTaskProtocol(GuestTaskProtocolViolation),
    GuestProtocolVersionSkew { expected: u8, observed: u8 },
    GuestTaskInputTooLarge { input_bytes: usize, limit_bytes: usize },
    InboxDoorbellDeliveryFailed { exit_code: i32 },
    GuestStreamClosed,
    GuestTaskLaunchFailed,
    GuestTaskBusy,
    PreviewNotReady,
    GuestTaskTimedOut,
    EgressDenied,
    EgressSocketStalled,
    EgressDnsTimedOut,
    DiskLimit,
    ScratchCacheLimit { requested_bytes: u64, cache_bytes: u64 },
    StaleFence,
    HarvestRefused,
    GuestImageUnreadable(GuestImageProbeFailure),
    AccountDiskUnavailable,
    AccountDiskInUse,
    GuestImageOutdated,
    AccountChoiceRequired,
    ProgramMissing { program: HostProgramKind },
    ProgramDownloadFailed { program: HostProgramKind, failure: ProgramDownloadFailure },
    PreviewInstallFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostProgramKind {
    Antigravity,
    ClaudeCode,
}

impl fmt::Display for HostProgramKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Antigravity => "Antigravity",
            Self::ClaudeCode => "Claude Code",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProgramDownloadFailure {
    Unreachable,
    Refused { status: u16 },
    Interrupted,
    ChecksumMismatch,
    InvalidArchive,
    Storage,
}

impl fmt::Display for ProgramDownloadFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => formatter
                .write_str("the publisher's download server cannot be reached, check the network"),
            Self::Refused { status } => {
                write!(formatter, "the download server answered with HTTP {status}")
            }
            Self::Interrupted => formatter.write_str("the download ended early"),
            Self::ChecksumMismatch => {
                formatter.write_str("the file does not match the expected checksum")
            }
            Self::InvalidArchive => formatter.write_str("the archive has unexpected contents"),
            Self::Storage => formatter
                .write_str("the file could not be stored, check free disk space and permissions"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestTaskProtocolViolation {
    FrameLength { observed: u32, limit: usize },
    EventLength { kind: Option<u8>, observed: usize },
    UnknownKind { kind: u8 },
    ExitResidue { observed: u8 },
    ExitCode { observed: i32 },
    OutputFrames { kind: u8, limit: usize },
    OutputBytes { kind: u8, limit: usize },
    SequenceOverflow,
    DroppedBytes { observed: u64 },
    CleanupFailed { marker: u8 },
    TrailingByte { observed: u8 },
    Read { field: GuestTaskReadField, os_error: Option<i32> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestTaskReadField {
    FrameLength,
    FrameBody,
    AfterExit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestFetchFailure {
    ClientUnavailable,
    Unreachable,
    GitHubPackageAccessRequired,
    TokenRefused { status: u16 },
    ManifestRefused { status: u16 },
    BlobRefused { status: u16 },
    ResponseMalformed,
    StagingWrite,
    Truncated,
}

impl fmt::Display for GuestFetchFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClientUnavailable => formatter.write_str("HTTPS client could not be created"),
            Self::Unreachable => formatter.write_str(
                "registry unreachable, check network, proxy and firewall access to ghcr.io",
            ),
            Self::GitHubPackageAccessRequired => formatter.write_str(
                "registry refused the download of GitVane's guest image, try again later",
            ),
            Self::TokenRefused { status } => {
                write!(formatter, "registry refused the access token request with HTTP {status}")
            }
            Self::ManifestRefused { status: 404 } => {
                formatter.write_str("the guest image is not in the registry (HTTP 404)")
            }
            Self::ManifestRefused { status } => {
                write!(formatter, "registry refused the image manifest with HTTP {status}")
            }
            Self::BlobRefused { status } => {
                write!(formatter, "registry refused the layer download with HTTP {status}")
            }
            Self::ResponseMalformed => formatter.write_str("registry response malformed"),
            Self::StagingWrite => formatter.write_str(
                "download could not be written to the cache, check free disk space and permissions",
            ),
            Self::Truncated => formatter.write_str("download ended before the expected size"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestImageProbeFailure {
    PermissionDenied,
    NotADirectory,
    InvalidInput,
    Interrupted,
    TimedOut,
    Unsupported,
    OutOfMemory,
    Other,
}

impl From<std::io::ErrorKind> for GuestImageProbeFailure {
    fn from(kind: std::io::ErrorKind) -> Self {
        match kind {
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            std::io::ErrorKind::NotADirectory => Self::NotADirectory,
            std::io::ErrorKind::InvalidInput => Self::InvalidInput,
            std::io::ErrorKind::Interrupted => Self::Interrupted,
            std::io::ErrorKind::TimedOut => Self::TimedOut,
            std::io::ErrorKind::Unsupported => Self::Unsupported,
            std::io::ErrorKind::OutOfMemory => Self::OutOfMemory,
            _ => Self::Other,
        }
    }
}

impl fmt::Display for GuestImageProbeFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::PermissionDenied => "permission denied",
            Self::NotADirectory => "not a directory",
            Self::InvalidInput => "invalid input",
            Self::Interrupted => "interrupted",
            Self::TimedOut => "timed out",
            Self::Unsupported => "unsupported",
            Self::OutOfMemory => "out of memory",
            Self::Other => "other",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostLayer {
    AppArmorProfiles,
    Landlock,
    VmmFilter,
    ShareSandbox,
    OrdinaryUser,
}

impl fmt::Display for HostLayer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::AppArmorProfiles => {
                "AppArmor is on, but cloud-hypervisor and virtiofsd do not run under the \
                 enforced GitVane profiles, the .deb package loads them with AppArmor 4 or newer"
            }
            Self::Landlock => {
                "without AppArmor GitVane needs Landlock from Linux 6.2 or newer, \
                 this system does not offer it"
            }
            Self::VmmFilter => "cloud-hypervisor did not turn on its own protection",
            Self::ShareSandbox => "virtiofsd did not turn on its own sandbox",
            Self::OrdinaryUser => {
                "GitVane runs as root or in a user namespace, start it as an ordinary user"
            }
        })
    }
}

pub const BYTES_PER_MEGABYTE: u64 = 1_000_000;

impl fmt::Display for MicroVmRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSessionId => formatter.write_str("invalid session ID"),
            Self::InvalidGuestDigest => formatter.write_str("invalid guest digest"),
            Self::GuestLayerUnavailable => formatter.write_str("guest layer unavailable"),
            Self::GuestLayerFetchFailed(failure) => {
                write!(formatter, "guest layer fetch failed: {failure}")
            }
            Self::MissingGuestImage => formatter.write_str("guest image unavailable"),
            Self::RunnerUnavailable => formatter.write_str("microVM runner unavailable"),
            Self::MissingLaunchProfile => formatter.write_str("agent launch profile unavailable"),
            Self::MissingModel => formatter.write_str("agent model unavailable"),
            Self::LaunchPathDiscoveryFailed(failure) => {
                write!(formatter, "agent launch path discovery failed: {failure}")
            }
            Self::LaunchExecutableUnreadable(failure) => {
                write!(formatter, "agent launch executable unreadable: {failure}")
            }
            Self::UserLayerBaseIncompatible => {
                formatter.write_str("user layer is incompatible with the current base image")
            }
            Self::GuestLayerInUse => formatter.write_str("guest layer in use"),
            Self::GuestBaseViewInUse => formatter.write_str("guest base image in use"),
            Self::WrongArchitecture => formatter.write_str("wrong architecture"),
            Self::MissingKvm => formatter.write_str("no read and write access to /dev/kvm"),
            Self::MissingEntitlement => {
                formatter.write_str("virtualization entitlement unavailable")
            }
            Self::InvalidSignature { code } => {
                write!(formatter, "process signature invalid: code {code}")
            }
            Self::SecurityQueryFailed { code } => match code {
                Some(code) => write!(formatter, "process security query failed: code {code}"),
                None => formatter.write_str("process security query failed: code unavailable"),
            },
            Self::HypervisorUnavailable => formatter.write_str("hypervisor unavailable"),
            Self::SysctlFailed { errno } => match errno {
                Some(errno) => write!(formatter, "sysctl query failed: errno {errno}"),
                None => formatter.write_str("sysctl query failed: errno unavailable"),
            },
            Self::InvalidSysctlSize { expected, actual } => {
                write!(formatter, "sysctl value size: expected {expected}, received {actual}")
            }
            Self::MissingSidecar => formatter
                .write_str("the microVM programs cloud-hypervisor and virtiofsd are not installed"),
            Self::SidecarDigestMismatch => formatter.write_str("sidecar digest mismatch"),
            Self::SidecarChangeableByOthers => formatter.write_str(
                "another user can change cloud-hypervisor, virtiofsd or a folder above them, \
                 take that permission away or install GitVane for all users",
            ),
            Self::UserNamespaceDenied => {
                formatter.write_str("this system does not let GitVane create a user namespace")
            }
            Self::UnsafeWorktree => formatter.write_str("unsafe worktree"),
            Self::ScratchRootInvalid => formatter.write_str(
                "the working folder for virtual machines cannot be used, choose a real folder \
                 of your own that no one else can change, on a connected disk",
            ),
            Self::ScratchSpaceShort { required_bytes, available_bytes } => write!(
                formatter,
                "not enough free space in the working folder for virtual machines: \
                 {} MB needed, {} MB free",
                required_bytes.div_ceil(BYTES_PER_MEGABYTE),
                available_bytes / BYTES_PER_MEGABYTE
            ),
            Self::ShareMountMismatch => {
                formatter.write_str("share mount does not match held worktree")
            }
            Self::InsufficientIsolation => formatter.write_str("insufficient isolation"),
            Self::HostLayerMissing(layer) => write!(formatter, "{layer}"),
            Self::SocketPathTooLong => formatter.write_str("Unix socket path too long"),
            Self::UnsupportedGuestCommand => formatter.write_str("unsupported guest command"),
            Self::InvalidGuestLaunchEnvironment => {
                formatter.write_str("invalid guest launch environment")
            }
            Self::InvalidGuestProtocol => formatter.write_str("invalid guest protocol"),
            Self::GuestTaskProtocol(violation) => {
                write!(formatter, "invalid guest task protocol: {violation:?}")
            }
            Self::GuestProtocolVersionSkew { expected, observed } => write!(
                formatter,
                "guest protocol version skew: expected {expected}, observed {observed}"
            ),
            Self::GuestTaskInputTooLarge { input_bytes, limit_bytes } => write!(
                formatter,
                "guest task input {input_bytes} bytes exceeds limit {limit_bytes} bytes"
            ),
            Self::InboxDoorbellDeliveryFailed { exit_code } => {
                write!(formatter, "inbox doorbell delivery failed with exit code {exit_code}")
            }
            Self::GuestStreamClosed => formatter.write_str("guest stream closed"),
            Self::GuestTaskLaunchFailed => formatter.write_str("guest task launch failed"),
            Self::GuestTaskBusy => formatter.write_str("guest task already running"),
            Self::PreviewNotReady => formatter.write_str("preview endpoint not ready"),
            Self::PreviewInstallFailed => formatter.write_str("preview install command failed"),
            Self::GuestTaskTimedOut => formatter.write_str("guest task timed out"),
            Self::EgressDenied => formatter.write_str("egress denied"),
            Self::EgressSocketStalled => formatter.write_str("egress socket stalled"),
            Self::EgressDnsTimedOut => formatter.write_str("egress DNS timed out"),
            Self::DiskLimit => formatter.write_str("disk limit exceeded"),
            Self::ScratchCacheLimit { requested_bytes, cache_bytes } => write!(
                formatter,
                "scratch capacity {requested_bytes} bytes exceeds setup cache limit {cache_bytes} bytes"
            ),
            Self::StaleFence => formatter.write_str("stale fence"),
            Self::HarvestRefused => formatter.write_str("harvest refused"),
            Self::GuestImageUnreadable(failure) => {
                write!(formatter, "guest image unreadable: {failure}")
            }
            Self::GuestImageOutdated => formatter.write_str("virtual machine image too old"),
            Self::AccountDiskUnavailable => formatter
                .write_str("the saved sign-in of this account is unavailable, sign in again"),
            Self::AccountDiskInUse => {
                formatter.write_str("this account is in use by another run or sign-in")
            }
            Self::AccountChoiceRequired => formatter.write_str(
                "several Antigravity accounts are enabled, choose the one this run should use",
            ),
            Self::ProgramMissing { program } => {
                write!(formatter, "{program} is not downloaded yet")
            }
            Self::ProgramDownloadFailed { program, failure } => {
                write!(formatter, "{program} download failed: {failure}")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResidueKind {
    VmProcess,
    VirtioFsProcess,
    Socket,
    Mount,
    Overlay,
    Record,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeardownResidue {
    pub kind: ResidueKind,
    pub identifier: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostOperation {
    Scan,
    Owner,
    PathIdentity,
    ScanJoin,
    Egress,
    EgressJoin,
    Monitor,
    Diagnostic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostPredicate {
    Open,
    Metadata,
    ReadDirectory,
    Stat,
    SameDevice,
    SameMount,
    SupportedType,
    GitDataLink,
    SingleLink,
    SameIdentity,
    Canonicalize,
    CheckoutDisjoint,
    WorktreeOwner,
    Utf8Path,
    AbsolutePath,
    TaskCompleted,
    SharePresent,
    OperationSucceeded,
    DiagnosticWritten,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostFileType {
    Directory,
    Regular,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostMetadata {
    pub device: Option<u64>,
    pub inode: Option<u64>,
    pub owner: Option<u32>,
    pub file_type: Option<HostFileType>,
    pub links: Option<u64>,
    pub mount: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostFailureSource {
    Refused(MicroVmRefusal),
    Failed(Option<MicroVmFailureCause>),
    TaskPanicked,
    TaskCancelled,
    TaskMissing,
    Io,
    WorktreeChanged,
    InvalidRequest,
    Repository { operation: String },
    RepositoryNotFound,
    RepositoryIdentityChanged,
    RepositoryMetadataChanged { role: String },
    RepositoryPathUnavailable,
    Git { operation: String },
    Validation,
    Other,
}

pub const HOST_DIAGNOSTIC_PATH_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostFailureCause {
    pub operation: HostOperation,
    pub phase: MicroVmStage,
    pub relative_path: Vec<u8>,
    pub path_truncated: bool,
    pub predicate: HostPredicate,
    pub source: HostFailureSource,
    pub os_error: Option<i32>,
    pub observed: Option<HostMetadata>,
    pub expected: Option<HostMetadata>,
    pub expected_types: Vec<HostFileType>,
}

impl HostFailureCause {
    pub fn new(operation: HostOperation, phase: MicroVmStage, predicate: HostPredicate) -> Self {
        Self {
            operation,
            phase,
            relative_path: Vec::new(),
            path_truncated: false,
            predicate,
            source: HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree),
            os_error: None,
            observed: None,
            expected: None,
            expected_types: Vec::new(),
        }
    }

    pub fn from_error(error: &crate::Error, phase: MicroVmStage) -> Self {
        if let crate::Error::MicroVmHostRejected { cause } = error.root_cause() {
            return cause.as_ref().clone();
        }
        let phase = match error.root_cause() {
            crate::Error::MicroVmRefused { stage, .. }
            | crate::Error::MicroVmFailed { stage, .. } => *stage,
            _ => phase,
        };
        let operation = if phase == MicroVmStage::Egress {
            HostOperation::Egress
        } else {
            HostOperation::Monitor
        };
        let mut cause = Self::new(operation, phase, HostPredicate::OperationSucceeded);
        cause.source = match error.root_cause() {
            crate::Error::MicroVmRefused { reason, .. } => HostFailureSource::Refused(*reason),
            crate::Error::MicroVmFailed { cause, .. } => HostFailureSource::Failed(cause.clone()),
            crate::Error::AgentRun { reason: crate::AgentRunError::WorktreeChanged { .. } } => {
                HostFailureSource::WorktreeChanged
            }
            crate::Error::AgentRun { reason: crate::AgentRunError::InvalidRequest { .. } } => {
                HostFailureSource::InvalidRequest
            }
            crate::Error::Repo { operation, .. } => {
                HostFailureSource::Repository { operation: (*operation).to_owned() }
            }
            crate::Error::RepositoryNotFound { .. } => HostFailureSource::RepositoryNotFound,
            crate::Error::RepositoryIdentityChanged { .. } => {
                HostFailureSource::RepositoryIdentityChanged
            }
            crate::Error::RepositoryMetadataChanged { role, .. } => {
                HostFailureSource::RepositoryMetadataChanged { role: (*role).to_owned() }
            }
            error if error.is_repository_unavailable() => {
                HostFailureSource::RepositoryPathUnavailable
            }
            crate::Error::Git { operation, .. } => {
                HostFailureSource::Git { operation: (*operation).to_owned() }
            }
            error if error.validation_reason().is_some() => HostFailureSource::Validation,
            _ => HostFailureSource::Other,
        };
        cause
    }

    pub fn at_path(mut self, relative_path: &[u8]) -> Self {
        self.path_truncated = relative_path.len() > HOST_DIAGNOSTIC_PATH_BYTES;
        self.relative_path =
            relative_path[..relative_path.len().min(HOST_DIAGNOSTIC_PATH_BYTES)].to_vec();
        self
    }
}

const PATH_CUT: &str = "...";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostProblem<'a> {
    LinkLoop,
    LinkOutside,
    LinkIntoGitData,
    UnsupportedType,
    HardLink,
    OtherMount,
    Changed,
    Unreadable(Option<i32>),
    HoldsCheckout,
    ForeignFolder,
    PathUnusable,
    Refused(&'a MicroVmRefusal),
    StepFailed,
}

impl HostFailureCause {
    pub fn shown_path(&self) -> Option<String> {
        if self.relative_path.is_empty() {
            return None;
        }
        let mut shown = String::from("`");
        for character in String::from_utf8_lossy(&self.relative_path).chars() {
            if crate::stderr_tail::is_invisible(character) {
                shown.extend(character.escape_unicode());
            } else {
                shown.push(character);
            }
        }
        if self.path_truncated {
            shown.push_str(PATH_CUT);
        }
        shown.push('`');
        Some(shown)
    }

    pub fn is_before_start(&self) -> bool {
        matches!(
            self.phase,
            MicroVmStage::Preflight
                | MicroVmStage::Artifact
                | MicroVmStage::Mount
                | MicroVmStage::Boot
                | MicroVmStage::Handshake
        )
    }

    pub fn problem(&self) -> HostProblem<'_> {
        let is_link =
            self.observed.is_some_and(|found| found.file_type == Some(HostFileType::Symlink));
        match self.predicate {
            HostPredicate::SupportedType if is_link && self.os_error.is_some() => {
                HostProblem::LinkLoop
            }
            HostPredicate::SupportedType if is_link => HostProblem::LinkOutside,
            HostPredicate::GitDataLink => HostProblem::LinkIntoGitData,
            HostPredicate::SupportedType => HostProblem::UnsupportedType,
            HostPredicate::SingleLink => HostProblem::HardLink,
            HostPredicate::SameDevice | HostPredicate::SameMount => HostProblem::OtherMount,
            HostPredicate::SameIdentity => HostProblem::Changed,
            HostPredicate::Open
            | HostPredicate::Metadata
            | HostPredicate::ReadDirectory
            | HostPredicate::Stat
            | HostPredicate::Canonicalize
                if self.operation != HostOperation::Egress =>
            {
                HostProblem::Unreadable(self.os_error)
            }
            HostPredicate::CheckoutDisjoint => HostProblem::HoldsCheckout,
            HostPredicate::WorktreeOwner => HostProblem::ForeignFolder,
            HostPredicate::Utf8Path | HostPredicate::AbsolutePath => HostProblem::PathUnusable,
            _ => match &self.source {
                HostFailureSource::Refused(reason) if *reason != MicroVmRefusal::UnsafeWorktree => {
                    HostProblem::Refused(reason)
                }
                _ => HostProblem::StepFailed,
            },
        }
    }
}

impl fmt::Display for HostFailureCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.is_before_start() {
            true => "GitVane did not start the agent: ",
            false => "GitVane stopped the agent: ",
        })?;
        let path = match self.shown_path() {
            Some(path) => path,
            None => "the working folder of the run".to_owned(),
        };
        match self.problem() {
            HostProblem::LinkLoop => {
                write!(formatter, "the link {path} leads through too many other links")
            }
            HostProblem::LinkOutside => {
                write!(formatter, "the link {path} points outside the repository")
            }
            HostProblem::LinkIntoGitData => {
                write!(formatter, "the link {path} points into the Git data of the run")
            }
            HostProblem::UnsupportedType => {
                write!(formatter, "{path} is not a file, a folder or a link")
            }
            HostProblem::HardLink => {
                write!(formatter, "the file {path} is shared with another place (hard link)")
            }
            HostProblem::OtherMount => write!(formatter, "{path} is on another disk or mount"),
            HostProblem::Changed => write!(formatter, "{path} changed while GitVane checked it"),
            HostProblem::Unreadable(None) => write!(formatter, "GitVane could not read {path}"),
            HostProblem::Unreadable(Some(code)) => write!(
                formatter,
                "GitVane could not read {path}: {}",
                std::io::Error::from_raw_os_error(code)
            ),
            HostProblem::HoldsCheckout => formatter
                .write_str("the working folder of the run contains the repository you have open"),
            HostProblem::ForeignFolder => formatter
                .write_str("the working folder of the run is not the one GitVane created for it"),
            HostProblem::PathUnusable => {
                formatter.write_str("the path of the repository cannot be used")
            }
            HostProblem::Refused(reason) => write!(formatter, "{reason}"),
            HostProblem::StepFailed => {
                formatter.write_str("a step of GitVane on this computer failed")
            }
        }
    }
}
