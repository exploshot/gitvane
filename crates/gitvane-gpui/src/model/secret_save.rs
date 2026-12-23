use providers::password_manager::{PasswordAccount, PasswordVault, SecretItem, VaultTarget};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SecretSaveMenu {
    Account,
    Vault,
}

#[derive(Clone)]
pub enum SecretSaveAction {
    EditTitle(String),
    Toggle(Option<SecretSaveMenu>),
    ChooseAccount(usize),
    ChooseVault(usize),
    Submit,
    Close,
}

pub struct SecretSaveDialog {
    pub item: SecretItem,
    pub accounts: Vec<PasswordAccount>,
    pub account: Option<usize>,
    pub vaults: Vec<PasswordVault>,
    pub vault: Option<usize>,
    pub menu: Option<SecretSaveMenu>,
    pub busy: bool,
}

impl SecretSaveDialog {
    pub fn new(item: SecretItem) -> Self {
        Self {
            item,
            accounts: Vec::new(),
            account: None,
            vaults: Vec::new(),
            vault: None,
            menu: None,
            busy: false,
        }
    }

    pub fn chosen_account(&self) -> Option<&PasswordAccount> {
        self.account.and_then(|index| self.accounts.get(index))
    }

    pub fn chosen_vault(&self) -> Option<&PasswordVault> {
        self.vault.and_then(|index| self.vaults.get(index))
    }

    pub fn target(&self) -> Option<VaultTarget> {
        let (account, vault) = (self.chosen_account()?, self.chosen_vault()?);
        let ready = !self.busy && !self.item.title.trim().is_empty();
        ready.then(|| VaultTarget { account: account.id.clone(), vault: vault.id.clone() })
    }

    pub fn can_retry(&self) -> bool {
        !self.vaults.is_empty() || self.accounts.len() > 1
    }
}
