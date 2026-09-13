use std::fmt;

use shared_errors::{Error, Result};

use crate::contract::{
    auth::{ApiToken, MAX_TOKEN_BYTES, REDACTED},
    credential_owner::CredentialOwner,
    identity::AccountScope,
};

pub const ENVELOPE_VERSION: u8 = 1;
pub const MAX_ENVELOPE_BYTES: usize = 16 * 1024;
const ERASED_BYTE: u8 = 0;
const MALFORMED_SECRET: &str = "provider OAuth secret is empty or malformed";
const MALFORMED_ENVELOPE: &str = "provider OAuth credential envelope is malformed";

#[derive(Clone, PartialEq, Eq)]
pub struct OAuthSecret(String);

impl OAuthSecret {
    pub fn new(raw: &str) -> Result<Self> {
        let acceptable = !raw.is_empty()
            && raw.len() <= MAX_TOKEN_BYTES
            && raw.is_ascii()
            && !raw.chars().any(|character| character.is_control() || character.is_whitespace());
        if !acceptable {
            return Err(Error::Validation { reason: MALFORMED_SECRET.to_owned() });
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn to_api_token(&self) -> Result<ApiToken> {
        ApiToken::new(&self.0)
    }
}

impl Drop for OAuthSecret {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(ERASED_BYTE);
        std::hint::black_box(&mut bytes);
    }
}

impl fmt::Debug for OAuthSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REDACTED)
    }
}

impl fmt::Display for OAuthSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REDACTED)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthCredentialBinding {
    pub scope_id: String,
    pub client_id: String,
    pub grant: shared_types::provider::ProviderOAuthGrant,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvelopeBody {
    version: u8,
    access: String,
    refresh: Option<String>,
    obtained_at: i64,
    expires_at: Option<i64>,
    binding: OAuthCredentialBinding,
}

impl Drop for EnvelopeBody {
    fn drop(&mut self) {
        erase_string(&mut self.access);
        if let Some(refresh) = &mut self.refresh {
            erase_string(refresh);
        }
    }
}

fn erase_string(value: &mut String) {
    let mut bytes = std::mem::take(value).into_bytes();
    bytes.fill(ERASED_BYTE);
    std::hint::black_box(&mut bytes);
}

#[derive(Clone, PartialEq, Eq)]
pub struct OAuthCredentialEnvelope {
    access: OAuthSecret,
    refresh: Option<OAuthSecret>,
    obtained_at: i64,
    expires_at: Option<i64>,
    binding: OAuthCredentialBinding,
}

impl OAuthCredentialEnvelope {
    pub fn new(
        access: OAuthSecret,
        refresh: Option<OAuthSecret>,
        obtained_at: i64,
        expires_at: Option<i64>,
        binding: OAuthCredentialBinding,
    ) -> Self {
        Self { access, refresh, obtained_at, expires_at, binding }
    }

    pub fn access(&self) -> &OAuthSecret {
        &self.access
    }
    pub fn refresh(&self) -> Option<&OAuthSecret> {
        self.refresh.as_ref()
    }
    pub fn obtained_at(&self) -> i64 {
        self.obtained_at
    }
    pub fn expires_at(&self) -> Option<i64> {
        self.expires_at
    }
    pub fn binding(&self) -> &OAuthCredentialBinding {
        &self.binding
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let body = EnvelopeBody {
            version: ENVELOPE_VERSION,
            access: self.access.expose().to_owned(),
            refresh: self.refresh.as_ref().map(|secret| secret.expose().to_owned()),
            obtained_at: self.obtained_at,
            expires_at: self.expires_at,
            binding: self.binding.clone(),
        };
        let mut bytes = serde_json::to_vec(&body)
            .map_err(|_| Error::Validation { reason: MALFORMED_ENVELOPE.to_owned() })?;
        if bytes.len() > MAX_ENVELOPE_BYTES {
            bytes.fill(ERASED_BYTE);
            return Err(Error::Validation { reason: MALFORMED_ENVELOPE.to_owned() });
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let malformed = || Error::Validation { reason: MALFORMED_ENVELOPE.to_owned() };
        if bytes.is_empty() || bytes.len() > MAX_ENVELOPE_BYTES {
            return Err(malformed());
        }
        let body: EnvelopeBody = serde_json::from_slice(bytes).map_err(|_| malformed())?;
        if body.version != ENVELOPE_VERSION
            || body.obtained_at < 0
            || body.expires_at.is_some_and(|expiry| expiry < body.obtained_at)
            || body.binding.scope_id.is_empty()
            || body.binding.client_id.is_empty()
            || body.binding.grant == shared_types::provider::ProviderOAuthGrant::None
        {
            return Err(malformed());
        }
        let refresh = match &body.refresh {
            Some(value) => Some(OAuthSecret::new(value)?),
            None => None,
        };
        Ok(Self {
            access: OAuthSecret::new(&body.access)?,
            refresh,
            obtained_at: body.obtained_at,
            expires_at: body.expires_at,
            binding: body.binding.clone(),
        })
    }
}

impl fmt::Debug for OAuthCredentialEnvelope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REDACTED)
    }
}

pub trait OAuthCredentialStore: Send + Sync {
    fn load(&self, scope: &AccountScope) -> Result<OAuthCredentialEnvelope>;
    fn save(&self, scope: &AccountScope, envelope: &OAuthCredentialEnvelope) -> Result<()>;
    fn disconnect(&self, scope: &AccountScope) -> Result<()>;
}

pub struct OsOAuthCredentialStore;

impl OsOAuthCredentialStore {
    // see NGG-226: entry delegates to pure CredentialOwner factory derivation.
    fn entry(scope: &AccountScope) -> Result<keyring::Entry> {
        let owner = CredentialOwner::for_oauth(scope);
        keyring::Entry::new(owner.service(), owner.account())
            .map_err(|_| credential_error(scope, "OS credential store is unavailable"))
    }
}

impl OAuthCredentialStore for OsOAuthCredentialStore {
    fn load(&self, scope: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        let mut bytes = Self::entry(scope)?.get_secret().map_err(|error| match error {
            keyring::Error::NoEntry => credential_error(scope, "OAuth credential is not connected"),
            _ => credential_error(scope, "OS credential store could not read the OAuth credential"),
        })?;
        let envelope = OAuthCredentialEnvelope::decode(&bytes);
        bytes.fill(ERASED_BYTE);
        envelope
    }

    fn save(&self, scope: &AccountScope, envelope: &OAuthCredentialEnvelope) -> Result<()> {
        let mut bytes = envelope.encode()?;
        let saved = Self::entry(scope)?.set_secret(&bytes).map_err(|_| {
            credential_error(scope, "OS credential store could not save the OAuth credential")
        });
        bytes.fill(ERASED_BYTE);
        saved
    }

    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        match Self::entry(scope)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(credential_error(
                scope,
                "OS credential store could not remove the OAuth credential",
            )),
        }
    }
}

fn credential_error(scope: &AccountScope, detail: &str) -> Error {
    Error::Provider {
        provider: scope.instance().kind().label().to_string(),
        detail: detail.to_string(),
    }
}
