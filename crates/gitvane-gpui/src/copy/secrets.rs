use providers::password_manager::PasswordAccount;
use shared_errors::PasswordManagerError;

pub fn password_account(account: &PasswordAccount) -> String {
    format!("{} ({})", account.email, account.url)
}

pub fn secret_save_refused(summary: &str, reason: PasswordManagerError) -> String {
    format!("{summary}: {reason}.")
}
