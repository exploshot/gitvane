use shared_errors::{CredentialStoreUnavailableReason, Result};
use team_docs::KeyVault;

use crate::credential_store::{self, DEVICE_KEY_SERVICE};

pub struct KeychainKeyVault {
    account: String,
}

impl KeychainKeyVault {
    pub fn new(account: impl Into<String>) -> Self {
        Self { account: account.into() }
    }

    pub fn refusal_without_asking(&self) -> Result<Option<CredentialStoreUnavailableReason>> {
        credential_store::refusal_without_asking(DEVICE_KEY_SERVICE, &self.account)
    }
}

impl KeyVault for KeychainKeyVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        credential_store::read_fresh(DEVICE_KEY_SERVICE, &self.account)
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        credential_store::write(DEVICE_KEY_SERVICE, &self.account, secret)
    }
}
