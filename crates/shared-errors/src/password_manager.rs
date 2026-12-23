#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PasswordManagerError {
    #[error("the 1Password command line program op was not found")]
    Missing,
    #[error("the 1Password command line program op is too old")]
    TooOld,
    #[error("1Password does not answer; start it and turn on its command line integration")]
    AppUnavailable,
    #[error("the request was declined in 1Password")]
    Declined,
    #[error("1Password is locked or not signed in")]
    Locked,
    #[error("1Password was not unlocked or confirmed in time")]
    TimedOut,
    #[error("this account must not add items to the 1Password vault")]
    NoVaultAccess,
    #[error("name exactly one of your 1Password accounts")]
    UnknownAccount,
    #[error("the 1Password account has no vault, or more than one, with this name")]
    UnknownVault,
    #[error("1Password reported a failure")]
    Failed,
}
