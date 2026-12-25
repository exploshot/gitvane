use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use providers::password_manager::{
    ONE_PASSWORD_PROGRAM, OnePassword, PasswordManager, PasswordVault, SecretItem, VaultTarget,
};
use shared_errors::{Error, PasswordManagerError, Result};
use store::SqlStore;

use crate::model_providers::resolve_cli_in;

pub struct VaultChoice {
    pub vaults: Vec<PasswordVault>,
    pub last: Option<usize>,
}

pub struct SavedSecret {
    pub not_remembered: Option<Error>,
}

pub fn find_password_manager(directories: &[PathBuf]) -> Option<Arc<dyn PasswordManager>> {
    let program = resolve_cli_in(ONE_PASSWORD_PROGRAM, directories)?;
    Some(Arc::new(OnePassword::new(program, shared_types::child_environment::inherited())))
}

pub fn vault_choice(
    manager: &dyn PasswordManager,
    store: &SqlStore,
    account: &str,
    cancelled: &AtomicBool,
) -> Result<VaultChoice> {
    let vaults = manager.vaults(account, cancelled)?;
    let last = store::get_password_vault(store, account)?;
    let last = last.and_then(|last| vaults.iter().position(|vault| vault.id == last));
    Ok(VaultChoice { vaults, last })
}

pub fn save_secret(
    manager: &dyn PasswordManager,
    store: &SqlStore,
    item: &SecretItem,
    target: &VaultTarget,
    cancelled: &AtomicBool,
) -> Result<SavedSecret> {
    manager.save(item, target, cancelled)?;
    let remembered = store::put_password_vault(store, &target.account, &target.vault);
    Ok(SavedSecret { not_remembered: remembered.err() })
}

fn only<T>(mut matching: impl Iterator<Item = T>) -> Option<T> {
    let first = matching.next()?;
    matching.next().is_none().then_some(first)
}

pub fn save_secret_to(
    directories: &[PathBuf],
    store: &SqlStore,
    item: &SecretItem,
    account: Option<&str>,
    vault: &str,
) -> Result<SavedSecret> {
    let refused = |reason| Error::PasswordManager { reason };
    let manager =
        find_password_manager(directories).ok_or_else(|| refused(PasswordManagerError::Missing))?;
    let cancelled = AtomicBool::new(false);
    let accounts = manager.accounts(&cancelled)?.into_iter().filter(|known| {
        account.is_none_or(|name| known.id == name || known.email == name || known.url == name)
    });
    let account = only(accounts).ok_or_else(|| refused(PasswordManagerError::UnknownAccount))?;
    let vaults = manager.vaults(&account.id, &cancelled)?.into_iter();
    let vault = only(vaults.filter(|known| known.id == vault || known.name == vault))
        .ok_or_else(|| refused(PasswordManagerError::UnknownVault))?;
    let target = VaultTarget { account: account.id, vault: vault.id };
    save_secret(manager.as_ref(), store, item, &target, &cancelled)
}
