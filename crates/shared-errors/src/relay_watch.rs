#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RelayWatchError {
    #[error("relay watch configuration is invalid")]
    InvalidConfiguration,
    #[error("relay watch connection timed out")]
    ConnectTimeout,
    #[error("relay watch connection became idle")]
    IdleTimeout,
    #[error("relay watch transport failed")]
    Transport,
    #[error("relay watch authorization failed")]
    Unauthorized,
    #[error("relay does not support watching")]
    WatchNotSupported,
    #[error("relay watch session limit exceeded")]
    SessionsExceeded,
    #[error("relay watch message limit exceeded")]
    MessagesExceeded,
    #[error("relay watch pool is exhausted")]
    PoolExhausted,
    #[error("relay watch internal failure")]
    Internal,
    #[error("relay watch request was rejected")]
    Rejected,
    #[error("relay watch message is malformed")]
    MalformedMessage,
    #[error("relay watch message exceeds its size limit")]
    MessageTooLarge,
}
