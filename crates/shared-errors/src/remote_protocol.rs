#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RemoteProtocolRefusal {
    #[error("frame exceeds the negotiated byte limit")]
    FrameTooLarge,
    #[error("remote envelope is malformed")]
    InvalidEnvelope,
    #[error("remote identifier is malformed")]
    InvalidIdentifier,
    #[error("remote text is malformed or exceeds its limit")]
    InvalidText,
    #[error("protocol version is not supported")]
    UnsupportedVersion,
    #[error("handshake nonce does not match")]
    NonceMismatch,
    #[error("negotiated limits are invalid")]
    InvalidLimits,
    #[error("remote session does not match")]
    SessionMismatch,
    #[error("daemon incarnation does not match")]
    IncarnationMismatch,
    #[error("repository grant does not match")]
    GrantMismatch,
    #[error("request identifier was replayed or reordered")]
    ReplayedRequest,
    #[error("response does not match its pending request")]
    ResponseMismatch,
}
