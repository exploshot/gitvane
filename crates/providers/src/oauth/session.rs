use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::provider::{ProviderOAuthGrant, ProviderOAuthGrantRecord};
use tokio::sync::Mutex;

use super::config::{OAuthClientConfig, api_origin, web_origin};
use super::grant::GrantedToken;
use super::secret::{OAuthCredentialBinding, OAuthCredentialEnvelope, OAuthCredentialStore};
use crate::contract::auth::ApiToken;
use crate::contract::identity::{AccountScope, Deployment, ProviderKind};
use crate::contract::time::{Clock, seconds_as_i64};
use crate::transport::{
    HttpTransport,
    origin::InstanceOrigin,
    refresh::{RefreshAdmission, RefreshKey, RefreshLimiter, RefreshRefusal},
};

pub const REFRESH_SKEW_SECONDS: i64 = 120;
const REFRESH_TOPIC: &str = "oauth-refresh";
const RECONNECT_REQUIRED: &str =
    "the stored provider authorization is no longer valid; reconnect the account";
const UNSUPPORTED_REFRESH: &str = "this provider grant cannot be refreshed without reconnecting";
const INVALID_SESSION: &str =
    "provider OAuth session does not match its cloud account, client or grant";
const PERSISTENCE_PENDING: &str =
    "provider OAuth credential persistence is pending; retry to save the retained credential";
const METADATA_PENDING: &str =
    "provider OAuth profile repair is pending; retry to repair its metadata";
const REFRESH_TOO_SOON: &str =
    "the provider refresh limiter enforces a minimum retry interval; retry shortly";
const REFRESH_SATURATED: &str = "the provider refresh limiter is saturated; retry shortly";

pub type MetadataFuture<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
pub type RefreshLockFuture<'a> = Pin<Box<dyn Future<Output = Result<Box<dyn Send>>> + Send + 'a>>;
pub trait OAuthRefreshLock: Send + Sync {
    fn acquire(&self, scope: &AccountScope) -> RefreshLockFuture<'_>;
}
pub trait OAuthMetadataSink: Send + Sync {
    fn record(&self, scope: AccountScope, record: ProviderOAuthGrantRecord) -> MetadataFuture<'_>;
}

struct ActiveSession {
    envelope: OAuthCredentialEnvelope,
    generation: u64,
    credential_pending: bool,
    metadata_pending: bool,
}

enum SessionState {
    Active(ActiveSession),
    Disconnected,
}

pub struct OAuthSessionParts {
    pub scope: AccountScope,
    pub config: OAuthClientConfig,
    pub grant: ProviderOAuthGrant,
    pub scopes: Vec<String>,
    pub credentials: Arc<dyn OAuthCredentialStore>,
    pub metadata: Arc<dyn OAuthMetadataSink>,
    pub transport: Arc<dyn HttpTransport>,
    pub clock: Arc<dyn Clock>,
    pub refresh_limiter: Arc<RefreshLimiter>,
    pub refresh_lock: Option<Arc<dyn OAuthRefreshLock>>,
}

pub struct PreparedSession {
    pub session: OAuthSession,
    pub token: ApiToken,
    pub record: ProviderOAuthGrantRecord,
    pub envelope: OAuthCredentialEnvelope,
}

pub struct OAuthSession {
    parts: OAuthSessionParts,
    obtained_at: i64,
    state: Mutex<SessionState>,
    rotation: Mutex<()>,
}

impl OAuthSession {
    pub fn prepare(parts: OAuthSessionParts, token: GrantedToken) -> Result<PreparedSession> {
        validate_parts(&parts)?;
        if !token.grants(&parts.scopes) {
            return Err(invalid_session());
        }
        let obtained_at = parts.clock.unix_seconds()?;
        let token_value = token.access.to_api_token()?;
        let envelope = OAuthCredentialEnvelope::new(
            token.access,
            token.refresh,
            obtained_at,
            expiry(obtained_at, token.expires_in_seconds),
            binding(&parts),
        );
        let record = record(&parts, &envelope);
        let state = SessionState::Active(ActiveSession {
            envelope: envelope.clone(),
            generation: 0,
            credential_pending: false,
            metadata_pending: false,
        });
        let session =
            Self { parts, obtained_at, state: Mutex::new(state), rotation: Mutex::new(()) };
        Ok(PreparedSession { session, token: token_value, record, envelope })
    }

    pub fn restore(parts: OAuthSessionParts) -> Result<(Self, ApiToken)> {
        validate_parts(&parts)?;
        let envelope = parts.credentials.load(&parts.scope)?;
        if envelope.binding() != &binding(&parts) {
            return Err(invalid_session());
        }
        let token = envelope.access().to_api_token()?;
        let obtained_at = envelope.obtained_at();
        let state = SessionState::Active(ActiveSession {
            envelope,
            generation: 0,
            credential_pending: false,
            metadata_pending: true,
        });
        Ok((Self { parts, obtained_at, state: Mutex::new(state), rotation: Mutex::new(()) }, token))
    }

    pub fn scope(&self) -> &AccountScope {
        &self.parts.scope
    }
    pub fn grant(&self) -> ProviderOAuthGrant {
        self.parts.grant
    }
    pub fn scopes(&self) -> &[String] {
        &self.parts.scopes
    }
    pub fn obtained_at(&self) -> i64 {
        self.obtained_at
    }
    pub fn credentials(&self) -> &Arc<dyn OAuthCredentialStore> {
        &self.parts.credentials
    }

    pub async fn retire(&self) -> Result<()> {
        let _serialized = self.rotation.lock().await;
        let mut state = self.state.lock().await;
        if let SessionState::Active(active) = &mut *state {
            self.repair(active).await?;
        }
        *state = SessionState::Disconnected;
        Ok(())
    }

    pub async fn disconnect(&self) -> Result<()> {
        let _serialized = self.rotation.lock().await;
        let _account_lock = match &self.parts.refresh_lock {
            Some(lock) => Some(lock.acquire(&self.parts.scope).await?),
            None => None,
        };
        let mut state = self.state.lock().await;
        self.parts.credentials.disconnect(&self.parts.scope)?;
        *state = SessionState::Disconnected;
        Ok(())
    }

    pub async fn access_token(&self) -> Result<ApiToken> {
        let generation = {
            let mut state = self.state.lock().await;
            let active = self.active(&mut state)?;
            self.repair(active).await?;
            if !self.is_stale(active.envelope.expires_at())? {
                return active.envelope.access().to_api_token();
            }
            active.generation
        };
        self.rotate(generation).await
    }

    pub async fn refresh_now(&self) -> Result<ApiToken> {
        let generation = {
            let mut state = self.state.lock().await;
            let active = self.active(&mut state)?;
            if active.credential_pending || active.metadata_pending {
                self.repair(active).await?;
                return active.envelope.access().to_api_token();
            }
            active.generation
        };
        self.rotate(generation).await
    }

    pub async fn record(&self) -> Result<ProviderOAuthGrantRecord> {
        let mut state = self.state.lock().await;
        let active = self.active(&mut state)?;
        Ok(record(&self.parts, &active.envelope))
    }

    fn active<'a>(&self, state: &'a mut SessionState) -> Result<&'a mut ActiveSession> {
        match state {
            SessionState::Active(active) => Ok(active),
            SessionState::Disconnected => Err(reconnect_required(&self.parts.scope)),
        }
    }

    async fn rotate(&self, mut seen: u64) -> Result<ApiToken> {
        let _serialized = self.rotation.lock().await;
        {
            let mut state = self.state.lock().await;
            let active = self.active(&mut state)?;
            self.repair(active).await?;
        }
        let account_lock = match &self.parts.refresh_lock {
            Some(lock) => Some(lock.acquire(&self.parts.scope).await?),
            None => None,
        };
        let refresh = {
            let mut state = self.state.lock().await;
            let active = self.active(&mut state)?;
            if active.generation != seen {
                return active.envelope.access().to_api_token();
            }
            if self.parts.refresh_lock.is_some() {
                let current = self.parts.credentials.load(&self.parts.scope)?;
                if current.binding() != &binding(&self.parts) {
                    return Err(invalid_session());
                }
                if current != active.envelope {
                    active.envelope = current;
                    active.generation = active.generation.saturating_add(1);
                    if !self.is_stale(active.envelope.expires_at())? {
                        return active.envelope.access().to_api_token();
                    }
                    seen = active.generation;
                }
            }
            active.envelope.refresh().cloned().ok_or_else(|| Error::Provider {
                provider: self.parts.config.kind().label().to_owned(),
                detail: UNSUPPORTED_REFRESH.to_owned(),
            })?
        };
        let refresh_key = RefreshKey::new(&self.parts.scope, REFRESH_TOPIC)?;
        let _refresh_lease = match self.parts.refresh_limiter.admit(&refresh_key)? {
            RefreshAdmission::Granted(lease) => lease,
            RefreshAdmission::Refused(refusal) => {
                return Err(refresh_refused(self.parts.config.kind().label(), refusal));
            }
        };
        let obtained_at = self.parts.clock.unix_seconds()?;
        let granted = match self.parts.config.kind() {
            ProviderKind::GitHub => {
                super::device::refresh_grant(
                    &self.parts.transport,
                    self.parts.config.client_id(),
                    &refresh,
                )
                .await
            }
            ProviderKind::GitLab => {
                super::code::refresh_grant(
                    &self.parts.transport,
                    self.parts.config.client_id(),
                    &refresh,
                )
                .await
            }
        }
        .map_err(|error| match error {
            Error::Authentication { .. } => reconnect_required(&self.parts.scope),
            other => other,
        })?;
        let mut state = self.state.lock().await;
        let active = self.active(&mut state)?;
        if active.generation != seen {
            return Err(invalid_session());
        }
        if !granted.scopes.is_empty() && !granted.grants(&self.parts.scopes) {
            *state = SessionState::Disconnected;
            self.parts.credentials.disconnect(&self.parts.scope)?;
            return Err(reconnect_required(&self.parts.scope));
        }
        let rotated = match granted.refresh {
            Some(value) => Some(value),
            None => active.envelope.refresh().cloned(),
        };
        active.envelope = OAuthCredentialEnvelope::new(
            granted.access,
            rotated,
            obtained_at,
            expiry(obtained_at, granted.expires_in_seconds),
            binding(&self.parts),
        );
        active.generation = active.generation.saturating_add(1);
        active.credential_pending = true;
        active.metadata_pending = true;
        self.repair_credential(active)?;
        let token = active.envelope.access().to_api_token()?;
        drop(state);
        drop(account_lock);
        let mut state = self.state.lock().await;
        self.repair_metadata(self.active(&mut state)?).await?;
        Ok(token)
    }

    async fn repair(&self, active: &mut ActiveSession) -> Result<()> {
        self.repair_credential(active)?;
        self.repair_metadata(active).await
    }

    fn repair_credential(&self, active: &mut ActiveSession) -> Result<()> {
        if active.credential_pending {
            self.parts.credentials.save(&self.parts.scope, &active.envelope).map_err(|_| {
                Error::Provider {
                    provider: self.parts.config.kind().label().to_owned(),
                    detail: PERSISTENCE_PENDING.to_owned(),
                }
            })?;
            active.credential_pending = false;
        }
        Ok(())
    }

    async fn repair_metadata(&self, active: &mut ActiveSession) -> Result<()> {
        if active.metadata_pending {
            self.parts
                .metadata
                .record(self.parts.scope.clone(), record(&self.parts, &active.envelope))
                .await
                .map_err(|_| Error::Provider {
                    provider: self.parts.config.kind().label().to_owned(),
                    detail: METADATA_PENDING.to_owned(),
                })?;
            active.metadata_pending = false;
        }
        Ok(())
    }

    fn is_stale(&self, expires_at: Option<i64>) -> Result<bool> {
        match expires_at {
            None => Ok(false),
            Some(deadline) => {
                Ok(self.parts.clock.unix_seconds()?.saturating_add(REFRESH_SKEW_SECONDS)
                    >= deadline)
            }
        }
    }
}

fn validate_parts(parts: &OAuthSessionParts) -> Result<()> {
    let instance = parts.scope.instance();
    let kind = parts.config.kind();
    if instance.kind() != kind
        || instance.deployment() != Deployment::Cloud
        || instance.origin() != &InstanceOrigin::parse(api_origin(kind))?
        || instance.web_origin() != &InstanceOrigin::parse(web_origin(kind))?
        || parts.grant != parts.config.grant()
        || parts.scopes.is_empty()
        || parts.scopes.len() > super::grant::MAX_SCOPE_COUNT
    {
        return Err(invalid_session());
    }
    for scope in &parts.scopes {
        if super::grant::parse_scopes(scope)? != [scope.clone()] {
            return Err(invalid_session());
        }
    }
    Ok(())
}

fn binding(parts: &OAuthSessionParts) -> OAuthCredentialBinding {
    OAuthCredentialBinding {
        scope_id: parts.scope.id(),
        client_id: parts.config.client_id().to_owned(),
        grant: parts.grant,
    }
}
fn record(
    parts: &OAuthSessionParts,
    envelope: &OAuthCredentialEnvelope,
) -> ProviderOAuthGrantRecord {
    ProviderOAuthGrantRecord {
        grant: parts.grant,
        client_id: parts.config.client_id().to_owned(),
        scopes: parts.scopes.clone(),
        expires_at: envelope.expires_at(),
        refreshable: envelope.refresh().is_some(),
    }
}
fn invalid_session() -> Error {
    Error::Validation { reason: INVALID_SESSION.to_owned() }
}
pub fn reconnect_required(scope: &AccountScope) -> Error {
    Error::Provider {
        provider: scope.instance().kind().label().to_owned(),
        detail: RECONNECT_REQUIRED.to_owned(),
    }
}
pub fn is_reconnect_required(error: &Error) -> bool {
    matches!(error, Error::Provider { detail, .. } if detail == RECONNECT_REQUIRED)
}
fn refresh_refused(provider: &str, refusal: RefreshRefusal) -> Error {
    let detail = match refusal {
        RefreshRefusal::TooSoon { .. } => REFRESH_TOO_SOON,
        RefreshRefusal::Saturated { .. } => REFRESH_SATURATED,
    };
    Error::Provider { provider: provider.to_owned(), detail: detail.to_owned() }
}
fn expiry(obtained_at: i64, lifetime: Option<u64>) -> Option<i64> {
    lifetime.map(|seconds| obtained_at.saturating_add(seconds_as_i64(seconds)))
}
