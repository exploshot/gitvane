use std::fmt;

use reqwest::{
    header::{HeaderName, HeaderValue, AUTHORIZATION},
    Url,
};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderOAuthGrant;

use crate::{
    contract::identity::{AccountScope, Deployment, ProviderKind},
    transport::origin::InstanceOrigin,
};

pub const MAX_TOKEN_BYTES: usize = 4_096;
pub const REDACTED: &str = "<redacted>";
pub const GITLAB_PRIVATE_TOKEN_HEADER: &str = "private-token";

const ERASED_BYTE: u8 = 0;
const BEARER_PREFIX: &str = "Bearer ";
const MALFORMED_TOKEN: &str = "provider API token is empty or malformed";
const UNBINDABLE_TOKEN: &str = "provider API token cannot be encoded as a request header";
const CROSS_ORIGIN_CREDENTIAL: &str =
    "refusing to attach a provider credential to a url outside its bound origin";

pub struct ApiToken(Vec<u8>);

impl ApiToken {
    pub fn new(raw: &str) -> Result<Self> {
        let acceptable = !raw.is_empty()
            && raw.len() <= MAX_TOKEN_BYTES
            && raw.is_ascii()
            && !raw.chars().any(|character| character.is_control() || character.is_whitespace());
        if !acceptable {
            return Err(Error::Validation { reason: MALFORMED_TOKEN.to_owned() });
        }
        Ok(Self(raw.as_bytes().to_vec()))
    }

    pub fn from_secret(bytes: Vec<u8>) -> Result<Self> {
        let mut bytes = bytes;
        let acceptable = !bytes.is_empty()
            && bytes.len() <= MAX_TOKEN_BYTES
            && bytes.iter().all(|byte| {
                byte.is_ascii() && !byte.is_ascii_control() && !byte.is_ascii_whitespace()
            });
        if !acceptable {
            bytes.fill(ERASED_BYTE);
            return Err(Error::Validation { reason: MALFORMED_TOKEN.to_owned() });
        }
        Ok(Self(bytes))
    }

    pub(crate) fn bearer_header_value(&self) -> Result<HeaderValue> {
        self.header_value(BEARER_PREFIX)
    }

    pub(crate) fn expose_bytes(&self) -> &[u8] {
        &self.0
    }

    fn header_value(&self, prefix: &str) -> Result<HeaderValue> {
        let mut raw = Vec::with_capacity(prefix.len() + self.0.len());
        raw.extend_from_slice(prefix.as_bytes());
        raw.extend_from_slice(&self.0);
        let value = HeaderValue::from_bytes(&raw);
        raw.fill(ERASED_BYTE);
        let mut value =
            value.map_err(|_| Error::Validation { reason: UNBINDABLE_TOKEN.to_owned() })?;
        value.set_sensitive(true);
        Ok(value)
    }
}

impl Drop for ApiToken {
    fn drop(&mut self) {
        self.0.fill(ERASED_BYTE);
        std::hint::black_box(&mut self.0);
    }
}

impl fmt::Debug for ApiToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REDACTED)
    }
}

impl fmt::Display for ApiToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REDACTED)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthScheme {
    Bearer,
    GitLabPrivateToken,
}

impl AuthScheme {
    pub fn default_for(kind: ProviderKind) -> Self {
        match kind {
            ProviderKind::GitHub => Self::Bearer,
            ProviderKind::GitLab => Self::GitLabPrivateToken,
        }
    }
}

#[derive(Debug)]
pub struct BoundCredential {
    scope: AccountScope,
    origin: InstanceOrigin,
    scheme: AuthScheme,
    token: ApiToken,
}

impl BoundCredential {
    pub fn new(
        scope: AccountScope,
        origin: InstanceOrigin,
        scheme: AuthScheme,
        token: ApiToken,
    ) -> Result<Self> {
        if scope.instance().kind() == ProviderKind::GitHub && scheme != AuthScheme::Bearer {
            return Err(Error::Validation {
                reason: "GitHub requires bearer API authentication".to_string(),
            });
        }
        if scope.instance().origin() != &origin {
            return Err(Error::Validation { reason: CROSS_ORIGIN_CREDENTIAL.to_owned() });
        }
        Ok(Self { scope, origin, scheme, token })
    }

    pub(crate) fn bind_account(&mut self, account: crate::contract::identity::AccountId) {
        self.scope = AccountScope::new(self.scope.instance().clone(), account);
    }

    pub(crate) fn review_token(&self) -> Result<ApiToken> {
        ApiToken::from_secret(self.token.expose_bytes().to_vec())
    }

    pub(crate) fn save(&self, store: &dyn ApiCredentialStore) -> Result<()> {
        store.save(&self.scope, &self.token)
    }

    pub fn scope(&self) -> &AccountScope {
        &self.scope
    }

    pub fn origin(&self) -> &InstanceOrigin {
        &self.origin
    }

    pub fn scheme(&self) -> AuthScheme {
        self.scheme
    }

    pub fn authorize(&self, url: &Url) -> Result<(HeaderName, HeaderValue)> {
        self.authorize_with(url, &self.token)
    }

    pub fn authorize_with(&self, url: &Url, token: &ApiToken) -> Result<(HeaderName, HeaderValue)> {
        if !self.origin.contains(url)
            && (self.scope.instance().kind() != ProviderKind::GitLab
                || self.origin.gitlab_graphql_url()? != *url)
        {
            return Err(Error::Validation { reason: CROSS_ORIGIN_CREDENTIAL.to_owned() });
        }
        match self.scheme {
            AuthScheme::Bearer => Ok((AUTHORIZATION, token.header_value(BEARER_PREFIX)?)),
            AuthScheme::GitLabPrivateToken => {
                let name = HeaderName::from_static(GITLAB_PRIVATE_TOKEN_HEADER);
                Ok((name, token.header_value("")?))
            }
        }
    }
}

use crate::contract::credential_owner::CredentialOwner;

pub trait ApiCredentialStore: Send + Sync {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken>;
    fn save(&self, scope: &AccountScope, token: &ApiToken) -> Result<()>;
    fn disconnect(&self, scope: &AccountScope) -> Result<()>;
}

pub struct OsApiCredentialStore;

impl OsApiCredentialStore {
    // see NGG-226: entry delegates to pure CredentialOwner factory derivation.
    fn entry(scope: &AccountScope) -> Result<keyring::Entry> {
        let owner = CredentialOwner::for_api(scope);
        keyring::Entry::new(owner.service(), owner.account())
            .map_err(|_| credential_error(scope, "OS credential store is unavailable"))
    }
}

impl ApiCredentialStore for OsApiCredentialStore {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken> {
        let bytes = Self::entry(scope)?.get_secret().map_err(|error| match error {
            keyring::Error::NoEntry => credential_error(scope, "API credential is not connected"),
            _ => credential_error(scope, "OS credential store could not read the API credential"),
        })?;
        ApiToken::from_secret(bytes)
    }

    fn save(&self, scope: &AccountScope, token: &ApiToken) -> Result<()> {
        Self::entry(scope)?.set_secret(&token.0).map_err(|_| {
            credential_error(scope, "OS credential store could not save the API credential")
        })
    }

    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        match Self::entry(scope)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(credential_error(
                scope,
                "OS credential store could not remove the API credential",
            )),
        }
    }
}

pub(crate) fn credential_error(scope: &AccountScope, detail: &str) -> Error {
    Error::Provider {
        provider: scope.instance().kind().label().to_string(),
        detail: detail.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthenticationMethod {
    PersonalAccessToken,
    OAuthDeviceCode,
    OAuthAuthorizationCodePkce,
}

struct AuthenticationPolicy {
    methods: &'static [AuthenticationMethod],
    grant: ProviderOAuthGrant,
}

pub fn supported_authentication_methods(
    kind: ProviderKind,
    deployment: Deployment,
) -> &'static [AuthenticationMethod] {
    authentication_policy(kind, deployment).methods
}

pub fn cloud_oauth_grant(kind: ProviderKind) -> ProviderOAuthGrant {
    authentication_policy(kind, Deployment::Cloud).grant
}

fn authentication_policy(kind: ProviderKind, deployment: Deployment) -> AuthenticationPolicy {
    match (kind, deployment) {
        (ProviderKind::GitHub, Deployment::Cloud) => AuthenticationPolicy {
            methods: &[
                AuthenticationMethod::PersonalAccessToken,
                AuthenticationMethod::OAuthDeviceCode,
            ],
            grant: ProviderOAuthGrant::DeviceCode,
        },
        (ProviderKind::GitLab, Deployment::Cloud) => AuthenticationPolicy {
            methods: &[
                AuthenticationMethod::PersonalAccessToken,
                AuthenticationMethod::OAuthAuthorizationCodePkce,
            ],
            grant: ProviderOAuthGrant::AuthorizationCodePkce,
        },
        (_, Deployment::SelfHosted) => AuthenticationPolicy {
            methods: &[AuthenticationMethod::PersonalAccessToken],
            grant: ProviderOAuthGrant::None,
        },
    }
}
