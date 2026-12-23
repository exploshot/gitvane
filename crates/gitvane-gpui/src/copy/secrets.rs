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

pub fn secret_save_refused(summary: &str, reason: PasswordManagerError) -> String {
    format!("{summary}: {reason}.")
}
