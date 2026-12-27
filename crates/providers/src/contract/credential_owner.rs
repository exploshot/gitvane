use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

use crate::contract::identity::AccountScope;
use crate::former_names::{FORMER_OWNER_DOMAIN_TAG, former_service};

pub const API_KEYCHAIN_SERVICE: &str = "dev.gitvane.provider.api-token.v1";
pub const OAUTH_KEYCHAIN_SERVICE: &str = "dev.gitvane.provider.oauth-credential.v1";
pub const CREDENTIAL_OWNER_REFERENCE_PREFIX: &str = "keychain:owner-v1-";
pub const CREDENTIAL_OWNER_DOMAIN_TAG: &[u8] = b"dev.gitvane.provider.credential-owner.v1";
pub const CREDENTIAL_OWNER_REFERENCE_LEN: usize = 82;
pub const CREDENTIAL_OWNER_HASH_HEX_LEN: usize = 64;

const INVALID_OWNER_LENGTH: &str = "credential owner field length overflow";
const INVALID_REFERENCE_INVARIANT: &str =
    "credential owner reference formatting invariant violated";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CredentialOwnerKind {
    ApiToken,
    OAuthCredential,
}

impl CredentialOwnerKind {
    pub const fn service_prefix(self) -> &'static str {
        match self {
            Self::ApiToken => API_KEYCHAIN_SERVICE,
            Self::OAuthCredential => OAUTH_KEYCHAIN_SERVICE,
        }
    }
}

// Pure owner metadata for OS keychain derivation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CredentialOwner {
    kind: CredentialOwnerKind,
    service: String,
    account: String,
}

impl CredentialOwner {
    pub fn for_api(scope: &AccountScope) -> Self {
        Self::from_scope(CredentialOwnerKind::ApiToken, scope)
    }

    pub fn for_oauth(scope: &AccountScope) -> Self {
        Self::from_scope(CredentialOwnerKind::OAuthCredential, scope)
    }

    pub fn from_scope(kind: CredentialOwnerKind, scope: &AccountScope) -> Self {
        let service = format!("{}:{}", kind.service_prefix(), scope.instance().id());
        let account = scope.account().as_str().to_owned();
        Self { kind, service, account }
    }

    pub fn kind(&self) -> CredentialOwnerKind {
        self.kind
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    pub fn tuple(&self) -> (&str, &str) {
        (&self.service, &self.account)
    }

    // Deterministic fingerprint of owner service/account tuple.
    pub fn fingerprint(&self) -> Result<String> {
        self.digest(CREDENTIAL_OWNER_DOMAIN_TAG, &self.service)
    }

    fn digest(&self, domain_tag: &[u8], service: &str) -> Result<String> {
        let service_bytes = service.as_bytes();
        let service_len = u64::try_from(service_bytes.len())
            .map_err(|_| Error::Validation { reason: INVALID_OWNER_LENGTH.to_owned() })?;
        let account_bytes = self.account.as_bytes();
        let account_len = u64::try_from(account_bytes.len())
            .map_err(|_| Error::Validation { reason: INVALID_OWNER_LENGTH.to_owned() })?;

        let mut hasher = Sha256::new();
        hasher.update(domain_tag);
        hasher.update(service_len.to_be_bytes());
        hasher.update(service_bytes);
        hasher.update(account_len.to_be_bytes());
        hasher.update(account_bytes);

        let digest = hasher.finalize();
        let hex = format!("{digest:x}");
        if hex.len() != CREDENTIAL_OWNER_HASH_HEX_LEN || !hex.is_ascii() {
            return Err(Error::Validation { reason: INVALID_REFERENCE_INVARIANT.to_owned() });
        }
        Ok(hex)
    }

    // Public pure owner reference with keychain handle prefix.
    pub fn reference(&self) -> Result<String> {
        Self::reference_of(&self.fingerprint()?)
    }

    pub fn former_reference(&self) -> Result<Option<String>> {
        former_service(&self.service)
            .map(|service| Self::reference_of(&self.digest(FORMER_OWNER_DOMAIN_TAG, &service)?))
            .transpose()
    }

    fn reference_of(hex: &str) -> Result<String> {
        let reference = format!("{CREDENTIAL_OWNER_REFERENCE_PREFIX}{hex}");
        if reference.len() != CREDENTIAL_OWNER_REFERENCE_LEN || !reference.is_ascii() {
            return Err(Error::Validation { reason: INVALID_REFERENCE_INVARIANT.to_owned() });
        }
        Ok(reference)
    }
}
