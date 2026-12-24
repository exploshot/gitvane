use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, ManagedReviewKey,
    ManagedReviewRemote, RemoteIdentity, RemoteIntent, RemoteScheme, SecretBytes,
};
use reqwest::Url;
use shared_errors::{Error, Result, ReviewRepositoryRejection};

use crate::contract::{
    auth::ApiToken,
    identity::{AccountScope, ProviderKind, RepositoryIdentity},
};

pub const MAX_REVIEW_LOCATOR_BYTES: usize = 2048;
pub const MAX_REVIEW_LOCATOR_DEPTH: usize = 32;
pub const MAX_REVIEW_LOCATOR_SEGMENT_BYTES: usize = 255;
pub const MAX_REVIEW_LOGIN_BYTES: usize = 255;
const MIN_REVIEW_LOCATOR_DEPTH: usize = 2;
const FLAT_LOCATOR_DEPTH: usize = 2;
const GITHUB_TOKEN_USERNAME: &str = "x-access-token";
const GITLAB_OAUTH_USERNAME: &str = "oauth2";
const GIT_SUFFIX: &str = ".git";

#[derive(Debug, Clone)]
pub struct CachedReviewRepository {
    pub scope: AccountScope,
    pub host: String,
    pub remote_id: String,
    pub full_path: String,
}

pub struct ReviewRepositoryIdentity {
    scope: AccountScope,
    key: ManagedReviewKey,
    remote: ManagedReviewRemote,
}

impl ReviewRepositoryIdentity {
    pub fn derive(
        cached: &CachedReviewRepository,
        connected: &AccountScope,
        ui: &RepositoryIdentity,
        ui_web_url: &str,
    ) -> Result<Self> {
        let key = ManagedReviewKey::parse_with_port(
            &cached.host,
            connected.instance().web_origin().port(),
            &cached.remote_id,
        )?;
        if &cached.scope != connected
            || ui.scope() != connected
            || ui.remote_id().as_str() != cached.remote_id
            || ui.locator().full_path() != cached.full_path
        {
            return Err(refused(ReviewRepositoryRejection::IdentityMismatch));
        }
        let origin = connected.instance().web_origin();
        let segments = validated_segments(&cached.full_path, connected.instance().kind())?;
        let mismatch = || {
            refused(ReviewRepositoryRejection::OriginMismatch {
                expected: shared_types::text_safety::sanitize(&format!(
                    "{}/{}",
                    origin.host(),
                    cached.full_path
                )),
                actual: shared_types::text_safety::sanitize(&format!(
                    "{}/{}",
                    key.host(),
                    cached.full_path
                )),
            })
        };
        if origin.host() != cached.host {
            return Err(mismatch());
        }
        let mut url = Url::parse(&origin.canonical()).map_err(|_| mismatch())?;
        let prefix: Vec<String> = url
            .path_segments()
            .ok_or_else(mismatch)?
            .filter(|segment| !segment.is_empty())
            .map(str::to_owned)
            .collect();
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| refused(ReviewRepositoryRejection::InvalidLocator))?;
            path.clear();
            for segment in &prefix {
                path.push(segment);
            }
            for segment in &segments {
                path.push(segment);
            }
        }
        if ui_web_url != url.as_str() {
            return Err(refused(ReviewRepositoryRejection::IdentityMismatch));
        }
        let terminal =
            segments.last().ok_or_else(|| refused(ReviewRepositoryRejection::InvalidLocator))?;
        url.path_segments_mut()
            .map_err(|_| refused(ReviewRepositoryRejection::InvalidLocator))?
            .pop()
            .push(&format!("{terminal}{GIT_SUFFIX}"));
        let remote = ManagedReviewRemote::parse(url.as_str(), key.host())?;
        Ok(Self { scope: connected.clone(), key, remote })
    }

    pub fn key(&self) -> &ManagedReviewKey {
        &self.key
    }

    pub fn remote(&self) -> &ManagedReviewRemote {
        &self.remote
    }

    pub fn scope(&self) -> &AccountScope {
        &self.scope
    }
}

fn validated_segments(path: &str, kind: ProviderKind) -> Result<Vec<&str>> {
    if path.is_empty() || path.len() > MAX_REVIEW_LOCATOR_BYTES {
        return Err(refused(ReviewRepositoryRejection::InvalidLocator));
    }
    let segments: Vec<_> = path.split('/').collect();
    if !(MIN_REVIEW_LOCATOR_DEPTH..=MAX_REVIEW_LOCATOR_DEPTH).contains(&segments.len())
        || (kind != ProviderKind::GitLab && segments.len() != FLAT_LOCATOR_DEPTH)
        || segments.iter().any(|segment| {
            segment.is_empty()
                || segment.len() > MAX_REVIEW_LOCATOR_SEGMENT_BYTES
                || matches!(*segment, "." | "..")
                || !segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
    {
        return Err(refused(ReviewRepositoryRejection::InvalidLocator));
    }
    Ok(segments)
}

pub struct ReviewRepositoryCredentialSource {
    scope: AccountScope,
    remote: RemoteIdentity,
    username: String,
    token: ApiToken,
}

impl ReviewRepositoryCredentialSource {
    pub(crate) fn new(
        identity: &ReviewRepositoryIdentity,
        login: &str,
        oauth: bool,
        token: ApiToken,
    ) -> Result<Self> {
        let username = match identity.scope().instance().kind() {
            ProviderKind::GitHub => GITHUB_TOKEN_USERNAME,
            ProviderKind::GitLab if oauth => GITLAB_OAUTH_USERNAME,
            ProviderKind::GitLab | ProviderKind::Forgejo => {
                if login.is_empty()
                    || login.len() > MAX_REVIEW_LOGIN_BYTES
                    || !login.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
                {
                    return Err(refused(ReviewRepositoryRejection::CredentialUnavailable));
                }
                login
            }
        };
        let remote = RemoteIdentity::parse(identity.remote().url())
            .map_err(|_| refused(ReviewRepositoryRejection::InvalidLocator))?;
        Ok(Self { scope: identity.scope().clone(), remote, username: username.to_owned(), token })
    }

    pub fn credential_for(
        &self,
        account: &AccountScope,
        remote: &RemoteIdentity,
        intent: RemoteIntent,
        allowed: AllowedCredentialKinds,
        username_from_url: Option<&str>,
    ) -> Result<GitCredential> {
        if account != &self.scope {
            return Err(refused(ReviewRepositoryRejection::IdentityMismatch));
        }
        if remote != &self.remote || remote.scheme() != RemoteScheme::Https {
            return Err(refused(ReviewRepositoryRejection::OriginMismatch {
                expected: remote_origin(&self.remote),
                actual: remote_origin(remote),
            }));
        }
        if intent != RemoteIntent::Fetch
            || !allowed.user_pass_plaintext
            || username_from_url.is_some_and(|username| username != self.username)
        {
            return Err(refused(ReviewRepositoryRejection::CredentialUnavailable));
        }
        Ok(GitCredential::UserPassPlaintext {
            username: self.username.clone(),
            secret: SecretBytes::from(self.token.expose_bytes().to_vec()),
        })
    }
}

impl CredentialSource for ReviewRepositoryCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.credential_for(
            &self.scope,
            request.remote(),
            request.intent(),
            request.allowed(),
            request.username_from_url(),
        )
    }
}

fn remote_origin(remote: &RemoteIdentity) -> String {
    shared_types::text_safety::sanitize(&format!(
        "{:?}://{}:{}",
        remote.scheme(),
        remote.host(),
        remote.port()
    ))
}

fn refused(reason: ReviewRepositoryRejection) -> Error {
    Error::ReviewRepository { reason }
}

impl crate::github::GithubAdapter {
    pub async fn review_repository_credentials(
        &self,
        identity: &ReviewRepositoryIdentity,
        login: &str,
    ) -> Result<ReviewRepositoryCredentialSource> {
        self.client().review_repository_credentials(identity, login).await
    }
}

impl crate::gitlab::GitlabAdapter {
    pub async fn review_repository_credentials(
        &self,
        identity: &ReviewRepositoryIdentity,
        login: &str,
    ) -> Result<ReviewRepositoryCredentialSource> {
        self.client().review_repository_credentials(identity, login).await
    }
}
