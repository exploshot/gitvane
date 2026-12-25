#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CredentialHelperFailure {
    #[error("was not found")]
    NotFound,
    #[error("could not be started")]
    NotStarted,
    #[error("failed")]
    Failed,
    #[error("did not answer in time")]
    TimedOut,
}
