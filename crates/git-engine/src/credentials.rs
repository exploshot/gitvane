use std::path::PathBuf;

use shared_errors::Result;

const ERASED_SECRET_BYTE: u8 = 0;

pub struct SecretBytes(Vec<u8>);

impl From<Vec<u8>> for SecretBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl SecretBytes {
    pub(crate) fn as_bytes(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.as_bytes().fill(ERASED_SECRET_BYTE);
        std::hint::black_box(&mut self.0);
    }
}

pub enum GitCredential {
    DefaultHelper,
    SshAgent {
        username: String,
    },
    SshKey {
        username: String,
        public_key: Option<PathBuf>,
        private_key: PathBuf,
        passphrase: Option<SecretBytes>,
    },
    UserPassPlaintext {
        username: String,
        secret: SecretBytes,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteScheme {
    Https,
    Ssh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteIdentity {
    scheme: RemoteScheme,
    host: String,
    port: u16,
}

impl RemoteIdentity {
    pub(crate) fn new(scheme: RemoteScheme, host: String, port: u16) -> Self {
        Self { scheme, host, port }
    }

    pub fn scheme(&self) -> RemoteScheme {
        self.scheme
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteIntent {
    Fetch,
    Push,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllowedCredentialKinds {
    pub default_helper: bool,
    pub ssh_agent: bool,
    pub ssh_key: bool,
    pub user_pass_plaintext: bool,
}

pub struct CredentialRequest {
    remote: RemoteIdentity,
    username_from_url: Option<String>,
    allowed: AllowedCredentialKinds,
    intent: RemoteIntent,
}

impl CredentialRequest {
    pub(crate) fn new(
        remote: RemoteIdentity,
        username_from_url: Option<String>,
        allowed: AllowedCredentialKinds,
        intent: RemoteIntent,
    ) -> Self {
        Self { remote, username_from_url, allowed, intent }
    }

    pub fn remote(&self) -> &RemoteIdentity {
        &self.remote
    }

    pub fn username_from_url(&self) -> Option<&str> {
        self.username_from_url.as_deref()
    }

    pub fn allowed(&self) -> AllowedCredentialKinds {
        self.allowed
    }

    pub fn intent(&self) -> RemoteIntent {
        self.intent
    }
}

pub trait CredentialSource: Send + Sync {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential>;
}
