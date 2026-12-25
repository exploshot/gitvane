use std::fmt;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::contract::auth::ApiToken;
use git_engine::{
    CredentialRequest, CredentialSource, GitCredential, RemoteIdentity, RemoteIntent, RemoteScheme,
    SecretBytes,
};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderProfile, ProviderTokenKind};

const TOKEN_USERNAME: &str = "oauth2";
const GITHUB_TOKEN_USERNAME: &str = "x-access-token";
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

pub type AccountToken = Box<dyn Fn() -> Result<ApiToken> + Send + Sync>;

pub struct StoredProviderCredentialSource {
    remote: RemoteIdentity,
    profile: ProviderProfile,
    token: AccountToken,
    fallback: Arc<dyn CredentialSource>,
    attempted: AtomicBool,
}

impl StoredProviderCredentialSource {
    pub fn new(
        remote: RemoteIdentity,
        profile: ProviderProfile,
        token: AccountToken,
        fallback: Arc<dyn CredentialSource>,
    ) -> Self {
        Self { remote, profile, token, fallback, attempted: AtomicBool::new(false) }
    }

    fn account_credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        let token = (self.token)()?;
        Ok(GitCredential::UserPassPlaintext {
            username: self.username(request).to_owned(),
            secret: SecretBytes::from(token.expose_bytes().to_vec()),
        })
    }

    fn username<'a>(&'a self, request: &'a CredentialRequest) -> &'a str {
        match request.username_from_url() {
            Some(username) => username,
            None => token_username(&self.profile),
        }
    }
}

fn refused(request: &CredentialRequest) -> Error {
    Error::Authentication {
        host: request.remote().host().to_owned(),
        username: request.username_from_url().map(str::to_owned),
    }
}

fn token_username(profile: &ProviderProfile) -> &str {
    match (profile.account.kind, profile.token_kind) {
        (ProviderKind::GitHub, _) => GITHUB_TOKEN_USERNAME,
        (ProviderKind::GitLab, ProviderTokenKind::OAuth) => TOKEN_USERNAME,
        (ProviderKind::GitLab, ProviderTokenKind::PersonalAccess) | (ProviderKind::Forgejo, _) => {
            &profile.account.login
        }
    }
}

pub fn account_answers(profile: &ProviderProfile, request: &CredentialRequest) -> bool {
    let serves_remote = RemoteIdentity::parse(&profile.account.web_origin)
        .is_ok_and(|origin| origin == *request.remote());
    serves_remote
        && request.remote().scheme() == RemoteScheme::Https
        && request.username_from_url().is_none_or(|username| {
            username.eq_ignore_ascii_case(&profile.account.login)
                || username == token_username(profile)
        })
}

impl CredentialSource for StoredProviderCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        if request.remote() != &self.remote || !account_answers(&self.profile, request) {
            return self.fallback.credential(request);
        }
        if request.allowed().username && !request.allowed().user_pass_plaintext {
            return Ok(GitCredential::Username { username: self.username(request).to_owned() });
        }
        if !request.allowed().user_pass_plaintext {
            return self.fallback.credential(request);
        }
        if request.intent() == RemoteIntent::Push {
            return match self.fallback.credential(request) {
                Err(
                    Error::MissingCredential { .. }
                    | Error::CredentialHelper { .. }
                    | Error::Authentication { .. }
                    | Error::Git { .. }
                    | Error::Repo { .. },
                ) => {
                    if self.attempted.swap(true, Ordering::AcqRel) {
                        Err(refused(request))
                    } else {
                        self.account_credential(request)
                    }
                }
                answered => answered,
            };
        }
        if self.attempted.swap(true, Ordering::AcqRel) {
            return self.fallback.credential(request).map_err(|_| refused(request));
        }
        self.account_credential(request)
            .or_else(|cause| self.fallback.credential(request).map_err(|_| cause))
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
