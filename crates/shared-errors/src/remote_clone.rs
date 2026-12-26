#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RemoteCloneRefusal {
    #[error("clone schema version is not supported")]
    InvalidSchemaVersion,
    #[error(
        "this is not a complete repository address; use https://, ssh://, git@host:owner/name or a folder path"
    )]
    InvalidUrl,
    #[error("remove the user name and password from the address")]
    EmbeddedCredentials,
    #[error(
        "this kind of address is not supported; use https://, ssh://, git@host:owner/name, file:// or a folder path"
    )]
    UnsupportedTransport,
    #[error("choose another destination folder or name")]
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
    #[error("local clone destination was not confirmed by the user")]
    ConsentDeclined,
}
