#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
pub enum CompanionRejection {
    #[error("this device is not paired with GitVane")]
    NotPaired,
    #[error("the pairing code is wrong, expired or already used")]
    PairingRefused,
    #[error("too many companion devices are paired; revoke one first")]
    DeviceLimit,
    #[error("this device is not allowed to do that; allow it in GitVane first")]
    CapabilityMissing,
    #[error("the companion request is malformed")]
    MalformedRequest,
    #[error("the repository is not open in GitVane")]
    RepositoryUnknown,
    #[error("the review is not stored on this computer; open it in GitVane first")]
    ReviewUnknown,
    #[error("the approval is no longer waiting for a decision")]
    ApprovalSettled,
    #[error("this computer has no network address a phone can reach")]
    NoAddress,
    #[error("the pairing code could not be drawn")]
    CodeUnavailable,
}
