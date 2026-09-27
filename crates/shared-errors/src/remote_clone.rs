#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RemoteCloneRefusal {
    #[error("clone schema version is not supported")]
    InvalidSchemaVersion,
    #[error("clone url is malformed or unsafe")]
    InvalidUrl,
    #[error("clone url must not contain embedded credentials")]
    EmbeddedCredentials,
    #[error("clone url transport is not supported")]
    UnsupportedTransport,
    #[error("clone destination is malformed or unsafe")]
    InvalidDestination,
    #[error("clone progress frame is malformed")]
    InvalidFrame,
    #[error("clone progress sequence is stale or discontinuous")]
    StaleSequence,
    #[error("clone progress stage moved backwards")]
    StageRegressed,
    #[error("clone job capacity for this session is exhausted")]
    JobCapacity,
    #[error("clone job already delivered its terminal update")]
    TerminalAlreadyDelivered,
    #[error("clone job id was not found")]
    UnknownJob,
    #[error("local clone destination was not confirmed by the user")]
    ConsentDeclined,
}
