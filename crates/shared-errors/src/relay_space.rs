use serde::Deserialize;
use serde::de::IntoDeserializer;
use serde::de::value::{Error as CodeError, StrDeserializer};

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayRefusal {
    Unauthorized,
    Forbidden,
    ClientWindowExceeded,
    HookWindowExceeded,
    HookCapExceeded,
    SpaceCapExceeded,
    InvalidSeqs,
    EnrollmentLinkAttemptsExceeded,
    IdentityQuotaExceeded,
    ClientRegistrationsExceeded,
    GlobalRegistrationsExceeded,
    PoolExhausted,
    ClientConcurrencyExceeded,
    PendingCapExceeded,
    AdvisoryLockSaturated,
    EnrollmentCodesExhausted,
    SyncSessionsExceeded,
    SyncMessagesExceeded,
    SyncSessionExpired,
    NotFound,
    BlobTooLarge,
    StorageQuotaExceeded,
    IndexFull,
    InvalidHash,
    InvalidSignature,
    MalformedMessage,
    EndpointKeyInUse,
    InvalidEndpointKey,
    InvalidEndpointProof,
    AuthorizationPending,
    SlowDown,
    AccessDenied,
    ExpiredToken,
    Internal,
    Lagged,
    WatchLagged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum RelaySpaceError {
    #[error("relay refused the space request: {0:?}")]
    Relay(RelayRefusal),
    #[error("relay sent an unknown error code")]
    UnknownCode,
    #[error("space data exceeds its size limit")]
    TooLarge,
    #[error("space data is malformed")]
    Malformed,
    #[error("space data uses a version this build does not support")]
    UnsupportedVersion,
    #[error("relay sent other data than the requested entry")]
    WrongContent,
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
    #[error("space key slot of this device does not open")]
    SlotRefused,
    #[error("space admission was already used")]
    AdmissionSpent,
    #[error("space entry reuses an operation id of its document")]
    ReusedOperation { author: [u8; 32] },
    #[error("the space holds no other version of this document to take")]
    NoSpaceVersion,
    #[error("no linked repository still trusts this device after its removal")]
    NoTrustToDrop,
    #[error("space is not stored on this device")]
    NotStored,
    #[error("reviews of a repository linked to a space are not published to git")]
    LinkedToSpace,
    #[error("reviews that were shared with a space need consent before git publishing")]
    UnlinkedFromSpace,
    #[error("repository is or was linked to another space")]
    LinkedElsewhere { space: [u8; 16] },
    #[error("another process is reading this space")]
    Busy,
    #[error("a device cannot remove itself from a space")]
    OwnDevice,
    #[error("space admission code belongs to another relay")]
    WrongRelay,
    #[error("space work was interrupted and must be opened again")]
    Interrupted,
    #[error("the space is full; a device of the account that owns it has to make room")]
    OwnerMakesRoom,
    #[error("the relay is too old to make room in a space safely")]
    OutdatedRelay,
}

impl RelaySpaceError {
    pub fn from_relay_code(code: &str) -> Result<Self> {
        let text: StrDeserializer<'_, CodeError> = code.into_deserializer();
        RelayRefusal::deserialize(text)
            .map(Self::Relay)
            .map_err(|_| Error::RelaySpace { reason: Self::UnknownCode })
    }
}
