use serde::{Deserialize, Serialize};
use specta::Type;
use std::fmt;

const SESSION_ID_HEX_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(try_from = "String", into = "String")]
#[specta(transparent)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MicroVmStage {
    Preflight,
    Artifact,
    Mount,
    Boot,
    Handshake,
    Stream,
    Egress,
    Stop,
    Reconcile,
}

impl fmt::Display for MicroVmStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Preflight => "preflight",
            Self::Artifact => "artifact",
            Self::Mount => "mount",
            Self::Boot => "boot",
            Self::Handshake => "handshake",
            Self::Stream => "stream",
            Self::Egress => "egress",
            Self::Stop => "stop",
            Self::Reconcile => "reconcile",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MicroVmRefusal {
    InvalidSessionId,
    InvalidGuestDigest,
    WrongArchitecture,
    MissingKvm,
    MissingEntitlement,
    MissingSidecar,
    SidecarDigestMismatch,
    UserNamespaceDenied,
    UnsafeWorktree,
    ShareMountMismatch,
    InsufficientIsolation,
    UnsupportedGuestCommand,
    InvalidGuestProtocol,
    GuestTaskTimedOut,
    EgressDenied,
    DiskLimit,
    StaleFence,
    HarvestRefused,
    GuestImageUnreadable(GuestImageProbeFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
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

impl fmt::Display for MicroVmRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Self::GuestImageUnreadable(failure) = self {
            return write!(formatter, "guest image unreadable: {failure}");
        }
        formatter.write_str(match self {
            Self::InvalidSessionId => "invalid session ID",
            Self::InvalidGuestDigest => "invalid guest digest",
            Self::WrongArchitecture => "wrong architecture",
            Self::MissingKvm => "KVM unavailable",
            Self::MissingEntitlement => "virtualization entitlement unavailable",
            Self::MissingSidecar => "sidecar unavailable",
            Self::SidecarDigestMismatch => "sidecar digest mismatch",
            Self::UserNamespaceDenied => "user namespace denied",
            Self::UnsafeWorktree => "unsafe worktree",
            Self::ShareMountMismatch => "share mount does not match held worktree",
            Self::InsufficientIsolation => "insufficient isolation",
            Self::UnsupportedGuestCommand => "unsupported guest command",
            Self::InvalidGuestProtocol => "invalid guest protocol",
            Self::GuestTaskTimedOut => "guest task timed out",
            Self::EgressDenied => "egress denied",
            Self::DiskLimit => "disk limit exceeded",
            Self::StaleFence => "stale fence",
            Self::HarvestRefused => "harvest refused",
            Self::GuestImageUnreadable(_) => "guest image unreadable",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ResidueKind {
    VmProcess,
    VirtioFsProcess,
    Socket,
    Mount,
    Overlay,
    Record,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TeardownResidue {
    pub kind: ResidueKind,
    pub identifier: String,
}
