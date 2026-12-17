use std::env::VarError;
use std::sync::Arc;

use providers::gitvane_account::{
    ACCOUNT_RELAY_URL_ENV, DeviceCredential, OsGitVaneAccountStore, RelayClient, RelayOrigin,
    RelayPoll, StoredAccount,
};
use providers::oauth::secret::OAuthSecret;
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use shared_errors::{Error, Result};
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEnrollmentPoll,
};
use workspace_runtime::gitvane_account::{
    AccountRelay, AttemptCredential, EnrolledAttempt, GitVaneAccountService, RelayFuture,
};

const RELAY_URL_NOT_UNICODE: &str = "GitVane account relay url variable is not valid UTF-8";
const UNAUTHORIZED_STATUS: u16 = 401;

struct ConfiguredRelay {
    client: RelayClient,
    store: OsGitVaneAccountStore,
}

pub fn resolve_account_relay_url(
    runtime: Option<String>,
    baked: Option<&'static str>,
) -> Option<String> {
    match runtime {
        Some(raw) => Some(raw).filter(|raw| !raw.is_empty()),
        None => baked.filter(|raw| !raw.is_empty()).map(str::to_owned),
    }
}

pub struct GitVaneAccountRelay {
    configured: Option<ConfiguredRelay>,
}

impl GitVaneAccountRelay {
    pub fn from_environment(baked: Option<&'static str>) -> Result<Self> {
        let runtime = match std::env::var(ACCOUNT_RELAY_URL_ENV) {
            Ok(raw) => Some(raw),
            Err(VarError::NotPresent) => None,
            Err(VarError::NotUnicode(_)) => {
                return Err(Error::Validation { reason: RELAY_URL_NOT_UNICODE.to_owned() });
            }
        };
        let Some(raw) = resolve_account_relay_url(runtime, baked) else {
            return Ok(Self { configured: None });
        };
        let origin = RelayOrigin::parse(&raw)?;
        let transport: Arc<dyn HttpTransport> =
            Arc::new(ReqwestTransport::new(TransportConfig::default())?);
        let store = OsGitVaneAccountStore::new(&origin);
        Ok(Self::new(RelayClient::new(transport, origin), store))
    }

    pub fn new(client: RelayClient, store: OsGitVaneAccountStore) -> Self {
        Self { configured: Some(ConfiguredRelay { client, store }) }
    }

    fn configured(&self) -> Result<&ConfiguredRelay> {
        self.configured.as_ref().ok_or(Error::GitVaneAccountUnconfigured)
    }
}

pub fn account_service(baked: Option<&'static str>) -> Result<GitVaneAccountService> {
    Ok(GitVaneAccountService::new(Arc::new(GitVaneAccountRelay::from_environment(baked)?)))
}

fn account_status(
    state: GitVaneConnectionState,
    device_id: Option<String>,
) -> GitVaneAccountStatus {
    GitVaneAccountStatus { state, device_id, enrollment: None }
}

fn is_unauthorized(error: &Error) -> bool {
    matches!(error, Error::GitVaneRelayRejected { status_code, .. } if *status_code == UNAUTHORIZED_STATUS)
}

impl AccountRelay for GitVaneAccountRelay {
    fn enroll(&self) -> RelayFuture<'_, EnrolledAttempt> {
        Box::pin(async move {
            let relay = self.configured()?;
            if relay.store.load()?.is_some() {
                return Err(Error::GitVaneAccountAlreadyConnected);
            }
            let platform = std::env::consts::OS;
            let enrollment = relay.client.enroll(platform, platform).await?;
            Ok(EnrolledAttempt {
                credential: AttemptCredential::new(enrollment.device_code.expose().to_owned()),
                user_code: enrollment.user_code,
                verification_url: enrollment.verification_url,
                expires_in_seconds: enrollment.expires_in_seconds,
                poll_interval_seconds: enrollment.interval_seconds,
            })
        })
    }

    fn poll<'a>(
        &'a self,
        credential: &'a AttemptCredential,
    ) -> RelayFuture<'a, GitVaneEnrollmentPoll> {
        Box::pin(async move {
            let relay = self.configured()?;
            let device_code = OAuthSecret::new(credential.expose())?;
            Ok(match relay.client.poll(&device_code).await? {
                RelayPoll::Pending => GitVaneEnrollmentPoll::Pending,
                RelayPoll::SlowDown => GitVaneEnrollmentPoll::SlowDown,
                RelayPoll::Denied => GitVaneEnrollmentPoll::Denied,
                RelayPoll::Expired => GitVaneEnrollmentPoll::Expired,
                RelayPoll::Approved { device_id, token } => {
                    relay.store.save(&DeviceCredential { device_id: device_id.clone(), token })?;
                    GitVaneEnrollmentPoll::Approved { device_id }
                }
            })
        })
    }

    fn status(&self) -> RelayFuture<'_, GitVaneAccountStatus> {
        Box::pin(async move {
            let Some(relay) = self.configured.as_ref() else {
                return Ok(account_status(GitVaneConnectionState::Unconfigured, None));
            };
            let Some(credential) = relay.store.load()? else {
                return Ok(account_status(GitVaneConnectionState::Disconnected, None));
            };
            let state = match relay.client.list_devices(&credential.token).await {
                Ok(devices) => {
                    let active = devices
                        .iter()
                        .any(|device| device.id == credential.device_id && !device.revoked);
                    if active {
                        GitVaneConnectionState::Connected
                    } else {
                        GitVaneConnectionState::Revoked
                    }
                }
                Err(error) if is_unauthorized(&error) => GitVaneConnectionState::Revoked,
                Err(error) => return Err(error),
            };
            Ok(account_status(state, Some(credential.device_id)))
        })
    }

    fn disconnect(&self) -> RelayFuture<'_, ()> {
        Box::pin(async move {
            let relay = self.configured()?;
            let credential = match relay.store.inspect()? {
                StoredAccount::Absent => return Err(Error::GitVaneAccountNotConnected),
                StoredAccount::Malformed => return relay.store.delete(),
                StoredAccount::Present(credential) => credential,
            };
            match relay.client.revoke(&credential.token, &credential.device_id).await {
                Ok(()) => {}
                Err(error) if is_unauthorized(&error) => {}
                Err(error) => return Err(error),
            }
            relay.store.delete()
        })
    }
}
