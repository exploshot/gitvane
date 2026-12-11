use shared_errors::Result;
use team_docs::KeyVault;

use crate::credential_store;

const DEVICE_KEY_SERVICE: &str = "com.gitvane.team-docs.device-key.v1";

pub struct KeychainKeyVault {
    account: String,
}

impl KeychainKeyVault {
    pub fn new(account: impl Into<String>) -> Self {
        Self { account: account.into() }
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
