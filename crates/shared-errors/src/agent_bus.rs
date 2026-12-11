#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AgentBusRejection {
    #[error("bus principal is unknown")]
    UnknownPrincipal,
    #[error("bus thread is unknown")]
    UnknownThread,
    #[error("bus grant denied")]
    GrantDenied,
    #[error("bus mailbox refused delivery")]
    MailboxRefused,
    #[error("bus mailbox is holding delivery")]
    MailboxHeld,
    #[error("bus mailbox is full")]
    QueueFull,
    #[error("bus subscription capacity is exhausted")]
    SubscriptionCapacity,
    #[error("bus idempotency key conflicts with an existing message")]
    DuplicateKeyConflict,
    #[error("bus message body is too large")]
    BodyTooLarge,
    #[error("bus message body is invalid")]
    InvalidBody,
    #[error("bus message reference is invalid")]
    InvalidReference,
    #[error("bus sender rate limit exceeded")]
    RateLimited,
    #[error("bus thread hop limit exceeded")]
    HopLimit,
    #[error("bus delivery lease was lost")]
    LeaseLost,
    #[error("bus delivery claim expired")]
    ClaimExpired,
    #[error("bus clock moved backwards")]
    ClockRegression,
    #[error("bus cursor expired")]
    CursorExpired,
    #[error("bus storage is unavailable")]
    StorageUnavailable,
    #[error("bus database requires a local filesystem")]
    NetworkMountRefused,
    #[error("another GUI owns the bus database")]
    GuiOwnerBusy,
}
