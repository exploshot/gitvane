use std::fmt;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::contract::auth::{ApiCredentialStore, ApiToken, OsApiCredentialStore};
use crate::contract::identity::AccountScope;
use crate::oauth::secret::{OAuthCredentialStore, OsOAuthCredentialStore};
use git_engine::{
    CredentialRequest, CredentialSource, GitCredential, RemoteIdentity, RemoteIntent, RemoteScheme,
    SecretBytes,
};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderProfile, ProviderTokenKind};

const TOKEN_USERNAME: &str = "oauth2";
const GITHUB_TOKEN_USERNAME: &str = "x-access-token";
const PROVIDER_CREDENTIAL_MISMATCH: &str = "stored provider credential does not match its account";
const MAX_TOKEN_BYTES: u64 = crate::contract::auth::MAX_TOKEN_BYTES as u64;
const MAX_TOKEN_FILE_BYTES: u64 = MAX_TOKEN_BYTES + b"\r\n".len() as u64;
const UNREADABLE_TOKEN_FILE: &str = "token file cannot be opened or read";
const INSECURE_TOKEN_FILE: &str =
    "token file must be a regular file owned by this user with mode 0600 or stricter";
const INVALID_TOKEN: &str = "token is empty, oversized or contains whitespace or non-ASCII bytes";
const INVALID_ENV_NAME: &str = "token environment variable name is invalid";
const MAX_ENV_NAME_BYTES: usize = 128;

pub struct RedactedToken(Vec<u8>);

impl RedactedToken {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl fmt::Debug for RedactedToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl Drop for RedactedToken {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}

pub struct EnvFileCredentialSource {
    remote: RemoteIdentity,
    intent: RemoteIntent,
    token: RedactedToken,
}

impl EnvFileCredentialSource {
    pub fn from_env(remote: RemoteIdentity, intent: RemoteIntent, name: &str) -> Result<Self> {
        let mut characters = name.bytes();
        let first = characters
            .next()
            .ok_or_else(|| Error::Validation { reason: INVALID_ENV_NAME.to_owned() })?;
        if name.len() > MAX_ENV_NAME_BYTES
            || !(first.is_ascii_alphabetic() || first == b'_')
            || !characters.all(|character| character.is_ascii_alphanumeric() || character == b'_')
        {
            return Err(Error::Validation { reason: INVALID_ENV_NAME.to_owned() });
        }
        let value = std::env::var(name).map_err(|_| Error::MissingCredential {
            host: remote.host().to_owned(),
            username: None,
        })?;
        let token = RedactedToken::new(value.into_bytes());
        if !valid_token(&token.0) {
            return Err(Error::Validation { reason: INVALID_TOKEN.to_owned() });
        }
        Ok(Self { remote, intent, token })
    }

    pub fn from_file(remote: RemoteIdentity, intent: RemoteIntent, path: &Path) -> Result<Self> {
        let token = read_private_token(path)?;
        Ok(Self { remote, intent, token })
    }

    pub fn provider_token_for(&self, remote: &RemoteIdentity) -> Result<ApiToken> {
        if remote != &self.remote {
            return Err(Error::Authentication {
                host: self.remote.host().to_owned(),
                username: None,
            });
        }
        ApiToken::from_secret(self.token.0.clone())
    }

    pub fn credential_for(
        &self,
        remote: &RemoteIdentity,
        intent: RemoteIntent,
        username_from_url: Option<&str>,
        allows_password: bool,
    ) -> Result<GitCredential> {
        if remote != &self.remote || intent != self.intent {
            return Err(Error::Authentication {
                host: self.remote.host().to_owned(),
                username: None,
            });
        }
        if self.remote.scheme() != RemoteScheme::Https || !allows_password {
            return Err(Error::MissingCredential {
                host: self.remote.host().to_owned(),
                username: None,
            });
        }
        let username = match username_from_url {
            Some(username) => username,
            None => TOKEN_USERNAME,
        };
        Ok(GitCredential::UserPassPlaintext {
            username: username.to_owned(),
            secret: SecretBytes::from(self.token.0.clone()),
        })
    }
}

fn valid_token(token: &[u8]) -> bool {
    !token.is_empty()
        && token.len() <= MAX_TOKEN_BYTES as usize
        && token.iter().all(u8::is_ascii_graphic)
}

impl CredentialSource for EnvFileCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.credential_for(
            request.remote(),
            request.intent(),
            request.username_from_url(),
            request.allowed().user_pass_plaintext,
        )
    }
}

pub struct StoredProviderCredentialSource {
    remote: RemoteIdentity,
    scope: AccountScope,
    profile: ProviderProfile,
    fallback: Arc<dyn CredentialSource>,
    attempted: AtomicBool,
}

impl StoredProviderCredentialSource {
    pub fn new(
        remote: RemoteIdentity,
        scope: AccountScope,
        profile: ProviderProfile,
        fallback: Arc<dyn CredentialSource>,
    ) -> Self {
        Self { remote, scope, profile, fallback, attempted: AtomicBool::new(false) }
    }

    fn token(&self) -> Result<ApiToken> {
        match (&self.profile.oauth, self.profile.token_kind) {
            (Some(record), ProviderTokenKind::OAuth) => {
                let envelope = OsOAuthCredentialStore.load(&self.scope)?;
                let binding = envelope.binding();
                if binding.scope_id != self.scope.id()
                    || binding.client_id != record.client_id
                    || binding.grant != record.grant
                {
                    return Err(Error::Validation {
                        reason: PROVIDER_CREDENTIAL_MISMATCH.to_owned(),
                    });
                }
                envelope.access().to_api_token()
            }
            (None, ProviderTokenKind::PersonalAccess) => OsApiCredentialStore.load(&self.scope),
            _ => Err(Error::Validation { reason: PROVIDER_CREDENTIAL_MISMATCH.to_owned() }),
        }
    }

    fn account_credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        let username = match request.username_from_url() {
            Some(username) => username,
            None => self.username(),
        };
        let token = self.token()?;
        Ok(GitCredential::UserPassPlaintext {
            username: username.to_owned(),
            secret: SecretBytes::from(token.expose_bytes().to_vec()),
        })
    }

    fn username(&self) -> &str {
        match (self.profile.account.kind, self.profile.token_kind) {
            (ProviderKind::GitHub, _) => GITHUB_TOKEN_USERNAME,
            (ProviderKind::GitLab, ProviderTokenKind::OAuth) => TOKEN_USERNAME,
            (ProviderKind::GitLab, ProviderTokenKind::PersonalAccess)
            | (ProviderKind::Forgejo, _) => &self.profile.account.login,
        }
    }
}

impl CredentialSource for StoredProviderCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        if request.remote() != &self.remote || request.remote().scheme() != RemoteScheme::Https {
            return self.fallback.credential(request);
        }
        if request.allowed().username && !request.allowed().user_pass_plaintext {
            let username = match request.username_from_url() {
                Some(username) => username,
                None => self.username(),
            };
            return Ok(GitCredential::Username { username: username.to_owned() });
        }
        if !request.allowed().user_pass_plaintext {
            return self.fallback.credential(request);
        }
        if request.intent() == RemoteIntent::Push {
            return match self.fallback.credential(request) {
                Err(
                    Error::MissingCredential { .. }
                    | Error::Authentication { .. }
                    | Error::Git { .. }
                    | Error::Repo { .. },
                ) if !self.attempted.swap(true, Ordering::AcqRel) => {
                    self.account_credential(request)
                }
                answered => answered,
            };
        }
        if self.attempted.swap(true, Ordering::AcqRel) {
            return self.fallback.credential(request);
        }
        self.account_credential(request)
    }

    fn authenticated(&self) {
        self.fallback.authenticated();
    }

    fn rejected(&self) {
        self.fallback.rejected();
    }

    fn take_warning(&self) -> Option<String> {
        self.fallback.take_warning()
    }
}

#[cfg(unix)]
fn read_private_token(path: &Path) -> Result<RedactedToken> {
    use std::fs::File;
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::{CWD, Mode, OFlags, openat};

    let handle = openat(
        CWD,
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| Error::CredentialFile { reason: UNREADABLE_TOKEN_FILE })?;
    let file = File::from(handle);
    let metadata =
        file.metadata().map_err(|_| Error::CredentialFile { reason: UNREADABLE_TOKEN_FILE })?;
    if !metadata.is_file()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o7177 != 0
    {
        return Err(Error::CredentialFile { reason: INSECURE_TOKEN_FILE });
    }
    let mut token = RedactedToken::new(Vec::new());
    file.take(MAX_TOKEN_FILE_BYTES + 1)
        .read_to_end(&mut token.0)
        .map_err(|_| Error::CredentialFile { reason: UNREADABLE_TOKEN_FILE })?;
    if token.0.ends_with(b"\r\n") {
        token.0.truncate(token.0.len() - b"\r\n".len());
    } else if token.0.ends_with(b"\n") {
        token.0.truncate(token.0.len() - b"\n".len());
    }
    if !valid_token(&token.0) {
        return Err(Error::CredentialFile { reason: INVALID_TOKEN });
    }
    Ok(token)
}

#[cfg(not(unix))]
fn read_private_token(_path: &Path) -> Result<RedactedToken> {
    Err(Error::CredentialFile { reason: INSECURE_TOKEN_FILE })
}
