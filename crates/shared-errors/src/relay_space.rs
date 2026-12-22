use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum RelaySpaceError {
    #[error("relay refused the space request: unauthorized")]
    Unauthorized,
    #[error("relay refused the space request: forbidden")]
    Forbidden,
    #[error("relay refused the space request: client window exceeded")]
    ClientWindowExceeded,
    #[error("relay refused the space request: hook window exceeded")]
    HookWindowExceeded,
    #[error("relay refused the space request: hook cap exceeded")]
    HookCapExceeded,
    #[error("relay refused the space request: space cap exceeded")]
    SpaceCapExceeded,
    #[error("relay refused the space request: invalid seqs")]
    InvalidSeqs,
    #[error("relay refused the space request: enrollment link attempts exceeded")]
    EnrollmentLinkAttemptsExceeded,
    #[error("relay refused the space request: identity quota exceeded")]
    IdentityQuotaExceeded,
    #[error("relay refused the space request: client registrations exceeded")]
    ClientRegistrationsExceeded,
    #[error("relay refused the space request: global registrations exceeded")]
    GlobalRegistrationsExceeded,
    #[error("relay refused the space request: pool exhausted")]
    PoolExhausted,
    #[error("relay refused the space request: client concurrency exceeded")]
    ClientConcurrencyExceeded,
    #[error("relay refused the space request: pending cap exceeded")]
    PendingCapExceeded,
    #[error("relay refused the space request: advisory lock saturated")]
    AdvisoryLockSaturated,
    #[error("relay refused the space request: enrollment codes exhausted")]
    EnrollmentCodesExhausted,
    #[error("relay refused the space request: sync sessions exceeded")]
    SyncSessionsExceeded,
    #[error("relay refused the space request: sync messages exceeded")]
    SyncMessagesExceeded,
    #[error("relay refused the space request: sync session expired")]
    SyncSessionExpired,
    #[error("relay refused the space request: not found")]
    NotFound,
    #[error("relay refused the space request: blob too large")]
    BlobTooLarge,
    #[error("relay refused the space request: storage quota exceeded")]
    StorageQuotaExceeded,
    #[error("relay refused the space request: invalid hash")]
    InvalidHash,
    #[error("relay refused the space request: invalid signature")]
    InvalidSignature,
    #[error("relay refused the space request: malformed message")]
    MalformedMessage,
    #[error("relay refused the space request: endpoint key in use")]
    EndpointKeyInUse,
    #[error("relay refused the space request: invalid endpoint key")]
    InvalidEndpointKey,
    #[error("relay refused the space request: invalid endpoint proof")]
    InvalidEndpointProof,
    #[error("relay refused the space request: authorization pending")]
    AuthorizationPending,
    #[error("relay refused the space request: slow down")]
    SlowDown,
    #[error("relay refused the space request: access denied")]
    AccessDenied,
    #[error("relay refused the space request: expired token")]
    ExpiredToken,
    #[error("relay refused the space request: internal")]
    RelayInternal,
    #[error("relay refused the space request: lagged")]
    Lagged,
    #[error("relay refused the space request: watch lagged")]
    WatchLagged,
    #[error("relay sent an unknown error code")]
    UnknownCode,
    #[error("space data exceeds its size limit")]
    TooLarge,
    #[error("space data is malformed")]
    Malformed,
    #[error("space data uses a version this build does not support")]
    UnsupportedVersion,
    #[error("space data belongs to another space")]
    WrongSpace,
    #[error("space data failed authentication")]
    Unauthentic,
    #[error("space key epoch is unknown")]
    UnknownEpoch,
    #[error("space entry author is not a current device")]
    UnknownAuthor,
    #[error("space change needs an admin device")]
    NotAdmin,
    #[error("space key record does not extend the chain")]
    BrokenChain,
    #[error("space key record forks an accepted record")]
    ForeignBranch,
    #[error("space key record does not admit this device")]
    NotAdmitted,
    #[error("this device was removed from the space")]
    DeviceRemoved,
    #[error("space holds the maximum number of devices")]
    DeviceLimit,
    #[error("space already holds this device")]
    DuplicateDevice,
    #[error("space does not hold this device")]
    UnknownDevice,
    #[error("space change would leave no admin device")]
    NoAdminLeft,
    #[error("personal documents are not shared with a space")]
    PersonalDocument,
    #[error("space entry is not an update export")]
    SnapshotRefused,
    #[error("operating system randomness is unavailable")]
    RandomUnavailable,
    #[error("space key operation failed")]
    CryptoFailed,
    #[error("space entry reuses an operation id of its document")]
    ReusedOperation { author: [u8; 32] },
}

pub const RELAY_SPACE_CODES: &[(&str, RelaySpaceError)] = &[
    ("unauthorized", RelaySpaceError::Unauthorized),
    ("forbidden", RelaySpaceError::Forbidden),
    ("client_window_exceeded", RelaySpaceError::ClientWindowExceeded),
    ("hook_window_exceeded", RelaySpaceError::HookWindowExceeded),
    ("hook_cap_exceeded", RelaySpaceError::HookCapExceeded),
    ("space_cap_exceeded", RelaySpaceError::SpaceCapExceeded),
    ("invalid_seqs", RelaySpaceError::InvalidSeqs),
    ("enrollment_link_attempts_exceeded", RelaySpaceError::EnrollmentLinkAttemptsExceeded),
    ("identity_quota_exceeded", RelaySpaceError::IdentityQuotaExceeded),
    ("client_registrations_exceeded", RelaySpaceError::ClientRegistrationsExceeded),
    ("global_registrations_exceeded", RelaySpaceError::GlobalRegistrationsExceeded),
    ("pool_exhausted", RelaySpaceError::PoolExhausted),
    ("client_concurrency_exceeded", RelaySpaceError::ClientConcurrencyExceeded),
    ("pending_cap_exceeded", RelaySpaceError::PendingCapExceeded),
    ("advisory_lock_saturated", RelaySpaceError::AdvisoryLockSaturated),
    ("enrollment_codes_exhausted", RelaySpaceError::EnrollmentCodesExhausted),
    ("sync_sessions_exceeded", RelaySpaceError::SyncSessionsExceeded),
    ("sync_messages_exceeded", RelaySpaceError::SyncMessagesExceeded),
    ("sync_session_expired", RelaySpaceError::SyncSessionExpired),
    ("not_found", RelaySpaceError::NotFound),
    ("blob_too_large", RelaySpaceError::BlobTooLarge),
    ("storage_quota_exceeded", RelaySpaceError::StorageQuotaExceeded),
    ("invalid_hash", RelaySpaceError::InvalidHash),
    ("invalid_signature", RelaySpaceError::InvalidSignature),
    ("malformed_message", RelaySpaceError::MalformedMessage),
    ("endpoint_key_in_use", RelaySpaceError::EndpointKeyInUse),
    ("invalid_endpoint_key", RelaySpaceError::InvalidEndpointKey),
    ("invalid_endpoint_proof", RelaySpaceError::InvalidEndpointProof),
    ("authorization_pending", RelaySpaceError::AuthorizationPending),
    ("slow_down", RelaySpaceError::SlowDown),
    ("access_denied", RelaySpaceError::AccessDenied),
    ("expired_token", RelaySpaceError::ExpiredToken),
    ("internal", RelaySpaceError::RelayInternal),
    ("lagged", RelaySpaceError::Lagged),
    ("watch_lagged", RelaySpaceError::WatchLagged),
];

impl RelaySpaceError {
    pub fn from_relay_code(code: &str) -> Result<Self> {
        RELAY_SPACE_CODES
            .iter()
            .find_map(|(candidate, reason)| (*candidate == code).then_some(*reason))
            .ok_or(Error::RelaySpace { reason: Self::UnknownCode })
    }
}
