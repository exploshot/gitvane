use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::io::{self, Read};
use std::net::IpAddr;

use crate::{AgentRunId, IsolationClass};

pub use shared_errors::microvm::{MicroVmSessionId, ResidueKind, TeardownResidue};

const GUEST_DIGEST_HEX_BYTES: usize = 64;
const SHA256_BYTES: usize = 32;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const OVERSIZE_PROBE_BYTES: u64 = 1;
pub const MAX_EGRESS_BODY_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_SESSION_EVENT_BYTES: usize = 64 * 1024;
pub const MAX_EGRESS_HOST_BYTES: usize = 253;
const MAX_DNS_LABEL_BYTES: usize = 63;

pub fn valid_egress_host_pattern(pattern: &str) -> bool {
    let host = match pattern.strip_prefix("*.") {
        Some(suffix) => suffix,
        None => pattern,
    };
    let alphanumeric = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    pattern.len() <= MAX_EGRESS_HOST_BYTES
        && host.contains('.')
        && host.parse::<IpAddr>().is_err()
        && host.split('.').map(str::as_bytes).all(|label| {
            label.len() <= MAX_DNS_LABEL_BYTES
                && label.first().is_some_and(alphanumeric)
                && label.last().is_some_and(alphanumeric)
                && label.iter().all(|byte| alphanumeric(byte) || *byte == b'-')
        })
}

#[derive(Debug)]
pub struct BoundedSha256 {
    pub bytes: u64,
    pub digest: [u8; SHA256_BYTES],
}

impl BoundedSha256 {
    pub fn hex_digest(&self) -> String {
        self.digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

pub fn read_bounded_sha256(
    reader: &mut impl Read,
    expected_bytes: u64,
    limit: u64,
) -> io::Result<BoundedSha256> {
    if expected_bytes == 0 || expected_bytes > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let bound = limit.checked_add(OVERSIZE_PROBE_BYTES).ok_or(io::ErrorKind::InvalidInput)?;
    let mut bounded = reader.take(bound);
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    let mut bytes = 0_u64;
    loop {
        let count = bounded.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes = bytes.checked_add(count as u64).ok_or(io::ErrorKind::InvalidData)?;
        if bytes > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        digest.update(&buffer[..count]);
    }
    if bytes != expected_bytes {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(BoundedSha256 { bytes, digest: digest.finalize().into() })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestArchitecture {
    Aarch64,
    X86_64,
}

pub fn host_guest_architecture() -> Option<GuestArchitecture> {
    #[cfg(target_arch = "aarch64")]
    {
        Some(GuestArchitecture::Aarch64)
    }
    #[cfg(target_arch = "x86_64")]
    {
        Some(GuestArchitecture::X86_64)
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MicroVmState {
    Preparing,
    Booting,
    Ready,
    Stopping,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestExit {
    Code { code: i32 },
    Signal { signal: i32 },
    Refused { reason: MicroVmRefusal },
    SubscriptionRefreshFailed,
    ModelKeyRefused { reason: shared_errors::ModelKeyRefusal },
    Failed { stage: MicroVmStage },
    HostRejected { cause: Box<shared_errors::HostFailureCause> },
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EgressDenyReason {
    HostNotAllowed,
    HostApprovalRequired,
    FlowLimit,
    SocketStalled,
    ResolutionTimedOut,
    AddressForbidden,
    InvalidRequest,
    RedirectNotAllowed,
    ResolutionChanged,
    CredentialUnavailable,
    PathNotAllowed,
    ForeignCredential,
    RequestTooLarge,
    IdentityUnverified,
    TransportFailed,
    KnownHostBlocked,
}

impl EgressDenyReason {
    pub fn recorded(self) -> Self {
        match self {
            Self::KnownHostBlocked => Self::HostNotAllowed,
            reason => reason,
        }
    }

    pub fn decides_the_run(self) -> bool {
        !matches!(self, Self::PathNotAllowed | Self::IdentityUnverified | Self::KnownHostBlocked)
    }
}

pub const EGRESS_HTTPS_PORT: u16 = 443;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<u8>", into = "Vec<u8>")]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    OutputCutOff {
        sequence: u64,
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
        status: Option<u16>,
        #[serde(rename = "elapsedMs")]
        elapsed_ms: u64,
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
            | Self::OutputCutOff { sequence }
            | Self::OutputFrameLimitExceeded { sequence }
            | Self::EgressDenied { sequence, .. }
            | Self::EgressAllowed { sequence, .. }
            | Self::Exited { sequence, .. } => *sequence,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScratchUsage {
    NotMeasured,
    Measured(u64),
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeardownReport {
    pub session_id: MicroVmSessionId,
    pub scratch_usage: ScratchUsage,
    pub guest_stopped: bool,
    pub sidecars_reaped: bool,
    pub mounts_released: bool,
    pub overlay_removed: bool,
    pub residue: Vec<TeardownResidue>,
}
