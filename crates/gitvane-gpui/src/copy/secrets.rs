use providers::password_manager::PasswordAccount;
use shared_errors::PasswordManagerError;

pub const SECRET_FIELD_SHOW: &str = "Show";
pub const SECRET_FIELD_HIDE: &str = "Hide";
pub const SECRET_FIELD_COPY: &str = "Copy";
pub const SECRET_FIELD_MASK: &str = "••••••••••";
pub const SECRET_FIELD_SAVE: &str = "Save to 1Password";
pub const SECRET_SAVE_TEXT: &str = "GitVane adds a new item to the vault you choose. 1Password \
    asks you to confirm.";
pub const SECRET_SAVE_ITEM_TITLE: &str = "Title";
pub const SECRET_SAVE_ACCOUNT: &str = "Account";
pub const SECRET_SAVE_VAULT: &str = "Vault";
pub const SECRET_SAVE_CHOOSE: &str = "Choose";
pub const SECRET_SAVE_SUBMIT: &str = "Save";
pub const SECRET_SAVE_WAITING: &str = "Waiting for 1Password";
pub const SECRET_SAVE_UNREAD: &str = "Could not read the 1Password vaults";
pub const SECRET_SAVE_FAILED: &str = "Could not save to 1Password";
pub const SECRET_SAVE_NOT_REMEMBERED: &str = "Saved to 1Password, but the vault was not remembered";
pub const JOB_SECRET_SAVE_LOADING: &str = "Reading the 1Password vaults";
pub const JOB_SECRET_SAVE: &str = "Saving to 1Password";

pub fn password_account(account: &PasswordAccount) -> String {
    format!("{} ({})", account.email, account.url)
}

pub fn password_manager_failure(reason: PasswordManagerError) -> &'static str {
    match reason {
        PasswordManagerError::Missing => {
            "The 1Password command line program op was not found. Install it and try again."
        }
        PasswordManagerError::TooOld => {
            "The 1Password command line program op is too old. Update it and try again."
        }
        PasswordManagerError::AppUnavailable => {
            "1Password does not answer. Start it and turn on the integration with 1Password CLI \
             in its developer settings."
        }
        PasswordManagerError::Declined => {
            "The request was declined in 1Password. Nothing was saved."
        }
        PasswordManagerError::Locked => {
            "1Password is locked or not signed in. Unlock it and try again."
        }
        PasswordManagerError::TimedOut => {
            "1Password was not unlocked or confirmed in time. Try again. If you were saving, look \
             in the vault first."
        }
        PasswordManagerError::NoVaultAccess => {
            "Your account must not add items to this vault. Choose another vault."
        }
        PasswordManagerError::UnknownAccount => "1Password does not know this account.",
        PasswordManagerError::UnknownVault => "This account has no vault that it can use.",
        PasswordManagerError::Failed => {
            "1Password reported a failure that GitVane does not know. Check 1Password and try \
             again."
        }
    }
}
