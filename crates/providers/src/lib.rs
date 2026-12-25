pub mod guest_layers;
use std::net::IpAddr;

pub mod advisory;
pub mod ai_help_client;
pub mod antigravity;
pub mod app_releases;
pub mod avatar;
mod ci_runs;
pub use ci_runs::CiWorkflowSources;
mod commit_pull_requests;
pub mod companion_iroh;
pub mod contract;
mod credential_helper;
pub mod credential_store;
pub mod device_key_vault;
pub mod egress;
pub mod feedback;
pub mod forgejo;
mod forgejo_inbox;
mod forgejo_reviews;
mod forgejo_sync;
pub mod git_config_credentials;
pub mod github;
pub mod github_account_emails;
pub mod github_blob;
pub mod github_conversation;
mod github_graphql;
mod github_inbox;
mod github_issues;
mod github_merge;
pub mod github_mutations;
pub mod github_review_comment;
mod github_reviewers;
mod github_signal;
mod github_sync;
mod github_timeline;
pub mod gitlab;
mod gitlab_inbox;
mod gitlab_signal;
mod gitlab_sync;
mod gitlab_timeline;
pub mod gitvane_account;
mod hidden_terminal;
mod image_download;
mod issue_retry_after;
pub mod issue_sources;
pub mod issue_tracker;
pub mod jira;
mod json_bounds;
pub mod lfs;
pub mod model_keys;
pub mod model_provider_status;
pub mod model_spend;
pub mod oauth;
pub mod password_manager;
pub mod presence_links;
pub mod preview_route;
mod probe_cache;
pub mod provider_issues;
mod provider_link;
mod pull_request_events;
pub mod pull_request_start;
pub mod relay_session;
mod relay_socket;
pub mod relay_spaces;
pub mod release;
mod retry_after;
pub mod review_capture;
pub mod review_repository;
pub mod stack_markers;
pub mod subscription_auth;
pub mod team_document_iroh;
pub mod token_credentials;
pub mod token_scope;
pub mod transport;
mod wire;
pub use wire::MAX_PROSE_BYTES;
pub mod youtrack;

use git_engine::{
    CredentialRequest, CredentialSource, GitCredential, RemoteIdentity, RemoteIntent, RemoteScheme,
    SecretBytes,
};
use shared_errors::{Error, Result};

pub use provider_link::{
    MALFORMED_REMOTE_PATH, RemoteRepositoryIdentity, parse_remote_repository_identity,
};

const KEYCHAIN_SERVICE_PREFIX: &str = "com.gitvane.git.credentials.v1";
const INVALID_ACCOUNT: &str = "invalid credential account";
const INVALID_PORT: u16 = 0;

pub struct KeychainAccount {
    host: String,
    port: u16,
    username: String,
}

impl KeychainAccount {
    pub fn new(host: &str, port: u16, username: &str) -> Result<Self> {
        let valid_host = host.parse::<IpAddr>().is_ok()
            || host.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            });
        if !valid_host
            || port == INVALID_PORT
            || username.is_empty()
            || username.chars().any(char::is_control)
        {
            return Err(Error::Validation { reason: INVALID_ACCOUNT.to_owned() });
        }
        Ok(Self { host: host.to_ascii_lowercase(), port, username: username.to_owned() })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    pub fn service(&self) -> String {
        format!("{KEYCHAIN_SERVICE_PREFIX}:https://[{}]:{}", self.host, self.port)
    }

    pub fn credential(&self, backend: &dyn KeychainBackend) -> Result<GitCredential> {
        let secret = backend.secret(self)?;
        Ok(GitCredential::UserPassPlaintext { username: self.username.clone(), secret })
    }

    fn missing(&self) -> Error {
        Error::MissingCredential { host: self.host.clone(), username: Some(self.username.clone()) }
    }
}

pub trait KeychainBackend: Send + Sync {
    fn secret(&self, account: &KeychainAccount) -> Result<SecretBytes>;
}

pub struct OsKeychain;

impl KeychainBackend for OsKeychain {
    fn secret(&self, account: &KeychainAccount) -> Result<SecretBytes> {
        let bytes = credential_store::read(&account.service(), account.username())?
            .ok_or_else(|| account.missing())?;
        if bytes.is_empty() {
            return Err(account.missing());
        }
        Ok(SecretBytes::from(bytes))
    }
}

pub struct KeychainCredentialSource<B = OsKeychain> {
    remote: RemoteIdentity,
    intent: RemoteIntent,
    username: Option<String>,
    backend: B,
}

impl<B: KeychainBackend> KeychainCredentialSource<B> {
    pub fn new(request: &CredentialRequest, backend: B) -> Self {
        Self {
            remote: request.remote().clone(),
            intent: request.intent(),
            username: request.username_from_url().map(str::to_owned),
            backend,
        }
    }

    fn missing(&self) -> Error {
        Error::MissingCredential {
            host: self.remote.host().to_owned(),
            username: self.username.clone(),
        }
    }
}

impl<B: KeychainBackend> CredentialSource for KeychainCredentialSource<B> {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        if request.remote() != &self.remote
            || request.intent() != self.intent
            || request.username_from_url() != self.username.as_deref()
        {
            return Err(Error::Authentication {
                host: self.remote.host().to_owned(),
                username: self.username.clone(),
            });
        }
        let username = request.username_from_url().ok_or_else(|| self.missing())?;
        let account = KeychainAccount::new(self.remote.host(), self.remote.port(), username)?;
        match self.remote.scheme() {
            RemoteScheme::Https if request.allowed().user_pass_plaintext => {
                account.credential(&self.backend)
            }
            RemoteScheme::Ssh if request.allowed().ssh_agent => {
                Ok(GitCredential::SshAgent { username: username.to_owned() })
            }
            RemoteScheme::Http | RemoteScheme::Https | RemoteScheme::Ssh => Err(self.missing()),
        }
    }
}
