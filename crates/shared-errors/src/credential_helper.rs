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
    #[error("is not running, so the sign-in was not kept")]
    NotKept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AccessRefusal {
    #[error("refused the sign-in of")]
    SignIn,
    #[error("denied access to")]
    Denied,
    #[error("found no such repository for")]
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HelperAnswer {
    #[error("the Git credential helper has no sign-in for it")]
    Missing,
    #[error("the sign-in from the Git credential helper was refused too")]
    Refused,
    #[error("the Git credential helper '{helper}' {failure}")]
    Failed { helper: String, failure: CredentialHelperFailure },
}
