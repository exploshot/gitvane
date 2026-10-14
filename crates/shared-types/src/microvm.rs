use serde::{Deserialize, Serialize};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use specta::Type;

use crate::{AgentRunId, IsolationClass};

pub use shared_errors::microvm::{MicroVmSessionId, ResidueKind, TeardownResidue};

const GUEST_DIGEST_HEX_BYTES: usize = 64;
pub const MAX_SESSION_EVENT_BYTES: usize = 64 * 1024;
pub const MAX_EGRESS_HOST_BYTES: usize = 253;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum GuestArchitecture {
    Aarch64,
    X86_64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MicroVmState {
    Preparing,
    Booting,
    Ready,
    Stopping,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", try_from = "SessionDescriptionWire")]
pub struct SessionDescription {
    pub session_id: MicroVmSessionId,
    pub run_id: AgentRunId,
    isolation: IsolationClass,
    pub architecture: GuestArchitecture,
    pub state: MicroVmState,
    pub scratch_used_bytes: Option<u64>,
    guest_manifest_sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionDescriptionWire {
    session_id: MicroVmSessionId,
    run_id: AgentRunId,
    isolation: IsolationClass,
    architecture: GuestArchitecture,
    state: MicroVmState,
    scratch_used_bytes: Option<u64>,
    guest_manifest_sha256: String,
}

impl SessionDescription {
    pub fn new(
        run: AgentRunId,
        isolation: IsolationClass,
        arch: GuestArchitecture,
        digest: String,
    ) -> Result<Self> {
        validate_isolation(isolation)?;
        validate_digest(&digest)?;
        let session_id = MicroVmSessionId::try_from(AgentRunId::generate()?.to_hex())?;
        Ok(Self {
            session_id,
            run_id: run,
            isolation,
            architecture: arch,
            state: MicroVmState::Preparing,
            scratch_used_bytes: None,
            guest_manifest_sha256: digest,
        })
    }

    pub fn isolation(&self) -> IsolationClass {
        self.isolation
    }

    pub fn guest_manifest_sha256(&self) -> &str {
        &self.guest_manifest_sha256
    }

    pub fn with_scratch_used_bytes(mut self, scratch_used_bytes: Option<u64>) -> Self {
        self.scratch_used_bytes = scratch_used_bytes;
        self
    }
}

impl TryFrom<SessionDescriptionWire> for SessionDescription {
    type Error = Error;

    fn try_from(value: SessionDescriptionWire) -> Result<Self> {
        validate_isolation(value.isolation)?;
        validate_digest(&value.guest_manifest_sha256)?;
        Ok(Self {
            session_id: value.session_id,
            run_id: value.run_id,
            isolation: value.isolation,
            architecture: value.architecture,
            state: value.state,
            scratch_used_bytes: value.scratch_used_bytes,
            guest_manifest_sha256: value.guest_manifest_sha256,
        })
    }
}

fn validate_isolation(isolation: IsolationClass) -> Result<()> {
    if isolation != IsolationClass::MicroVm {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation,
        });
    }
    Ok(())
}

fn validate_digest(digest: &str) -> Result<()> {
    if digest.len() != GUEST_DIGEST_HEX_BYTES
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum GuestExit {
    Code { code: i32 },
    Signal { signal: i32 },
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum EgressDenyReason {
    HostNotAllowed,
    AddressForbidden,
    InvalidRequest,
    RedirectNotAllowed,
    ResolutionChanged,
    CredentialUnavailable,
    TransportFailed,
}

pub const EGRESS_HTTPS_PORT: u16 = 443;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(try_from = "Vec<u8>", into = "Vec<u8>")]
#[specta(transparent)]
pub struct EventBytes(Vec<u8>);

impl EventBytes {
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
}

impl TryFrom<Vec<u8>> for EventBytes {
    type Error = Error;

    fn try_from(bytes: Vec<u8>) -> Result<Self> {
        if bytes.len() > MAX_SESSION_EVENT_BYTES {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            });
        }
        Ok(Self(bytes))
    }
}

impl From<EventBytes> for Vec<u8> {
    fn from(bytes: EventBytes) -> Self {
        bytes.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(try_from = "String", into = "String")]
#[specta(transparent)]
pub struct EgressHost(String);

impl EgressHost {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for EgressHost {
    type Error = Error;

    fn try_from(host: String) -> Result<Self> {
        if host.is_empty()
            || host.len() > MAX_EGRESS_HOST_BYTES
            || host
                .chars()
                .any(|character| character.is_control() || matches!(character, '/' | '\\'))
        {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Egress,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            });
        }
        Ok(Self(host))
    }
}

impl From<EgressHost> for String {
    fn from(host: EgressHost) -> Self {
        host.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SessionEvent {
    Stdout {
        sequence: u64,
        bytes: EventBytes,
    },
    Stderr {
        sequence: u64,
        bytes: EventBytes,
    },
    OutputTruncated {
        sequence: u64,
        #[serde(rename = "droppedBytes")]
        dropped_bytes: u64,
    },
    OutputFrameLimitExceeded {
        sequence: u64,
    },
    EgressDenied {
        sequence: u64,
        host: EgressHost,
        reason: EgressDenyReason,
    },
    EgressAllowed {
        sequence: u64,
        host: EgressHost,
    },
    Exited {
        sequence: u64,
        outcome: GuestExit,
    },
}

impl SessionEvent {
    pub fn sequence(&self) -> u64 {
        match self {
            Self::Stdout { sequence, .. }
            | Self::Stderr { sequence, .. }
            | Self::OutputTruncated { sequence, .. }
            | Self::OutputFrameLimitExceeded { sequence }
            | Self::EgressDenied { sequence, .. }
            | Self::EgressAllowed { sequence, .. }
            | Self::Exited { sequence, .. } => *sequence,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TeardownReport {
    pub session_id: MicroVmSessionId,
    pub scratch_used_bytes: Option<u64>,
    pub guest_stopped: bool,
    pub sidecars_reaped: bool,
    pub mounts_released: bool,
    pub overlay_removed: bool,
    pub residue: Vec<TeardownResidue>,
}
