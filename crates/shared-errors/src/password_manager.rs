#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PasswordManagerError {
    #[error("the 1Password command line program op was not found; install it and try again")]
    Missing,
    #[error("the 1Password command line program op is too old; update it and try again")]
    TooOld,
    #[error(
        "1Password does not answer; start it and turn on the integration with 1Password CLI in its developer settings"
    )]
    AppUnavailable,
    #[error("the request was declined in 1Password; nothing was saved")]
    Declined,
    #[error("1Password is locked or not signed in; unlock it and try again")]
    Locked,
    #[error(
        "1Password was not unlocked or confirmed in time; if you were saving, look in the vault before you try again"
    )]
    TimedOut,
    #[error("this account must not add items to the 1Password vault; choose another vault")]
    NoVaultAccess,
    #[error("name exactly one of your 1Password accounts")]
    UnknownAccount,
    #[error("the 1Password account has no vault, or more than one, with this name")]
    UnknownVault,
    #[error(
        "1Password reported a failure that GitVane does not know; check 1Password and try again"
    )]
    Failed,
}
